//! What the player needs from the rest of Prune, as traits, so the player can be tested with
//! fakes and the app wires in `prune-ytm`, `prune-resolve` and `prune-audio`.

use futures_util::future::BoxFuture;
use prune_core::{LikeStatus, PositionClock, Track};
use std::sync::Arc;

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A resolved, playable audio stream.
#[derive(Clone, Debug)]
pub struct Playable {
    pub video_id: Arc<str>,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub content_length: Option<u64>,
    /// "opus", "aac" or other.
    pub codec: String,
    pub duration: Option<f64>,
    pub loudness_db: Option<f32>,
}

/// Turns video ids into playable URLs.
pub trait Resolve: Send + Sync + 'static {
    fn resolve(&self, video_id: Arc<str>) -> BoxFuture<'static, Result<Playable, BoxError>>;
    fn prefetch(&self, video_ids: Vec<Arc<str>>);
    fn invalidate(&self, video_id: &str);
}

/// The catalog calls the player makes on its own (autoplay radio, ratings).
pub trait Catalog: Send + Sync + 'static {
    fn radio(&self, seed: Arc<Track>) -> BoxFuture<'static, Result<Vec<Track>, BoxError>>;
    fn rate(&self, video_id: Arc<str>, like: LikeStatus) -> BoxFuture<'static, Result<(), BoxError>>;
}

pub type LoadId = u64;

#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    Ready {
        id: LoadId,
        duration: Option<f64>,
    },
    Playing,
    Paused,
    Buffering(bool),
    Seeked(f64),
    NearEnd {
        id: LoadId,
        remaining: f64,
    },
    Ended(LoadId),
    SwitchedToPreloaded(LoadId),
    /// `expired` when the URL stopped working mid-play (re-resolve and resume).
    Error {
        id: LoadId,
        message: String,
        expired: bool,
    },
}

/// The audio engine, as the player drives it.
pub trait Audio: Send + 'static {
    fn load(&mut self, src: Playable, start_at: f64, autoplay: bool) -> LoadId;
    fn preload(&mut self, src: Playable) -> LoadId;
    fn play_preloaded(&mut self);
    fn play(&mut self);
    fn pause(&mut self);
    fn stop(&mut self);
    fn seek(&mut self, seconds: f64);
    fn set_gain(&mut self, gain: f32);
    fn set_muted(&mut self, muted: bool);
    fn set_rate(&mut self, rate: f32);
    fn clock(&self) -> PositionClock;
    fn duration(&self) -> Option<f64>;
    fn events(&self) -> crossbeam_channel::Receiver<AudioEvent>;
}
