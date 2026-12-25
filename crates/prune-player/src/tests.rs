use super::*;
use crossbeam_channel::{Receiver, Sender, unbounded};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use parking_lot::Mutex;
use prune_core::{Command, LikeStatus, PlaybackStatus, PlayerEvent, PositionClock, QueueSource, Track};
use std::time::{Duration, Instant};

#[derive(Default)]
struct FakeState {
    loads: Vec<(LoadId, String, f64, bool)>,
    next_id: LoadId,
    position: f64,
    anchor: Option<Instant>,
    playing: bool,
    gain: f32,
    seeks: Vec<f64>,
}

impl FakeState {
    fn now(&self) -> f64 {
        self.position + if self.playing { self.anchor.map_or(0.0, |a| a.elapsed().as_secs_f64()) } else { 0.0 }
    }
    fn settle(&mut self) {
        self.position = self.now();
        self.anchor = Some(Instant::now());
    }
}

struct FakeAudio {
    st: Arc<Mutex<FakeState>>,
    tx: Sender<AudioEvent>,
    rx: Receiver<AudioEvent>,
}

impl Audio for FakeAudio {
    fn load(&mut self, src: Playable, start_at: f64, autoplay: bool) -> LoadId {
        let mut s = self.st.lock();
        s.next_id += 1;
        let id = s.next_id;
        s.loads.push((id, src.video_id.to_string(), start_at, autoplay));
        s.position = start_at;
        s.anchor = Some(Instant::now());
        s.playing = autoplay;
        let _ = self.tx.send(AudioEvent::Ready { id, duration: Some(200.0) });
        if autoplay {
            let _ = self.tx.send(AudioEvent::Playing);
        }
        id
    }
    fn preload(&mut self, _src: Playable) -> LoadId {
        let mut s = self.st.lock();
        s.next_id += 1;
        s.next_id
    }
    fn play_preloaded(&mut self) {}
    fn play(&mut self) {
        let mut s = self.st.lock();
        s.settle();
        s.playing = true;
        drop(s);
        let _ = self.tx.send(AudioEvent::Playing);
    }
    fn pause(&mut self) {
        let mut s = self.st.lock();
        s.settle();
        s.playing = false;
        drop(s);
        let _ = self.tx.send(AudioEvent::Paused);
    }
    fn stop(&mut self) {
        self.st.lock().playing = false;
    }
    fn seek(&mut self, seconds: f64) {
        let mut s = self.st.lock();
        s.position = seconds;
        s.anchor = Some(Instant::now());
        s.seeks.push(seconds);
    }
    fn set_gain(&mut self, gain: f32) {
        self.st.lock().gain = gain;
    }
    fn set_muted(&mut self, _muted: bool) {}
    fn set_rate(&mut self, _rate: f32) {}
    fn clock(&self) -> PositionClock {
        let s = self.st.lock();
        PositionClock::new(s.now(), if s.playing { 1.0 } else { 0.0 })
    }
    fn duration(&self) -> Option<f64> {
        Some(200.0)
    }
    fn events(&self) -> Receiver<AudioEvent> {
        self.rx.clone()
    }
}

struct FakeResolve;
impl Resolve for FakeResolve {
    fn resolve(&self, video_id: Arc<str>) -> BoxFuture<'static, Result<Playable, BoxError>> {
        async move {
            Ok(Playable {
                url: format!("https://example.invalid/{video_id}"),
                video_id,
                headers: vec![],
                content_length: None,
                codec: "opus".into(),
                duration: Some(200.0),
                loudness_db: None,
            })
        }
        .boxed()
    }
    fn prefetch(&self, _: Vec<Arc<str>>) {}
    fn invalidate(&self, _: &str) {}
}

struct FakeCatalog {
    rated: Arc<Mutex<Vec<(String, LikeStatus)>>>,
}
impl Catalog for FakeCatalog {
    fn radio(&self, seed: Arc<Track>) -> BoxFuture<'static, Result<Vec<Track>, BoxError>> {
        async move {
            if &*seed.id == "slow" {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            Ok((0..5).map(|i| Track::new(format!("radio-{}-{i}", seed.id), format!("Radio {i}"))).collect())
        }
        .boxed()
    }
    fn rate(&self, id: Arc<str>, like: LikeStatus) -> BoxFuture<'static, Result<(), BoxError>> {
        self.rated.lock().push((id.to_string(), like));
        async { Ok(()) }.boxed()
    }
}

