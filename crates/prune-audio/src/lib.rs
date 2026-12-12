//! prune-audio: Prune's audio engine.
//!
//! ```text
//! StreamSource ─► source (HTTP `&range=` chunks, disk cache) ─► decode (symphonia / opus, resample)
//!   ─► deck ring (lock-free) ─► render callback: mixer (gapless, crossfade, skip silence,
//!   loudness) ─► rate (varispeed / WSOLA) ─► ProcessorChain ─► volume ─► safety limiter
//!   ─► output sink: Rune's AudioOutput (pull mode) on desktops, cpal on iOS and Android
//! ```
//!
//! Position comes from the output's latency-adjusted heard-frame counter: every rendered block
//! leaves an anchor `(output frame, track position, slope)` in a lock-free [`output::Timeline`],
//! and [`Engine::clock`] looks the heard frame up in it. See `README.md`.

pub mod decode;
pub mod dsp;
mod engine;
pub mod output;
pub mod source;

pub use dsp::{
    AudioProcessor, ChainError, Compressor, CompressorHandle, CompressorParams, EQ_BANDS, EQ_FREQUENCIES, EqPreset,
    Equalizer, EqualizerHandle, Limiter, ProcessorChain,
};
pub use engine::Engine;
pub use output::analyser::Analyser;
pub use prune_core::PositionClock;

use std::path::PathBuf;
use std::time::Duration;

/// What the stream is encoded as. YouTube serves Opus in WebM (itag 251/250/249) and AAC in
/// fragmented MP4 (itag 140).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CodecHint {
    Opus,
    Aac,
    #[default]
    Unknown,
}

/// A playable stream: a googlevideo URL (or `file://` URL / local path) plus what we know about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamSource {
    pub url: String,
    /// Extra request headers (User-Agent, cookies…). Never a `Range` header: ranges go in the query.
    pub headers: Vec<(String, String)>,
    /// Total bytes, when known (googlevideo URLs also carry it as `clen=`).
    pub content_length: Option<u64>,
    pub codec: CodecHint,
    /// Key for the on-disk cache (for example `"{video_id}-{itag}"`). `None` skips the cache.
    pub cache_key: Option<String>,
    /// YouTube's `loudnessDb` for the track: how far it is above YouTube's reference level.
    pub loudness_db: Option<f32>,
}

impl StreamSource {
    pub fn new(url: impl Into<String>) -> Self {
        let url = url.into();
        let codec = guess_codec(&url);
        Self { url, codec, ..Default::default() }
    }
}

fn guess_codec(url: &str) -> CodecHint {
    let lower = url.to_ascii_lowercase();
    let path = lower.split('?').next().unwrap_or("");
    if path.ends_with(".webm") || path.ends_with(".opus") || lower.contains("mime=audio%2fwebm") {
        CodecHint::Opus
    } else if path.ends_with(".m4a") || path.ends_with(".mp4") || lower.contains("mime=audio%2fmp4") {
        CodecHint::Aac
    } else {
        CodecHint::Unknown
    }
}

