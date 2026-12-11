//! Adapters from prune-audio, prune-resolve and prune-ytm to the player's traits: the same
//! ones the desktop app uses (`app/src/audio.rs`, `app/src/live.rs`).

use crossbeam_channel::{Receiver, unbounded};
use prune_audio::{CodecHint, Engine, EngineEvent, ErrorKind, StreamSource};
use prune_core::PositionClock;
use prune_core::{LikeStatus, Track};
use prune_player::{Audio, AudioEvent, LoadId, Playable};
use prune_ytm::Ytm;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn source(p: Playable) -> StreamSource {
    let mut s = StreamSource::new(p.url);
    s.headers = p.headers;
    s.content_length = p.content_length;
    s.codec = match p.codec.as_str() {
        "opus" => CodecHint::Opus,
        "aac" => CodecHint::Aac,
        _ => CodecHint::Unknown,
    };
    s.cache_key = Some(p.video_id.to_string());
    s.loudness_db = p.loudness_db;
    s
}

pub struct EngineAudio {
    engine: Engine,
    rx: Receiver<AudioEvent>,
    preserve_pitch: Arc<AtomicBool>,
}

impl EngineAudio {
    pub fn new(engine: Engine) -> Self {
        let preserve_pitch = Arc::new(AtomicBool::new(true));
        let events = engine.events();
        let (tx, rx) = unbounded();
        std::thread::Builder::new()
            .name("prune-audio-events".into())
            .spawn(move || {
                for e in events {
                    let mapped = match e {
                        EngineEvent::Ready { id, duration } => AudioEvent::Ready { id: id.0, duration },
                        EngineEvent::Playing => AudioEvent::Playing,
                        EngineEvent::Paused => AudioEvent::Paused,
                        EngineEvent::Buffering(b) => AudioEvent::Buffering(b),
                        EngineEvent::Seeked(s) => AudioEvent::Seeked(s),
                        EngineEvent::NearEnd { id, remaining } => AudioEvent::NearEnd { id: id.0, remaining },
                        EngineEvent::Ended(id) => AudioEvent::Ended(id.0),
                        EngineEvent::SwitchedToPreloaded(id) => AudioEvent::SwitchedToPreloaded(id.0),
                        EngineEvent::Error { id, kind, message } => {
                            AudioEvent::Error { id: id.0, message, expired: kind == ErrorKind::Expired }
                        }
                        _ => continue,
                    };
                    if tx.send(mapped).is_err() {
                        break;
                    }
                }
            })
            .ok();
        Self { engine, rx, preserve_pitch }
    }
}

impl Audio for EngineAudio {
    fn load(&mut self, src: Playable, start_at: f64, autoplay: bool) -> LoadId {
        self.engine.load(source(src), start_at, autoplay).0
    }
    fn preload(&mut self, src: Playable) -> LoadId {
        self.engine.preload(source(src)).0
    }
    fn play_preloaded(&mut self) {
        self.engine.play_preloaded();
    }
    fn play(&mut self) {
        self.engine.play();
    }
    fn pause(&mut self) {
        self.engine.pause();
    }
    fn stop(&mut self) {
        self.engine.stop();
    }
    fn seek(&mut self, seconds: f64) {
        self.engine.seek(seconds);
    }
    fn set_gain(&mut self, gain: f32) {
        self.engine.set_volume(gain);
    }
    fn set_muted(&mut self, muted: bool) {
        self.engine.set_muted(muted);
    }
    fn set_rate(&mut self, rate: f32) {
        self.engine.set_rate(rate, self.preserve_pitch.load(Ordering::Relaxed));
    }
    fn clock(&self) -> PositionClock {
        self.engine.clock()
    }
    fn duration(&self) -> Option<f64> {
        self.engine.duration()
    }
    fn events(&self) -> Receiver<AudioEvent> {
        self.rx.clone()
    }
}

// ---- resolver ----
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use prune_player::{BoxError, Resolve};
use prune_resolve::{Codec, Resolver};

pub struct ResolveAdapter(pub Resolver);

impl Resolve for ResolveAdapter {
    fn resolve(&self, video_id: Arc<str>) -> BoxFuture<'static, Result<Playable, BoxError>> {
        let r = self.0.clone();
        async move {
            let s = r.resolve(&video_id).await.map_err(|e| Box::new(e) as BoxError)?;
            Ok(Playable {
                video_id: s.video_id.clone(),
                url: s.url,
                headers: s.headers,
                content_length: s.content_length,
                codec: match s.codec {
                    Codec::Opus => "opus".into(),
                    Codec::Aac => "aac".into(),
                    Codec::Other(o) => o,
                },
                duration: s.duration,
                loudness_db: s.loudness_db,
            })
        }
        .boxed()
    }

    fn prefetch(&self, video_ids: Vec<Arc<str>>) {
        let ids: Vec<&str> = video_ids.iter().map(|s| &**s).collect();
        self.0.prefetch(&ids);
    }

    fn invalidate(&self, video_id: &str) {
        self.0.invalidate(video_id);
    }
}

// ---- catalog ----

/// The player's catalog over prune-ytm, with ratings that reach YouTube Music.
pub struct YtmCatalog(pub Ytm);

impl prune_player::Catalog for YtmCatalog {
    fn radio(&self, seed: Arc<Track>) -> BoxFuture<'static, Result<Vec<Track>, BoxError>> {
        let y = self.0.clone();
        async move { y.radio(&seed.id).await.map_err(|e| Box::new(e) as BoxError) }.boxed()
    }
    fn rate(&self, video_id: Arc<str>, like: LikeStatus) -> BoxFuture<'static, Result<(), BoxError>> {
        let y = self.0.clone();
        async move {
            if !y.is_signed_in().await {
                return Ok(());
            }
            y.rate(&video_id, like).await.map_err(|e| Box::new(e) as BoxError)
        }
        .boxed()
    }
}
