//! What a backend extracts (every audio format of a video) and what the resolver hands out (one
//! chosen format).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Codec {
    Opus,
    Aac,
    Other(String),
}

impl Codec {
    /// From a yt-dlp `acodec` / RFC 6381 codec string (`opus`, `mp4a.40.2`, `ec-3`…).
    pub fn from_codec_string(s: &str) -> Codec {
        let l = s.to_ascii_lowercase();
        if l == "opus" {
            Codec::Opus
        } else if l.starts_with("mp4a") || l == "aac" {
            Codec::Aac
        } else {
            Codec::Other(s.to_owned())
        }
    }
}

/// How the URL is fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    /// A plain progressive file; fetch it in chunks with the `&range=a-b` query parameter.
    Https,
    /// An HLS playlist (`m3u8`). Only used when nothing else is offered.
    Hls,
    Other,
}

/// One audio format offered for a video.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioFormat {
    pub itag: u32,
    /// The backend's own id for it (`251`, `251-drc`, `140-1`…).
    pub format_id: String,
    pub url: String,
    pub protocol: Protocol,
    /// `audio/webm; codecs="opus"`.
    pub mime: String,
    pub codec: Codec,
    /// Average bitrate, bits per second.
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub content_length: Option<u64>,
    /// Seconds, from the URL's `dur=` (more precise than the video's whole seconds).
    pub duration: Option<f64>,
    pub expires_at: SystemTime,
    /// The URL answers 403 before this time (YouTube makes TV clients "watch" a pre-roll ad first).
    pub available_at: Option<SystemTime>,
    pub headers: Vec<(String, String)>,
    pub loudness_db: Option<f32>,
    /// Dynamic-range-compressed variant (`-drc`).
    pub drc: bool,
    /// yt-dlp's `language_preference` (the original audio track ranks highest).
    pub language_preference: i32,
}

/// Everything a backend found for one video.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamInfo {
    pub video_id: Arc<str>,
    pub title: Option<String>,
    pub duration: Option<f64>,
    pub loudness_db: Option<f32>,
    pub formats: Vec<AudioFormat>,
    /// Which backend/strategy produced it (`yt-dlp/visionos-fast`), for status and invalidation.
    pub source: String,
}

impl StreamInfo {
    /// When the earliest URL expires.
    pub fn expires_at(&self) -> Option<SystemTime> {
        self.formats.iter().map(|f| f.expires_at).min()
    }
}

/// A playable audio stream for one video.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedStream {
    pub video_id: Arc<str>,
    /// A googlevideo URL. Fetch it in chunks with `&range=a-b` appended (a Range header gets 403).
    pub url: String,
    pub itag: u32,
    /// `audio/webm; codecs="opus"` or `audio/mp4; codecs="mp4a.40.2"`.
    pub mime: String,
    pub codec: Codec,
    /// Average bitrate in bits per second.
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub content_length: Option<u64>,
    /// Seconds.
    pub duration: Option<f64>,
    /// From the URL's `expire=`. The resolver hands out a fresh one from 60 s before this.
    pub expires_at: SystemTime,
    /// Send these with every media request (User-Agent etc.).
    pub headers: Vec<(String, String)>,
    /// Loudness relative to YouTube's -14 LKFS target, in dB (positive: louder than the target).
    pub loudness_db: Option<f32>,
    pub title: Option<String>,
}

impl ResolvedStream {
    /// The URL for bytes `start..=end` of the file.
    pub fn range_url(&self, start: u64, end: u64) -> String {
        range_url(&self.url, start, end)
    }

    pub fn is_https(&self) -> bool {
        self.url.starts_with("https://") && !self.url.contains(".m3u8") && !self.url.contains("/hls_playlist/")
    }
}

