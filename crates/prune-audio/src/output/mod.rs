//! The output side: the [`OutputSink`] the render callback plays through, the frame → track-time
//! [`Timeline`] and the visualizer tap.
//!
//! Sinks: Rune's `AudioOutput` in pull mode (`rune-output`, the desktop default), cpal
//! (`cpal-output`; always the output on iOS and Android, which Rune doesn't support), and a
//! clock-paced silent sink for [`OutputMode::Silent`] when Rune isn't built in. Each plays only
//! the system default device and follows it, so [`output_devices`] reports the default alone.

pub mod analyser;
#[cfg(cpal_out)]
mod cpal;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(rune_out)]
mod rune;
#[cfg(not(rune_out))]
mod silent;
pub mod timeline;

pub use timeline::{Anchor, Timeline};

use crate::{EngineConfig, EngineError, OutputDevice};
use std::sync::Arc;
use std::time::Duration;

/// The output [`Engine`](crate::Engine) plays through: `"rune"` or `"cpal"` (`"none"` when
/// neither is built in and only [`OutputMode::Silent`](crate::OutputMode::Silent) works).
pub const BACKEND: &str = if cfg!(rune_out) {
    "rune"
} else if cfg!(cpal_out) {
    "cpal"
} else {
    "none"
};

/// What a render call is for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RenderInfo {
    /// Output frame index of the first frame asked for. It can go back to frames rendered before
    /// (a rewound pull cursor, or a stream rebuilt from the heard frame); those are replayed.
    pub(crate) frame_index: u64,
    pub(crate) channels: u16,
}

/// Fills interleaved `f32` frames; returns the frames written.
pub(crate) type Renderer = Arc<dyn Fn(&mut [f32], RenderInfo) -> usize + Send + Sync>;

#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code, reason = "each output sends some of these")]
pub(crate) enum OutputEvent {
    /// The device is gone and no other could be opened (yet; it keeps trying).
    Lost(String),
    /// Playing on another device now.
    Changed(String),
    /// The OS took the output away (an iOS audio session interruption: a call, an alarm).
    Interrupted,
    /// The interruption is over; `resume` when the OS says playback should carry on.
    InterruptionEnded { resume: bool },
}

/// An output stream that pulls audio from the render callback.
pub(crate) trait OutputSink: Send + Sync {
    /// Starts or resumes the stream.
    fn play(&self);
    /// Stops the stream (the engine fades out before it calls this).
    fn pause(&self);
    /// The output frame coming out of the speakers now: frames rendered minus the latency.
    fn heard_frames(&self) -> u64;
    /// Audio handed to the device but not heard yet.
    fn latency(&self) -> Duration;
    fn sample_rate(&self) -> u32;
    /// Called by the control thread every tick: device events, and rebuilding a broken stream.
    fn poll(&self) -> Vec<OutputEvent>;
}

#[cfg(rune_out)]
pub(crate) fn open(cfg: &EngineConfig, _rate: u32, render: Renderer) -> Result<Arc<dyn OutputSink>, EngineError> {
    Ok(Arc::new(rune::RuneSink::open(cfg, render)?))
}

#[cfg(not(rune_out))]
pub(crate) fn open(cfg: &EngineConfig, rate: u32, render: Renderer) -> Result<Arc<dyn OutputSink>, EngineError> {
    match cfg.output {
        crate::OutputMode::Silent => Ok(Arc::new(silent::SilentSink::open(rate, render)?)),
        #[cfg(cpal_out)]
        crate::OutputMode::Device => Ok(Arc::new(cpal::CpalSink::open(rate, render)?)),
        #[cfg(not(cpal_out))]
        crate::OutputMode::Device => Err(EngineError::Output("built without an audio output".into())),
    }
}

/// The rate the engine renders at: `cfg.sample_rate`, unless cpal's device can't play it.
pub(crate) fn sample_rate(cfg: &EngineConfig) -> u32 {
    #[cfg(cpal_out)]
    if cfg.output == crate::OutputMode::Device {
        return cpal::device_rate(cfg.sample_rate);
    }
    cfg.sample_rate
}

/// Output devices. Only the system default: the outputs follow it and have no device selection.
pub fn output_devices() -> Vec<OutputDevice> {
    vec![OutputDevice { id: "default".into(), name: "System default".into(), is_default: true }]
}
