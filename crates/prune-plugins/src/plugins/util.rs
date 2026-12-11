//! Shared helpers for the built-in plugins: stopping background work, bridging hub events into
//! tokio, and Pear's `SongInfo` (the now-playing shape most of Pear's integrations post).

use prune_core::{Hub, PlaybackStatus, PlayerEvent, PlayerSnapshot, TrackKind};
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

/// A one-way stop signal shared by a plugin and its background work.
#[derive(Clone, Default)]
pub struct Shutdown {
    inner: Arc<(AtomicBool, Notify)>,
}

impl Shutdown {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trigger(&self) {
        self.inner.0.store(true, Ordering::Release);
        self.inner.1.notify_waiters();
    }

    pub fn is_set(&self) -> bool {
        self.inner.0.load(Ordering::Acquire)
    }

    /// Resolves once `trigger` has been called (immediately if it already was).
    pub async fn wait(&self) {
        loop {
            let notified = self.inner.1.notified();
            if self.is_set() {
                return;
            }
            notified.await;
        }
    }

    /// Sleeps for `d`, returning early (with `true`) if shut down meanwhile.
    pub async fn sleep(&self, d: Duration) -> bool {
        tokio::select! {
            _ = tokio::time::sleep(d) => self.is_set(),
            _ = self.wait() => true,
        }
    }
}

