//! The [`Engine`] handle. Work happens on internal threads: a control thread (decks, transport,
//! events), one decode thread and one download thread per loaded track, and Rune's audio
//! worker running the render callback.

mod control;
mod deck;
mod mixer;
mod render;

use crate::dsp::{AtomicF32, ProcessorChain};
use crate::output::analyser::{Analyser, Tap};
use crate::output::{self, Timeline};
use crate::source::{DiskCache, Source, SourceOptions, SourceProgress};
use crate::{
    CrossfadeConfig, EngineConfig, EngineError, EngineEvent, LoadId, OutputDevice,
    SkipSilenceConfig, StreamSource,
};
use control::{Control, Ctl};
use crossbeam_channel::{Receiver, Sender};
use crossbeam_queue::ArrayQueue;
use deck::DeckConfig;
use mixer::Mixer;
use parking_lot::Mutex;
use prune_core::PositionClock;
use render::{Render, RenderCtrl, RenderParts, RenderStatus};
use rune_media::AudioOutput;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

/// Timeline tag for a deck's audio: load id and seek generation.
pub(crate) fn tag(id: LoadId, epoch: u32) -> u64 {
    (id.0 << 24) | u64::from(epoch & 0xFF_FFFF)
}

pub(crate) fn tag_id(tag: u64) -> LoadId {
    LoadId(tag >> 24)
}

/// What the engine considers the current track.
#[derive(Clone, Default)]
pub(crate) struct Current {
    pub(crate) id: Option<LoadId>,
    pub(crate) epoch: u32,
    /// Shown until the audio for `epoch` is heard: the start position or seek target.
    pub(crate) pending_pos: f64,
    pub(crate) duration: Option<f64>,
    pub(crate) ended: bool,
    pub(crate) source: Option<Arc<Source>>,
}

pub(crate) struct EngineShared {
    pub(crate) current: Mutex<Current>,
    pub(crate) playing: AtomicBool,
    pub(crate) buffering: AtomicBool,
    pub(crate) rate: AtomicF32,
    subscribers: Mutex<Vec<Sender<EngineEvent>>>,
}

impl EngineShared {
    pub(crate) fn emit(&self, ev: EngineEvent) {
        tracing::debug!("engine event: {ev:?}");
        self.subscribers
            .lock()
            .retain(|s| s.send(ev.clone()).is_ok());
    }
}

/// Position at output frame `heard`, sampled at `at`.
pub(crate) fn clock_at(
    timeline: &Timeline,
    shared: &EngineShared,
    heard: u64,
    at: Instant,
) -> PositionClock {
    let cur = shared.current.lock().clone();
    let Some(id) = cur.id else {
        return PositionClock {
            position: 0.0,
            at,
            rate: 0.0,
        };
    };
    let (mut position, live) = match timeline.lookup(heard) {
        Some(a) if a.tag == tag(id, cur.epoch) => (a.pos_at(heard), a.live),
        _ => (cur.pending_pos, false),
    };
    if let Some(d) = cur.duration {
        position = position.min(d);
    }
    let moving = live
        && !cur.ended
        && shared.playing.load(Ordering::Relaxed)
        && !shared.buffering.load(Ordering::Relaxed);
    let rate = if moving {
        f64::from(shared.rate.load())
    } else {
        0.0
    };
    PositionClock {
        position: position.max(0.0),
        at,
        rate,
    }
}

struct Inner {
    ctl: Sender<Ctl>,
    shared: Arc<EngineShared>,
    ctrl: Arc<RenderCtrl>,
    output: AudioOutput,
    timeline: Arc<Timeline>,
    chain: ProcessorChain,
    analyser: Analyser,
    next_id: AtomicU64,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.ctl.send(Ctl::Shutdown);
        if let Some(t) = self.thread.lock().take() {
            let _ = t.join();
        }
    }
}

