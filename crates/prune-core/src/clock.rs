//! Playback position as a clock rather than a sampled number.
//!
//! Pear's MPRIS read whole seconds from the DOM progress bar, so clients drifted up to ~1.35 s
//! behind (pear-desktop#4768). Prune's position comes from the audio output's heard-frame
//! counter, and everything downstream (MPRIS, Now Playing, the API server, lyrics) gets a
//! [`PositionClock`]: a sample plus the time it was taken and the rate it moves at. Readers
//! extrapolate while playing and see it frozen while paused, so nobody polls.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionClock {
    /// Seconds into the track at `at`.
    pub position: f64,
    pub at: Instant,
    /// 0 while paused, stalled or buffering; the playback speed while playing.
    pub rate: f64,
}

impl Default for PositionClock {
    fn default() -> Self {
        Self { position: 0.0, at: Instant::now(), rate: 0.0 }
    }
}

impl PositionClock {
    pub fn new(position: f64, rate: f64) -> Self {
        Self { position, at: Instant::now(), rate }
    }

    /// Seconds into the track right now.
    pub fn now(&self) -> f64 {
        self.at_instant(Instant::now())
    }

    pub fn at_instant(&self, when: Instant) -> f64 {
        let dt = when.saturating_duration_since(self.at).as_secs_f64();
        (self.position + dt * self.rate).max(0.0)
    }

    pub fn now_duration(&self) -> Duration {
        Duration::from_secs_f64(self.now())
    }

    /// How far `other` is from where this clock says playback is, at `other.at`, in seconds.
    pub fn drift(&self, other: &PositionClock) -> f64 {
        (other.position - self.at_instant(other.at)).abs()
    }
}

/// Seeked-signal policy from pear-desktop#4768: emit on track change, on a real seek, or when a
/// fresh sample is more than 100 ms off the extrapolated position. Never on play/pause.
pub const SEEK_DRIFT_THRESHOLD: f64 = 0.1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

impl PlaybackStatus {
    pub fn mpris(self) -> &'static str {
        match self {
            PlaybackStatus::Stopped => "Stopped",
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Paused => "Paused",
        }
    }
}
