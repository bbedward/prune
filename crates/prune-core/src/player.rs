//! The player's public face: the state anyone can read, the commands anyone can send and the
//! events everyone hears. The UI, MPRIS/Now Playing, the API server and plugins all go through
//! these, so a feature works the same from every surface.

use crate::clock::{PlaybackStatus, PositionClock};
use crate::model::{LikeStatus, Track};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode {
    #[default]
    None,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            RepeatMode::None => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::None,
        }
    }

    pub fn mpris(self) -> &'static str {
        match self {
            RepeatMode::None => "None",
            RepeatMode::All => "Playlist",
            RepeatMode::One => "Track",
        }
    }
}

/// What a reader sees. `volume` is the user-facing 0..=1 value: whatever was set reads back
/// unchanged (pear-desktop#4672). Curves such as exponential volume only shape the gain the
/// audio engine applies.
#[derive(Clone, Debug, Default)]
pub struct PlayerSnapshot {
    pub status: PlaybackStatus,
    pub track: Option<Arc<Track>>,
    pub clock: PositionClock,
    /// Seconds, from the decoder once known, else from the track metadata.
    pub duration: Option<f64>,
    pub volume: f32,
    pub muted: bool,
    pub rate: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub queue_index: Option<usize>,
    pub queue_len: usize,
    /// The queue in play order (shuffled when shuffle is on). Cheap to clone.
    pub queue: Arc<Vec<Arc<Track>>>,
    pub buffering: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub error: Option<String>,
}

impl PlayerSnapshot {
    pub fn position(&self) -> f64 {
        self.clock.now()
    }

    pub fn duration(&self) -> Option<f64> {
        self.duration.or_else(|| self.track.as_ref().and_then(|t| t.duration))
    }

    pub fn is_playing(&self) -> bool {
        self.status == PlaybackStatus::Playing
    }
}

/// Where a play request came from, so radio/autoplay can continue it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum QueueSource {
    None,
    Album(String),
    Playlist(String),
    Artist(String),
    Search(String),
    Radio(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Command {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    /// Restart the track if more than 3 s in, else go to the previous one.
    Previous,
    /// Absolute seek, seconds (fractional seconds kept, pear-desktop#4768).
    Seek(f64),
    /// Relative seek, seconds.
    SeekBy(f64),
    SetVolume(f32),
    VolumeBy(f32),
    SetMuted(bool),
    ToggleMute,
    SetRate(f32),
    SetShuffle(bool),
    ToggleShuffle,
    SetRepeat(RepeatMode),
    CycleRepeat,
    /// Replace the queue and start at `start`.
    PlayTracks {
        tracks: Vec<Track>,
        start: usize,
        source: QueueSource,
    },
    /// Play a single track and fill the queue with its radio.
    PlayRadio(Track),
    Enqueue(Vec<Track>),
    PlayNext(Vec<Track>),
    JumpTo(usize),
    RemoveFromQueue(usize),
    MoveInQueue {
        from: usize,
        to: usize,
    },
    ClearQueue,
    SetLike(LikeStatus),
    ToggleLike,
    ToggleDislike,
}

#[derive(Clone, Debug)]
pub enum PlayerEvent {
    /// New track; metadata and art URL are complete at once (pear-desktop#4734).
    TrackChanged(Option<Arc<Track>>),
    StatusChanged(PlaybackStatus),
    /// A real jump in position: a seek, a track change, or >100 ms drift. Not play/pause.
    Seeked(f64),
    /// The decoder learned the true duration.
    DurationChanged(f64),
    VolumeChanged {
        volume: f32,
        muted: bool,
    },
    RateChanged(f32),
    ShuffleChanged(bool),
    RepeatChanged(RepeatMode),
    QueueChanged,
    LikeChanged(LikeStatus),
    Buffering(bool),
    Error(String),
    /// About every 250 ms while playing, for listeners that want a heartbeat (scrobblers,
    /// Discord). Position consumers should extrapolate the clock instead.
    Tick(PositionClock),
    /// The track played to its end (as opposed to being skipped).
    TrackEnded(Arc<Track>),
}