/// Hub events as a tokio stream. A small thread forwards from the hub's blocking receiver and
/// exits when `stop` fires or the returned receiver is dropped.
pub fn event_stream(hub: &Hub, stop: &Shutdown) -> mpsc::UnboundedReceiver<PlayerEvent> {
    let rx = hub.subscribe();
    let (tx, out) = mpsc::unbounded_channel();
    let stop = stop.clone();
    std::thread::Builder::new()
        .name("prune-plugin-events".into())
        .spawn(move || {
            while !stop.is_set() && !tx.is_closed() {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(ev) => {
                        if tx.send(ev).is_err() {
                            break;
                        }
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok();
    out
}

/// When Pear's song-info provider would call its callbacks: a new video, play/pause, a seek, and
/// about once a second of playback (`time-changed`). Integrations that post on every callback
/// (tuna-obs, lumiastream) use this.
#[derive(Default)]
pub struct SongInfoTrigger {
    last_second: Option<u64>,
}

impl SongInfoTrigger {
    pub fn fire(&mut self, ev: &PlayerEvent) -> bool {
        match ev {
            PlayerEvent::TrackChanged(t) => {
                self.last_second = Some(0);
                t.is_some()
            }
            PlayerEvent::StatusChanged(_) | PlayerEvent::DurationChanged(_) => true,
            PlayerEvent::Seeked(t) => {
                self.last_second = Some(t.max(0.0) as u64);
                true
            }
            PlayerEvent::Tick(clock) => {
                let sec = clock.now().max(0.0) as u64;
                let fire = self.last_second != Some(sec);
                self.last_second = Some(sec);
                fire
            }
            _ => false,
        }
    }
}

/// Pear's `MediaType` (providers/song-info.ts).
pub fn media_type(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Song => "AUDIO",
        TrackKind::Video => "ORIGINAL_MUSIC_VIDEO",
        TrackKind::Episode => "PODCAST_EPISODE",
    }
}

/// Pear's `SongInfo` as its plugins and API server see it (minus the native `image`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongInfo {
    pub title: String,
    pub alternative_title: String,
    pub artist: String,
    pub artist_url: String,
    pub views: u64,
    pub upload_date: String,
    pub image_src: Option<String>,
    pub is_paused: bool,
    /// Whole seconds, as Pear reports `videoDetails.lengthSeconds`.
    pub song_duration: u64,
    /// Sub-second, from the position clock.
    pub elapsed_seconds: f64,
    pub url: String,
    pub album: Option<String>,
    pub video_id: String,
    pub playlist_id: String,
    pub media_type: &'static str,
    pub tags: Vec<String>,
}

impl SongInfo {
    /// The song info for what's playing, or `None` when nothing is loaded.
    pub fn from_snapshot(s: &PlayerSnapshot) -> Option<Self> {
        let t = s.track.as_ref()?;
        let artist_url = t
            .artists
            .first()
            .and_then(|a| a.id.as_ref())
            .map(|id| format!("https://music.youtube.com/channel/{id}"))
            .unwrap_or_default();
        Some(Self {
            title: t.title.clone(),
            alternative_title: String::new(),
            artist: t.artist_line(),
            artist_url,
            views: t.view_count.unwrap_or(0),
            upload_date: String::new(),
            image_src: t.art_url(544).or_else(|| t.thumbnails.last().map(|th| th.url.clone())),
            is_paused: s.status != PlaybackStatus::Playing,
            song_duration: s.duration().unwrap_or(0.0).round().max(0.0) as u64,
            elapsed_seconds: s.clock.now(),
            url: format!("https://music.youtube.com/watch?v={}", t.id),
            album: t.album.as_ref().map(|a| a.name.clone()),
            video_id: t.id.to_string(),
            playlist_id: String::new(),
            media_type: media_type(t.kind),
            tags: Vec::new(),
        })
    }
}

#[cfg(test)]
pub mod testing {
    //! A `Host` for tests: records notifications and answers catalog calls from closures.

    use crate::api::{AudioHost, Host, PlayerHost, PluginCx, PluginSettings, SettingSpec};
    use futures_util::future::BoxFuture;
    use parking_lot::Mutex;
    use prune_core::{Hub, Settings, Track};
    use serde_json::Value;
    use std::path::PathBuf;
    use std::sync::Arc;

    type TrackFn = dyn Fn(&str) -> Result<Track, String> + Send + Sync;
    type SearchFn = dyn Fn(&str) -> Result<Value, String> + Send + Sync;
    type StreamFn = dyn Fn(&str) -> Result<(String, Vec<(String, String)>, String), String> + Send + Sync;

    pub struct MockHost {
        pub notes: Mutex<Vec<(String, String, Option<String>)>>,
        pub toasts: Mutex<Vec<String>>,
        pub dir: PathBuf,
        pub track_fn: Mutex<Option<Arc<TrackFn>>>,
        pub search_fn: Mutex<Option<Arc<SearchFn>>>,
        pub stream_fn: Mutex<Option<Arc<StreamFn>>>,
    }

    impl MockHost {
        pub fn new() -> Arc<Self> {
            let dir = std::env::temp_dir().join(format!("prune-plugins-test-{}-{}", std::process::id(), rand_suffix()));
            let _ = std::fs::create_dir_all(&dir);
            Arc::new(Self {
                notes: Mutex::new(Vec::new()),
                toasts: Mutex::new(Vec::new()),
                dir,
                track_fn: Mutex::new(None),
                search_fn: Mutex::new(None),
                stream_fn: Mutex::new(None),
            })
        }
    }

    fn rand_suffix() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        t ^ (N.fetch_add(1, Ordering::Relaxed) << 48)
    }

    impl Host for MockHost {
        fn notify(&self, title: &str, body: &str, image_url: Option<&str>) {
            self.notes.lock().push((title.into(), body.into(), image_url.map(Into::into)));
        }
        fn toast(&self, message: &str) {
            self.toasts.lock().push(message.into());
        }
        fn data_dir(&self) -> PathBuf {
            self.dir.join("data")
        }
        fn cache_dir(&self) -> PathBuf {
            self.dir.join("cache")
        }
        fn app_version(&self) -> &str {
            "0.1.0-test"
        }
        fn audio(&self) -> Option<Arc<dyn AudioHost>> {
            None
        }
        fn player(&self) -> Option<Arc<dyn PlayerHost>> {
            None
        }
        fn resolve_stream(
            &self,
            video_id: &str,
        ) -> BoxFuture<'static, Result<(String, Vec<(String, String)>, String), String>> {
            let r = match self.stream_fn.lock().clone() {
                Some(f) => f(video_id),
                None => Err("no stream".into()),
            };
            Box::pin(async move { r })
        }
        fn track(&self, video_id: &str) -> BoxFuture<'static, Result<Track, String>> {
            let r = match self.track_fn.lock().clone() {
                Some(f) => f(video_id),
                None => Ok(Track::new(video_id.to_owned(), format!("Track {video_id}"))),
            };
            Box::pin(async move { r })
        }
        fn search(&self, query: &str) -> BoxFuture<'static, Result<Value, String>> {
            let r = match self.search_fn.lock().clone() {
                Some(f) => f(query),
                None => Ok(serde_json::json!({ "query": query })),
            };
            Box::pin(async move { r })
        }
        fn refresh(&self) {}
    }

    /// A plugin context over `hub` with in-memory settings described by `specs`.
    pub fn cx(hub: &Hub, host: Arc<MockHost>, id: &str, specs: Vec<SettingSpec>) -> PluginCx {
        PluginCx {
            hub: hub.clone(),
            settings: PluginSettings::new(Settings::in_memory(), id, specs),
            rt: tokio::runtime::Handle::current(),
            http: reqwest::Client::new(),
            host,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prune_core::{ArtistRef, PositionClock, Track};

    #[test]
    fn song_info_from_snapshot() {
        let mut t = Track::new("abc", "Song");
        t.artists =
            vec![ArtistRef { id: Some("UC1".into()), name: "A".into() }, ArtistRef { id: None, name: "B".into() }];
        t.duration = Some(200.4);
        let s = PlayerSnapshot {
            track: Some(Arc::new(t)),
            clock: PositionClock::new(12.5, 0.0),
            status: PlaybackStatus::Paused,
            ..Default::default()
        };
        let i = SongInfo::from_snapshot(&s).unwrap();
        assert_eq!(i.artist, "A, B");
        assert_eq!(i.song_duration, 200);
        assert_eq!(i.elapsed_seconds, 12.5);
        assert!(i.is_paused);
        assert_eq!(i.artist_url, "https://music.youtube.com/channel/UC1");
        let v = serde_json::to_value(&i).unwrap();
        assert_eq!(v["videoId"], "abc");
        assert_eq!(v["mediaType"], "AUDIO");
        assert!(SongInfo::from_snapshot(&PlayerSnapshot::default()).is_none());
    }

    #[test]
    fn trigger_once_per_second() {
        let mut t = SongInfoTrigger::default();
        assert!(t.fire(&PlayerEvent::TrackChanged(Some(Arc::new(Track::new("a", "A"))))));
        assert!(!t.fire(&PlayerEvent::Tick(PositionClock::new(0.4, 0.0))));
        assert!(t.fire(&PlayerEvent::Tick(PositionClock::new(1.1, 0.0))));
        assert!(!t.fire(&PlayerEvent::Tick(PositionClock::new(1.6, 0.0))));
        assert!(t.fire(&PlayerEvent::Seeked(40.0)));
        assert!(!t.fire(&PlayerEvent::Tick(PositionClock::new(40.2, 0.0))));
        assert!(t.fire(&PlayerEvent::StatusChanged(PlaybackStatus::Paused)));
        assert!(!t.fire(&PlayerEvent::QueueChanged));
        assert!(!t.fire(&PlayerEvent::TrackChanged(None)));
    }

    #[tokio::test]
    async fn shutdown_wakes_waiters() {
        let s = Shutdown::new();
        let s2 = s.clone();
        let h = tokio::spawn(async move { s2.sleep(Duration::from_secs(30)).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        s.trigger();
        assert!(h.await.unwrap());
    }
}