/// Identifies one `load` or `preload` call. Events carry it so stale ones can be ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LoadId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The URL answered 401/403/410: it expired or was revoked. Re-resolve, then either
    /// [`Engine::update_url`] (seamless) or `load(src, position, true)`.
    Expired,
    /// The network failed after retries.
    Network,
    /// The stream isn't a format we can demux or decode.
    Decode,
    /// The audio device failed.
    Output,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    Loading(LoadId),
    Ready {
        id: LoadId,
        duration: Option<f64>,
    },
    Playing,
    Paused,
    /// Stopped by [`Engine::stop`].
    Stopped,
    Buffering(bool),
    Seeked(f64),
    /// About `EngineConfig::near_end` seconds before the end (more with crossfade), once per track.
    NearEnd {
        id: LoadId,
        remaining: f64,
    },
    /// The track played to its end and nothing was preloaded, so playback stopped.
    Ended(LoadId),
    /// Playback moved to the preloaded track: at its end (gapless or crossfade), or right away
    /// through [`Engine::play_preloaded`]. The new track is now the current one.
    SwitchedToPreloaded(LoadId),
    /// A track failed, or with `kind: Output` and no id (`LoadId(0)`), the audio device did.
    Error {
        id: LoadId,
        kind: ErrorKind,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrossfadeCurve {
    /// Gains sum to 1: constant amplitude, a slight dip in loudness mid-fade.
    Linear,
    /// `cos`/`sin`: squared gains sum to 1, constant power for uncorrelated material.
    #[default]
    EqualPower,
    /// Smoothstep: gains sum to 1, gentle at both ends.
    SCurve,
}

impl CrossfadeCurve {
    /// `(outgoing, incoming)` gains at progress `t` in `0..=1`.
    pub fn gains(self, t: f32) -> (f32, f32) {
        let t = t.clamp(0.0, 1.0);
        match self {
            CrossfadeCurve::Linear => (1.0 - t, t),
            CrossfadeCurve::EqualPower => {
                let a = t * std::f32::consts::FRAC_PI_2;
                (a.cos(), a.sin())
            }
            CrossfadeCurve::SCurve => {
                let s = t * t * (3.0 - 2.0 * t);
                (1.0 - s, s)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossfadeConfig {
    /// Seconds of overlap.
    pub duration: f64,
    pub curve: CrossfadeCurve,
}

impl Default for CrossfadeConfig {
    fn default() -> Self {
        Self { duration: 5.0, curve: CrossfadeCurve::EqualPower }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkipSilenceConfig {
    /// Frames quieter than this (peak, dBFS) count as silence.
    pub threshold_db: f32,
    /// Silence is skipped once a run lasts longer than this many seconds; the first
    /// `min_duration` of every run still plays.
    pub min_duration: f64,
    /// Only skip silence in the first seconds of a track (Pear's "only skip the beginning").
    pub only_beginning: bool,
}

impl Default for SkipSilenceConfig {
    fn default() -> Self {
        Self { threshold_db: -50.0, min_duration: 0.3, only_beginning: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OutputMode {
    /// The system's default output device.
    Device,
    /// A clock-paced virtual output that makes no sound (tests, headless runs).
    Silent,
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Output sample rate. YouTube Opus is 48 kHz, so that's the default; AAC is resampled.
    pub sample_rate: u32,
    /// Target OS buffer latency (Rune's output; cpal uses the device's default buffer). Position
    /// is latency-compensated either way.
    pub target_latency: Duration,
    pub output: OutputMode,
    /// Seconds of decoded audio buffered ahead per track.
    pub decode_ahead: f64,
    /// HTTP chunk size for `&range=` requests.
    pub chunk_size: u64,
    /// On-disk cache of finished downloads, keyed by `StreamSource::cache_key`.
    pub cache_dir: Option<PathBuf>,
    pub cache_max_bytes: u64,
    /// `NearEnd` fires this many seconds before the end.
    pub near_end: f64,
    pub user_agent: String,
    /// Initial linear gain.
    pub volume: f32,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            target_latency: Duration::from_millis(30),
            output: OutputMode::Device,
            decode_ahead: 4.0,
            chunk_size: 1 << 20,
            cache_dir: None,
            cache_max_bytes: 512 << 20,
            near_end: 10.0,
            user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36".into(),
            volume: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("couldn't open audio output: {0}")]
    Output(String),
    #[error("couldn't start the audio engine: {0}")]
    Spawn(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_curves_sum() {
        for i in 0..=100 {
            let t = i as f32 / 100.0;
            let (a, b) = CrossfadeCurve::Linear.gains(t);
            assert!((a + b - 1.0).abs() < 1e-6);
            let (a, b) = CrossfadeCurve::SCurve.gains(t);
            assert!((a + b - 1.0).abs() < 1e-6);
            let (a, b) = CrossfadeCurve::EqualPower.gains(t);
            assert!((a * a + b * b - 1.0).abs() < 1e-5);
        }
        assert_eq!(CrossfadeCurve::EqualPower.gains(0.0), (1.0, 0.0));
        let (a, b) = CrossfadeCurve::EqualPower.gains(1.0);
        assert!(a.abs() < 1e-6 && (b - 1.0).abs() < 1e-6);
    }

    #[test]
    fn codec_guess() {
        assert_eq!(StreamSource::new("/tmp/a.webm").codec, CodecHint::Opus);
        assert_eq!(StreamSource::new("file:///tmp/a.m4a").codec, CodecHint::Aac);
        assert_eq!(
            StreamSource::new("https://x.googlevideo.com/videoplayback?itag=251&mime=audio%2Fwebm").codec,
            CodecHint::Opus
        );
    }
}
