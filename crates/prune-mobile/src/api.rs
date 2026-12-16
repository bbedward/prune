//! What crosses the FFI: JSON in, JSON out. The apps send `Envelope`s and receive `Event`s.

use prune_core::{PlaybackStatus, RepeatMode, Track};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    /// Where settings, sign-in and caches live (the app's private files dir).
    pub data_dir: String,
    pub cache_dir: String,
    /// "ios" or "android".
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub app_version: String,
    /// A PEM bundle of root certificates for HTTPS (iOS ships Mozilla's `cacert.pem` in the app,
    /// since rustls finds no system store there). Android reads the system's CA folders itself.
    #[serde(default)]
    pub ca_file: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Envelope {
    /// Echoed in the `reply` event. 0 for commands nobody waits on.
    #[serde(default)]
    pub id: u64,
    pub command: MobileCommand,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MobileCommand {
    /// Anything the player does: play, pause, seek, queue edits, likes… (`prune_core::Command`).
    Player {
        command: prune_core::Command,
    },
    Home,
    /// The next page of `home`, from its `continuation`.
    HomeMore {
        continuation: String,
    },
    Explore,
    Search {
        query: String,
    },
    Suggestions {
        query: String,
    },
    Album {
        id: String,
    },
    Artist {
        id: String,
    },
    /// The whole playlist, up to 500 tracks.
    Playlist {
        id: String,
    },
    /// The playlist's first page; its `continuation` goes to `playlist_more`.
    PlaylistPage {
        id: String,
    },
    /// The next page of a playlist: `{"items": [...], "continuation": ...}`.
    PlaylistMore {
        continuation: String,
    },
    Library,
    /// A mood or genre of `explore`: its shelves.
    Mood {
        id: String,
    },
    /// Synced lyrics for what's playing are pushed as `lyrics` events; this asks again.
    Lyrics,
    LyricsChoices,
    ChooseLyrics {
        provider: String,
    },
    Account,
    /// The cookies the sign-in web view collected for music.youtube.com, as a Cookie header.
    SignIn {
        cookie_header: String,
    },
    SignOut,
    /// "best", "high" or "low".
    SetQuality {
        quality: String,
    },
    /// One of the equalizer presets, or "flat" to turn it off.
    SetEqualizer {
        preset: String,
    },
    /// The saved audio quality and equalizer preset: `{"quality": "best", "equalizer": "flat"}`.
    Settings,
    /// The app went to the background or came back (Android stops polling the UI then).
    Foreground {
        foreground: bool,
    },
    /// A fresh `state` event now.
    State,
    /// Whether the release key signed `sha256` for `file` of `version` (latest.json's entry).
    /// The reply's value is true or false.
    VerifyUpdate {
        version: String,
        file: String,
        sha256: String,
        signature: String,
    },
}

/// The player's state, sent whenever it changes. The clock is a sample: while `rate` > 0 the
/// position at time t is `position + (t - sampled_at_ms) / 1000 * rate`.
#[derive(Clone, Debug, Serialize)]
pub struct State {
    pub status: PlaybackStatus,
    pub track: Option<Arc<Track>>,
    pub position: f64,
    pub rate: f64,
    /// Unix milliseconds when `position` was sampled.
    pub sampled_at_ms: u64,
    pub duration: Option<f64>,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub buffering: bool,
    pub queue: Arc<Vec<Arc<Track>>>,
    pub queue_index: Option<usize>,
    pub can_next: bool,
    pub can_previous: bool,
    pub error: Option<String>,
    /// Art URL sized for the lock screen / notification (544 px).
    pub art_url: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    State(Box<State>),
    /// A real jump in position (seek, track change, drift over 100 ms). Never on play/pause.
    Seeked {
        position: f64,
    },
    Reply {
        id: u64,
        ok: bool,
        value: serde_json::Value,
        error: Option<String>,
    },
    /// Lyrics for `video_id`: the prune-lyrics result (word/line/plain, voices, attribution).
    Lyrics {
        video_id: String,
        result: serde_json::Value,
    },
    Toast {
        message: String,
    },
    /// The track played to its end (scrobblers on the app side, stats).
    TrackEnded {
        video_id: String,
    },
}
