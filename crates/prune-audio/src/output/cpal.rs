//! [`OutputSink`] over cpal: CoreAudio (RemoteIO) on iOS, AAudio on Android, and the desktop
//! hosts (tests, `--no-default-features --features cpal-output`).
//!
//! Every callback stamps when its first frame will be heard (`OutputCallbackInfo`'s playback
//! instant minus its callback instant is the latency); the heard frame is extrapolated from the
//! last stamp at wall-clock speed, never past the frames written, and never backwards.
//!
//! The stream is opened on the first `play`, not before: right after boot Android's audio server
//! can refuse it (AAudio's `IllegalArgument`). A failed first open takes the same path as a broken
//! stream: the control thread retries every second.
//!
//! cpal follows the default device on its own where the OS reroutes (iOS routes, macOS default
//! changes). When the stream breaks instead (AAudio disconnects it when Bluetooth comes or goes,
//! a device vanishes, the media server resets), it's rebuilt on the new default device from the
//! heard frame, and the render callback replays what the old stream never played.

use super::{OutputEvent, OutputSink, RenderInfo, Renderer};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, OutputCallbackInfo, StreamConfig};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering, fence};
use std::time::{Duration, Instant};

/// Between attempts to open a device after the last one failed.
const RETRY: Duration = Duration::from_secs(1);

/// The engine's rate where the device takes it. iOS (RemoteIO) and Android (AAudio) convert any
/// rate; on desktops cpal would switch the device's own rate, so the device's rate is used.
pub(crate) fn device_rate(want: u32) -> u32 {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return want;
    }
    let Some(device) = cpal::default_host().default_output_device() else { return want };
    device.default_output_config().map(|c| c.sample_rate()).unwrap_or(want)
}

/// The newest callback's frames `[frame, frame + frames)`, heard from `at_ns` (since
/// `Shared::base`). A seqlock: one writer (the audio thread), any readers.
struct Stamp {
    seq: AtomicU64,
    frame: AtomicU64,
    frames: AtomicU64,
    at_ns: AtomicU64,
}

impl Stamp {
    fn write(&self, frame: u64, frames: u64, at_ns: u64) {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        self.frame.store(frame, Ordering::Relaxed);
        self.frames.store(frames, Ordering::Relaxed);
        self.at_ns.store(at_ns, Ordering::Relaxed);
        self.seq.store(s + 2, Ordering::Release);
    }

    /// Forgets the stamp. Only while no stream is writing.
    fn clear(&self) {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        self.frames.store(0, Ordering::Relaxed);
        self.seq.store(s + 2, Ordering::Release);
    }

    fn read(&self) -> Option<(u64, u64, u64)> {
        for _ in 0..8 {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let v = (
                self.frame.load(Ordering::Relaxed),
                self.frames.load(Ordering::Relaxed),
                self.at_ns.load(Ordering::Relaxed),
            );
            fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) == s1 {
                return (v.1 > 0).then_some(v);
            }
        }
        None
    }
}

struct Shared {
    rate: u32,
    base: Instant,
    stamp: Stamp,
    /// The next frame the callback renders.
    cursor: AtomicU64,
    /// The highest heard frame reported, which keeps it monotonic.
    heard: AtomicU64,
    latency_ns: AtomicU64,
    /// Why the stream broke, from cpal's error callback; the control thread rebuilds it.
    broken: Mutex<Option<String>>,
    events: Arc<Mutex<Vec<OutputEvent>>>,
}

impl Shared {
    fn heard(&self) -> u64 {
        let Some((frame, frames, at_ns)) = self.stamp.read() else {
            return self.heard.load(Ordering::Acquire);
        };
        let since = self.base.elapsed().as_nanos() as i128 - i128::from(at_ns);
        let est = i128::from(frame) + since * i128::from(self.rate) / 1_000_000_000;
        let est = est.clamp(0, i128::from(frame + frames)) as u64;
        self.heard.fetch_max(est, Ordering::AcqRel).max(est)
    }
}

struct State {
    stream: Option<cpal::Stream>,
    playing: bool,
    /// When to try opening a device (again), while there's no stream. `None` until the first play.
    retry_at: Option<Instant>,
    lost: bool,
    /// A stream has been open before, so a new one is a move to another device.
    opened: bool,
}

pub(crate) struct CpalSink {
    shared: Arc<Shared>,
    render: Renderer,
    state: Mutex<State>,
    #[cfg(target_os = "ios")]
    _interruptions: super::ios::Interruptions,
}