struct Harness {
    hub: Hub,
    st: Arc<Mutex<FakeState>>,
    audio_tx: Sender<AudioEvent>,
    events: Receiver<PlayerEvent>,
    rated: Arc<Mutex<Vec<(String, LikeStatus)>>>,
    _rt: tokio::runtime::Runtime,
    _player: Player,
}

fn harness() -> Harness {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let hub = Hub::new();
    let events = hub.subscribe();
    let st = Arc::new(Mutex::new(FakeState::default()));
    let (tx, rx) = unbounded();
    let rated = Arc::new(Mutex::new(Vec::new()));
    let player = Player::spawn(PlayerDeps {
        hub: hub.clone(),
        audio: Box::new(FakeAudio { st: st.clone(), tx: tx.clone(), rx }),
        resolve: Arc::new(FakeResolve),
        catalog: Arc::new(FakeCatalog { rated: rated.clone() }),
        runtime: rt.handle().clone(),
        settings: Settings::in_memory(),
    });
    Harness { hub, st, audio_tx: tx, events, rated, _rt: rt, _player: player }
}

impl Harness {
    /// Collect events until `pred` matches one (or time out).
    fn until(&self, pred: impl Fn(&PlayerEvent) -> bool) -> Vec<PlayerEvent> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            if let Ok(e) = self.events.recv_timeout(Duration::from_millis(50)) {
                let hit = pred(&e);
                seen.push(e);
                if hit {
                    return seen;
                }
            }
        }
        panic!("timed out; saw {seen:#?}");
    }

    fn drain(&self, d: Duration) -> Vec<PlayerEvent> {
        let deadline = Instant::now() + d;
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            if let Ok(e) = self.events.recv_timeout(Duration::from_millis(20)) {
                seen.push(e);
            }
        }
        seen
    }

    fn play_three(&self) {
        let tracks = (0..3).map(|i| Track::new(format!("t{i}"), format!("Track {i}"))).collect();
        self.hub.send(Command::PlayTracks { tracks, start: 0, source: QueueSource::Album("a".into()) });
        self.until(|e| matches!(e, PlayerEvent::StatusChanged(PlaybackStatus::Playing)));
        // wait until audio really loaded
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.st.lock().loads.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn play_tracks_publishes_metadata_first_then_loads_audio() {
    let h = harness();
    let tracks = vec![Track::new("abc", "First"), Track::new("def", "Second")];
    h.hub.send(Command::PlayTracks { tracks, start: 1, source: QueueSource::None });
    let seen = h.until(|e| matches!(e, PlayerEvent::DurationChanged(_)));
    assert!(matches!(&seen[0], PlayerEvent::QueueChanged));
    assert!(seen.iter().any(|e| matches!(e, PlayerEvent::TrackChanged(Some(t)) if &*t.id == "def")));
    assert_eq!(h.st.lock().loads[0].1, "def");
    let snap = h.hub.snapshot();
    assert_eq!(snap.queue_index, Some(1));
    assert_eq!(snap.duration, Some(200.0));
}

#[test]
fn pause_and_play_never_publish_seeked() {
    let h = harness();
    h.play_three();
    h.drain(Duration::from_millis(100));
    h.hub.send(Command::Pause);
    h.hub.send(Command::Play);
    h.hub.send(Command::PlayPause);
    let seen = h.drain(Duration::from_millis(700));
    assert!(seen.iter().all(|e| !matches!(e, PlayerEvent::Seeked(_))), "{seen:#?}");
    assert!(seen.iter().any(|e| matches!(e, PlayerEvent::StatusChanged(PlaybackStatus::Paused))));
}

#[test]
fn seek_keeps_fractions_and_publishes_once() {
    let h = harness();
    h.play_three();
    h.drain(Duration::from_millis(100));
    h.hub.send(Command::Seek(42.375));
    let seen = h.drain(Duration::from_millis(600));
    let seeks: Vec<f64> =
        seen.iter().filter_map(|e| if let PlayerEvent::Seeked(s) = e { Some(*s) } else { None }).collect();
    assert_eq!(seeks, vec![42.375]);
    assert_eq!(h.st.lock().seeks, vec![42.375]);
}

#[test]
fn engine_drift_over_100ms_publishes_seeked() {
    let h = harness();
    h.play_three();
    h.drain(Duration::from_millis(400));
    // The engine jumps without being asked (e.g. a device rebind).
    {
        let mut s = h.st.lock();
        s.settle();
        s.position += 5.0;
    }
    let seen = h.until(|e| matches!(e, PlayerEvent::Seeked(_)));
    let Some(PlayerEvent::Seeked(s)) = seen.last() else { unreachable!() };
    assert!(*s > 4.9);
}

#[test]
fn ended_advances_and_volume_round_trips() {
    let h = harness();
    h.play_three();
    let id = h.st.lock().loads[0].0;
    h.audio_tx.send(AudioEvent::Ended(id)).unwrap();
    let seen = h.until(|e| matches!(e, PlayerEvent::TrackChanged(Some(t)) if &*t.id == "t1"));
    assert!(seen.iter().any(|e| matches!(e, PlayerEvent::TrackEnded(t) if &*t.id == "t0")));
    h.hub.send(Command::SetVolume(0.39));
    h.until(|e| matches!(e, PlayerEvent::VolumeChanged { .. }));
    assert_eq!(h.hub.snapshot().volume, 0.39);
}

#[test]
fn output_error_shows_without_skipping() {
    let h = harness();
    h.play_three();
    h.drain(Duration::from_millis(100));
    let message = "couldn't open audio output: IllegalArgument".to_owned();
    h.audio_tx.send(AudioEvent::Error { id: 0, message: message.clone(), expired: false }).unwrap();
    h.until(|e| matches!(e, PlayerEvent::Error(m) if *m == message));
    let seen = h.drain(Duration::from_millis(300));
    assert!(seen.iter().all(|e| !matches!(e, PlayerEvent::TrackChanged(_))), "{seen:#?}");
    assert_eq!(h.st.lock().loads.len(), 1);
    assert_eq!(h.hub.snapshot().error.as_deref(), Some(message.as_str()));
}

#[test]
fn like_updates_track_and_calls_catalog() {
    let h = harness();
    h.play_three();
    h.hub.send(Command::ToggleLike);
    h.until(|e| matches!(e, PlayerEvent::LikeChanged(LikeStatus::Like)));
    assert_eq!(h.hub.snapshot().track.unwrap().like, LikeStatus::Like);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(h.rated.lock().as_slice(), &[("t0".to_string(), LikeStatus::Like)]);
}

#[test]
fn end_of_queue_continues_with_radio() {
    let h = harness();
    h.play_three();
    for _ in 0..2 {
        let id = h.st.lock().loads.last().unwrap().0;
        h.audio_tx.send(AudioEvent::Ended(id)).unwrap();
        h.until(|e| matches!(e, PlayerEvent::TrackChanged(Some(_))));
        std::thread::sleep(Duration::from_millis(50));
    }
    let id = h.st.lock().loads.last().unwrap().0;
    h.audio_tx.send(AudioEvent::Ended(id)).unwrap();
    h.until(|e| matches!(e, PlayerEvent::TrackChanged(Some(t)) if t.id.starts_with("radio")));
}

#[test]
fn picking_another_song_drops_the_first_ones_radio() {
    let h = harness();
    h.hub.send(Command::PlayRadio(Track::new("slow", "First")));
    h.hub.send(Command::PlayRadio(Track::new("b", "Second")));
    std::thread::sleep(Duration::from_millis(400));
    let queue: Vec<String> = h.hub.snapshot().queue.iter().map(|t| t.id.to_string()).collect();
    assert_eq!(queue, ["b", "radio-b-0", "radio-b-1", "radio-b-2", "radio-b-3", "radio-b-4"]);
}

#[test]
fn next_before_the_radio_came_plays_it_when_it_does() {
    let h = harness();
    h.hub.send(Command::PlayRadio(Track::new("slow", "First")));
    h.hub.send(Command::Next);
    h.until(|e| matches!(e, PlayerEvent::TrackChanged(Some(t)) if &*t.id == "radio-slow-0"));
}
