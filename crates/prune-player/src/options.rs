//! Player options that plugins and settings change at runtime.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum VolumeCurve {
    Linear,
    /// gain = volume^exponent (Pear's exponential-volume plugin uses 3).
    Exponential(f32),
}

impl VolumeCurve {
    pub fn gain(self, volume: f32) -> f32 {
        let v = volume.clamp(0.0, 1.0);
        match self {
            VolumeCurve::Linear => v,
            VolumeCurve::Exponential(e) => v.powf(e.max(1.0)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerOptions {
    /// When the queue runs out, keep playing the last track's radio.
    pub autoplay_radio: bool,
    /// Skip tracks marked disliked (skip-disliked-songs).
    pub skip_disliked: bool,
    /// Tracks start paused instead of playing (disable-autoplay).
    pub start_paused: bool,
    pub volume_curve: VolumeCurve,
    /// Previous restarts the track when more than this many seconds in.
    pub restart_threshold: f64,
    /// Seconds for SeekBy shortcuts (pear-desktop#4713).
    pub seek_step: f64,
    /// Volume step for VolumeBy shortcuts / scroll wheel (precise-volume).
    pub volume_step: f32,
    /// How many upcoming tracks to resolve early.
    pub prefetch: usize,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        Self {
            autoplay_radio: true,
            skip_disliked: false,
            start_paused: false,
            volume_curve: VolumeCurve::Linear,
            restart_threshold: 3.0,
            seek_step: 10.0,
            volume_step: 0.05,
            prefetch: 2,
        }
    }
}

/// What the player remembers between runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Persisted {
    pub volume: Option<f32>,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: prune_core::RepeatMode,
    pub rate: Option<f32>,
}