impl CpalSink {
    /// Opens no device yet: the first [`play`](OutputSink::play) does.
    pub(crate) fn open(rate: u32, render: Renderer) -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::new(Shared {
            rate,
            base: Instant::now(),
            stamp: Stamp {
                seq: AtomicU64::new(0),
                frame: AtomicU64::new(0),
                frames: AtomicU64::new(0),
                at_ns: AtomicU64::new(0),
            },
            cursor: AtomicU64::new(0),
            heard: AtomicU64::new(0),
            latency_ns: AtomicU64::new(0),
            broken: Mutex::new(None),
            events: events.clone(),
        });
        Self {
            shared,
            render,
            state: Mutex::new(State { stream: None, playing: false, retry_at: None, lost: false, opened: false }),
            #[cfg(target_os = "ios")]
            _interruptions: super::ios::Interruptions::observe(events),
        }
    }

    /// Drops a broken stream and carries on from the heard frame once a new one opens.
    fn drop_stream(&self, st: &mut State, why: &str) {
        tracing::warn!("audio output stream broke ({why}); reopening on the default device");
        // Before the drop: stopping a stream takes a moment, during which nothing is heard.
        let heard = self.shared.heard();
        st.stream = None;
        // Anything the old stream reported on its way out is about the old stream.
        self.shared.broken.lock().take();
        self.shared.stamp.clear();
        self.shared.cursor.store(heard, Ordering::Release);
        st.retry_at = Some(Instant::now());
    }
}

fn build(shared: &Arc<Shared>, render: &Renderer) -> Result<cpal::Stream, String> {
    let device = cpal::default_host().default_output_device().ok_or("no audio output device")?;
    let config = StreamConfig { channels: 2, sample_rate: shared.rate, buffer_size: BufferSize::Default };
    let (s, r) = (shared.clone(), render.clone());
    let data = move |out: &mut [f32], info: &OutputCallbackInfo| {
        let now = s.base.elapsed();
        let ts = info.timestamp();
        let latency = ts.playback.saturating_duration_since(ts.callback);
        let frame = s.cursor.load(Ordering::Acquire);
        let frames = (out.len() / 2) as u64;
        r(out, RenderInfo { frame_index: frame, channels: 2 });
        s.cursor.store(frame + frames, Ordering::Release);
        s.stamp.write(frame, frames, (now + latency).as_nanos() as u64);
        s.latency_ns.store(latency.as_nanos() as u64, Ordering::Relaxed);
    };
    let s = shared.clone();
    let error = move |e: cpal::Error| match e.kind() {
        ErrorKind::Xrun | ErrorKind::RealtimeDenied => {}
        // Rerouted by the OS: still playing.
        ErrorKind::DeviceChanged => s.events.lock().push(OutputEvent::Changed(e.to_string())),
        _ => {
            s.broken.lock().get_or_insert_with(|| e.to_string());
        }
    };
    let stream = device.build_output_stream::<f32, _, _>(config, data, error, None).map_err(|e| e.to_string())?;
    let name = device.description().map(|d| d.name().to_owned()).unwrap_or_default();
    tracing::info!("audio output: {name} ({} Hz)", shared.rate);
    Ok(stream)
}

impl OutputSink for CpalSink {
    fn play(&self) {
        let mut st = self.state.lock();
        st.playing = true;
        let Some(stream) = &st.stream else {
            // `poll` opens it on the control thread's next tick, and retries if that fails.
            st.retry_at.get_or_insert_with(Instant::now);
            return;
        };
        if let Err(e) = stream.play() {
            self.drop_stream(&mut st, &e.to_string());
        }
    }

    fn pause(&self) {
        let mut st = self.state.lock();
        st.playing = false;
        if let Some(Err(e)) = st.stream.as_ref().map(|s| s.pause()) {
            tracing::debug!("couldn't pause the audio output: {e}");
        }
    }

    fn heard_frames(&self) -> u64 {
        self.shared.heard()
    }

    fn latency(&self) -> Duration {
        Duration::from_nanos(self.shared.latency_ns.load(Ordering::Relaxed))
    }

    fn sample_rate(&self) -> u32 {
        self.shared.rate
    }