pub(crate) fn range_url(url: &str, start: u64, end: u64) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}range={start}-{end}")
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    #[error("invalid video id {0:?}")]
    InvalidId(String),
    /// Private, removed, region-locked, not yet premiered… Retrying won't help.
    #[error("video unavailable: {0}")]
    Unavailable(String),
    /// Age-restricted or members-only: needs a signed-in cookies file.
    #[error("sign-in required: {0}")]
    LoginRequired(String),
    /// YouTube's "confirm you're not a bot" check.
    #[error("blocked by YouTube: {0}")]
    Blocked(String),
    #[error("no playable audio format")]
    NoAudioFormat,
    /// The URL we got answers 403 past the first megabyte (a session YouTube wants a PO token for).
    #[error("stream URL rejected with HTTP {0}")]
    Rejected(u16),
    #[error("yt-dlp is not available: {0}")]
    NotInstalled(String),
    /// The extractor (yt-dlp or the native backend) failed in a way not covered above.
    #[error("extraction failed: {0}")]
    Extractor(String),
    #[error("timed out after {0:?}")]
    Timeout(Duration),
    #[error("network error: {0}")]
    Network(String),
    #[error("i/o error: {0}")]
    Io(String),
}

impl ResolveError {
    /// Errors about the video itself, which another client or strategy won't fix.
    pub fn is_permanent(&self) -> bool {
        matches!(self, ResolveError::InvalidId(_) | ResolveError::Unavailable(_) | ResolveError::LoginRequired(_))
    }
}

impl From<std::io::Error> for ResolveError {
    fn from(e: std::io::Error) -> Self {
        ResolveError::Io(e.to_string())
    }
}

impl From<reqwest::Error> for ResolveError {
    fn from(e: reqwest::Error) -> Self {
        ResolveError::Network(e.to_string())
    }
}

/// Sorts a YouTube error message (from yt-dlp, or a player response's `playabilityStatus`) into
/// the error kinds the resolver acts on.
pub fn classify_error(msg: &str) -> ResolveError {
    let l = msg.to_lowercase();
    let has = |s: &str| l.contains(s);
    if has("not a bot") || has("confirm you") && has("bot") {
        ResolveError::Blocked(msg.to_owned())
    } else if has("confirm your age")
        || has("age-restricted")
        || has("age restricted")
        || has("members-only")
        || has("join this channel")
        || has("channel's members")
        || has("requires payment")
        || has("premium members")
    {
        ResolveError::LoginRequired(msg.to_owned())
    } else if has("video unavailable")
        || has("video is unavailable")
        || has("private video")
        || has("video is private")
        || has("has been removed")
        || has("no longer available")
        || has("not available in your country")
        || has("not made this video available")
        || has("does not exist")
        || has("premieres in")
        || has("live event will begin")
        || has("copyright")
        || has("terminated")
    {
        ResolveError::Unavailable(msg.to_owned())
    } else if has("requested format is not available") || has("no video formats found") {
        ResolveError::NoAudioFormat
    } else {
        ResolveError::Extractor(msg.to_owned())
    }
}

pub fn is_video_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A JS runtime yt-dlp can use to solve YouTube's signature and `n` challenges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsRuntime {
    /// `deno`, `bun`, `node` or `quickjs`.
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolverStatus {
    pub ytdlp_path: Option<PathBuf>,
    pub ytdlp_version: Option<String>,
    /// Installed and kept up to date by Prune (false: `PRUNE_YTDLP` or one found on `PATH`).
    pub ytdlp_managed: bool,
    pub ytdlp_last_update_check: Option<SystemTime>,
    pub js_runtime: Option<JsRuntime>,
    pub last_error: Option<String>,
    /// The strategy that produced the last resolved stream (`yt-dlp/visionos-fast`…).
    pub last_source: Option<String>,
    /// How long the last extraction took (not counting cache hits).
    pub last_resolve_time: Option<Duration>,
    pub cached: usize,
    pub in_flight: usize,
}

pub(crate) fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn from_unix_secs(s: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(s)
}