/// The audio engine. Cheap to clone; all clones drive the same engine, which shuts down when
/// the last one is dropped.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Result<Engine, EngineError> {
        let sr = config.sample_rate;
        let (chain, chain_rt) = ProcessorChain::new(sr, 2);
        let deck_garbage = Arc::new(ArrayQueue::new(64));
        let cmds = Arc::new(ArrayQueue::new(64));
        let ctrl = Arc::new(RenderCtrl {
            playing: AtomicBool::new(false),
            volume: AtomicF32::new(config.volume.max(0.0)),
            muted: AtomicBool::new(false),
            rate: AtomicF32::new(1.0),
            preserve_pitch: AtomicBool::new(true),
        });
        let status = Arc::new(RenderStatus::new());
        let timeline = Arc::new(Timeline::new(4096));
        let tap = Tap::new(sr);
        let render = Mutex::new(Render::new(RenderParts {
            mixer: Mixer::new(sr, deck_garbage.clone()),
            chain: chain_rt,
            ctrl: ctrl.clone(),
            status: status.clone(),
            cmds: cmds.clone(),
            timeline: timeline.clone(),
            tap: tap.clone(),
            sample_rate: sr,
        }));
        let output = output::open(&config, move |out, info| match render.try_lock() {
            Some(mut r) => r.render(out, info),
            None => {
                out.iter_mut().for_each(|s| *s = 0.0);
                out.len() / usize::from(info.channels()).max(1)
            }
        })?;

        let shared = Arc::new(EngineShared {
            current: Mutex::new(Current::default()),
            playing: AtomicBool::new(false),
            buffering: AtomicBool::new(false),
            rate: AtomicF32::new(1.0),
            subscribers: Mutex::new(Vec::new()),
        });
        let mut source = SourceOptions::new(&config.user_agent);
        source.chunk_size = config.chunk_size.max(64 * 1024);
        source.cache = config
            .cache_dir
            .as_ref()
            .map(|d| Arc::new(DiskCache::new(d, config.cache_max_bytes)));
        let deck_cfg = DeckConfig {
            out_rate: sr,
            ahead_blocks: ((config.decode_ahead.max(1.0) * f64::from(sr)) as usize / deck::BLOCK)
                .max(16),
            source,
        };
        let (tx, rx) = crossbeam_channel::unbounded();
        let control = Control {
            rx,
            tx: tx.clone(),
            shared: shared.clone(),
            ctrl: ctrl.clone(),
            status,
            cmds,
            deck_garbage,
            output: output.clone(),
            timeline: timeline.clone(),
            tap: tap.clone(),
            chain: chain.clone(),
            deck_cfg,
            cfg: config,
            current: None,
            next: None,
            retiring: Vec::new(),
            output_paused: true,
            near_end_sent: false,
            crossfade: None,
            loudness: None,
            buffering: false,
            failed: HashSet::new(),
        };
        let thread = std::thread::Builder::new()
            .name("prune-audio-control".into())
            .spawn(move || control.run())
            .map_err(|e| EngineError::Spawn(e.to_string()))?;
        Ok(Engine {
            inner: Arc::new(Inner {
                ctl: tx,
                shared,
                ctrl,
                output,
                timeline,
                chain,
                analyser: Analyser::new(tap),
                next_id: AtomicU64::new(1),
                thread: Mutex::new(Some(thread)),
            }),
        })
    }

    fn send(&self, c: Ctl) {
        let _ = self.inner.ctl.send(c);
    }

    fn new_id(&self) -> LoadId {
        LoadId(self.inner.next_id.fetch_add(1, Ordering::Relaxed))
    }

    /// Replaces the current track, starting at `start_at` seconds. Crossfades when crossfade is
    /// on and something is playing (the old track plays on until the new one has audio).
    pub fn load(&self, src: StreamSource, start_at: f64, autoplay: bool) -> LoadId {
        let id = self.new_id();
        // Make the clock show the new track right away.
        {
            let mut cur = self.inner.shared.current.lock();
            *cur = Current {
                id: Some(id),
                pending_pos: start_at.max(0.0),
                ..Default::default()
            };
        }
        self.send(Ctl::Load {
            id,
            src,
            start_at,
            autoplay,
        });
        id
    }

    /// Starts buffering the next track. At the end of the current one it plays on gaplessly
    /// (or crossfades into it). Replaces any earlier preload.
    pub fn preload(&self, src: StreamSource) -> LoadId {
        let id = self.new_id();
        self.send(Ctl::Preload { id, src });
        id
    }

    /// Switches to the preloaded track now (crossfading if crossfade is on and playing).
    pub fn play_preloaded(&self) {
        self.send(Ctl::PlayPreloaded);
    }

    pub fn cancel_preload(&self) {
        self.send(Ctl::CancelPreload);
    }

    pub fn play(&self) {
        self.send(Ctl::Play);
    }

    /// Fades out over 12 ms and pauses; the device stops once the fade has been heard.
    pub fn pause(&self) {
        self.send(Ctl::Pause);
    }

    /// Pauses and unloads everything.
    pub fn stop(&self) {
        self.send(Ctl::Stop);
    }

    /// Sample-accurate seek (fractional seconds kept).
    pub fn seek(&self, seconds: f64) {
        // Make the clock jump at once, before the control thread gets to it.
        {
            let mut cur = self.inner.shared.current.lock();
            if cur.id.is_some() && seconds.is_finite() {
                cur.pending_pos = seconds.max(0.0);
                cur.epoch = cur.epoch.wrapping_add(1) & 0xFF_FFFF;
            }
        }
        self.send(Ctl::Seek(seconds));
    }

    /// Linear gain applied after the DSP chain (any volume curve is the caller's job). Smoothed.
    pub fn set_volume(&self, linear_gain: f32) {
        if linear_gain.is_finite() {
            self.inner.ctrl.volume.store(linear_gain.clamp(0.0, 4.0));
        }
    }

    pub fn volume(&self) -> f32 {
        self.inner.ctrl.volume.load()
    }

    pub fn set_muted(&self, muted: bool) {
        self.inner.ctrl.muted.store(muted, Ordering::Relaxed);
    }

    /// Playback speed in `0.25..=4.0`. With `preserve_pitch`, WSOLA time-stretching; without,
    /// varispeed (pitch follows the speed).
    pub fn set_rate(&self, rate: f32, preserve_pitch: bool) {
        if !rate.is_finite() {
            return;
        }
        let rate = rate.clamp(0.25, 4.0);
        self.inner.ctrl.rate.store(rate);
        self.inner
            .ctrl
            .preserve_pitch
            .store(preserve_pitch, Ordering::Relaxed);
        self.inner.shared.rate.store(rate);
    }

    pub fn set_crossfade(&self, cfg: Option<CrossfadeConfig>) {
        self.send(Ctl::Crossfade(cfg));
    }

    pub fn set_skip_silence(&self, cfg: Option<SkipSilenceConfig>) {
        self.send(Ctl::SkipSilence(cfg));
    }

    /// Loudness normalization: each track gets `target - loudness_db` dB (from
    /// `StreamSource::loudness_db`, clamped to -24..=+6), so `Some(0.0)` plays everything at
    /// YouTube's reference level. `None` turns it off.
    pub fn set_loudness_normalization(&self, target: Option<f32>) {
        self.send(Ctl::Loudness(target.filter(|t| t.is_finite())));
    }

    /// Hands a re-resolved URL to a track whose URL expired (`ErrorKind::Expired`): its download
    /// carries on from where it stopped, without interrupting playback.
    pub fn update_url(&self, id: LoadId, url: String, headers: Vec<(String, String)>) {
        self.send(Ctl::UpdateUrl { id, url, headers });
    }

    pub fn processors(&self) -> ProcessorChain {
        self.inner.chain.clone()
    }

    /// Where playback is, from the output's latency-adjusted heard-frame counter. `rate` is 0
    /// while paused, buffering, ended, or before a new track or seek target is heard.
    pub fn clock(&self) -> PositionClock {
        let heard = self.inner.output.position().heard_frames();
        clock_at(
            &self.inner.timeline,
            &self.inner.shared,
            heard,
            Instant::now(),
        )
    }

    /// The current track.
    pub fn current(&self) -> Option<LoadId> {
        self.inner.shared.current.lock().id
    }

    pub fn duration(&self) -> Option<f64> {
        self.inner.shared.current.lock().duration
    }

    pub fn is_playing(&self) -> bool {
        self.inner.shared.playing.load(Ordering::Relaxed)
    }

    pub fn is_buffering(&self) -> bool {
        self.inner.shared.buffering.load(Ordering::Relaxed)
    }

    /// Download progress of the current track (for a seek bar's buffered range).
    pub fn buffered(&self) -> Option<SourceProgress> {
        let src = self.inner.shared.current.lock().source.clone()?;
        Some(src.progress())
    }

    /// A new subscription to engine events. Every receiver gets every event.
    pub fn events(&self) -> Receiver<EngineEvent> {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.inner.shared.subscribers.lock().push(tx);
        rx
    }

    pub fn analyser(&self) -> Analyser {
        self.inner.analyser.clone()
    }

    /// Audio accepted by the device but not heard yet; [`clock`](Self::clock) already
    /// subtracts it.
    pub fn output_latency(&self) -> std::time::Duration {
        self.inner.output.position().latency()
    }

    /// Output sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.inner.output.sample_rate()
    }

    /// Output devices. Rune's `AudioOutput` plays to the system default device only (following
    /// it when it changes), so this lists just that.
    pub fn output_devices() -> Vec<OutputDevice> {
        output::output_devices()
    }

    /// Device selection isn't available (see [`output_devices`](Self::output_devices)); any id
    /// but `None`/`"default"` is ignored with a warning.
    pub fn set_output_device(&self, id: Option<String>) {
        if let Some(id) = id.filter(|i| i != "default") {
            tracing::warn!(
                "output device {id:?} requested, but only the system default output is supported"
            );
        }
    }
}