    fn poll(&self) -> Vec<OutputEvent> {
        let mut events = std::mem::take(&mut *self.shared.events.lock());
        let broken = self.shared.broken.lock().take();
        let mut st = self.state.lock();
        if let Some(why) = broken
            && st.stream.is_some()
        {
            self.drop_stream(&mut st, &why);
        }
        let now = Instant::now();
        if st.stream.is_some() || st.retry_at.is_none_or(|t| now < t) {
            return events;
        }
        match build(&self.shared, &self.render) {
            Ok(stream) => {
                if st.playing
                    && let Err(e) = stream.play()
                {
                    st.retry_at = Some(now + RETRY);
                    events.push(OutputEvent::Lost(e.to_string()));
                    return events;
                }
                st.stream = Some(stream);
                st.retry_at = None;
                st.lost = false;
                if std::mem::replace(&mut st.opened, true) {
                    events.push(OutputEvent::Changed("the default output device".into()));
                }
            }
            Err(e) => {
                st.retry_at = Some(now + RETRY);
                if !std::mem::replace(&mut st.lost, true) {
                    events.push(OutputEvent::Lost(e));
                }
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heard_frame_follows_the_stamp() {
        let shared = Shared {
            rate: 48_000,
            base: Instant::now() - Duration::from_secs(10),
            stamp: Stamp {
                seq: AtomicU64::new(0),
                frame: AtomicU64::new(0),
                frames: AtomicU64::new(0),
                at_ns: AtomicU64::new(0),
            },
            cursor: AtomicU64::new(0),
            heard: AtomicU64::new(0),
            latency_ns: AtomicU64::new(0),
            broken: Mutex::new(None),
            events: Arc::default(),
        };
        let now_ns = |off_ms: i64| (shared.base.elapsed().as_nanos() as i64 + off_ms * 1_000_000) as u64;
        assert_eq!(shared.heard(), 0);
        // Frames 48000.. are heard 20 ms from now: 960 frames earlier are heard now.
        shared.stamp.write(48_000, 512, now_ns(20));
        let h = shared.heard();
        assert!((47_030..=47_060).contains(&h), "{h}");
        // Long after the last callback (a stopped stream), it stops at the frames written.
        shared.stamp.write(96_000, 512, now_ns(-1000));
        assert_eq!(shared.heard(), 96_512);
        // A rebuilt stream starting further back doesn't move it backwards.
        shared.stamp.clear();
        assert_eq!(shared.heard(), 96_512);
        shared.stamp.write(96_000, 512, now_ns(30));
        assert_eq!(shared.heard(), 96_512);
    }

    /// No device is opened before the first play; a first open that fails is retried by `poll`
    /// like a broken stream.
    #[test]
    fn opens_on_first_play() {
        let render: Renderer = Arc::new(|out: &mut [f32], _| {
            out.fill(0.0);
            out.len() / 2
        });
        let sink = CpalSink::open(48_000, render);
        assert!(sink.poll().is_empty());
        assert!(sink.state.lock().stream.is_none() && sink.state.lock().retry_at.is_none());
        sink.play();
        assert!(sink.state.lock().retry_at.is_some(), "play asks the control thread to open it");
        let events = sink.poll();
        let st = sink.state.lock();
        match &st.stream {
            Some(_) => assert!(events.is_empty() && st.retry_at.is_none(), "{events:?}"),
            None => {
                assert!(matches!(events.as_slice(), [OutputEvent::Lost(_)]), "{events:?}");
                assert!(st.retry_at.is_some_and(|t| t > Instant::now()), "retried later");
            }
        }
    }

    /// On the real default device, with silence: a broken stream is rebuilt and asked for audio
    /// again from the heard frame.
    #[test]
    fn broken_stream_restarts_from_the_heard_frame() {
        let asked = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let a = asked.clone();
        let render: Renderer = Arc::new(move |out: &mut [f32], info: RenderInfo| {
            out.fill(0.0);
            a.lock().push((info.frame_index, (out.len() / 2) as u64));
            out.len() / 2
        });
        let sink = CpalSink::open(device_rate(48_000), render);
        sink.play();
        sink.poll();
        if sink.state.lock().stream.is_none() {
            eprintln!("skipping: no output device");
            return;
        }
        std::thread::sleep(Duration::from_millis(300));
        let heard = sink.heard_frames();
        assert!(heard > 0);
        *sink.shared.broken.lock() = Some("test".into());
        let events = sink.poll();
        assert!(events.contains(&OutputEvent::Changed("the default output device".into())), "{events:?}");
        std::thread::sleep(Duration::from_millis(300));
        let asked = asked.lock();
        let restart = asked.windows(2).find(|w| w[1].0 < w[0].0 + w[0].1).expect("the new stream rewound");
        let (written, again) = (restart[0].0 + restart[0].1, restart[1].0);
        // From what was heard, before the end of what the old stream was given.
        assert!(again >= heard && again < written, "again at {again}, heard {heard}, written {written}");
        assert!(sink.heard_frames() > written);
    }
}
