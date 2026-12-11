//! The output side: Rune's `AudioOutput` in pull mode, the frame → track-time [`Timeline`] and
//! the visualizer tap.
//!
//! Rune's `AudioOutput` only plays to the system default output device (it follows default
//! device changes on its own), so there is no device picker: [`output_devices`] reports the
//! default alone.

pub mod analyser;
pub mod timeline;

pub use timeline::{Anchor, Timeline};

use crate::{EngineConfig, EngineError, OutputDevice, OutputMode};
use rune_media::{AudioOutput, AudioOutputSpec, AudioRenderInfo, SampleFormat};

pub(crate) fn open(
    cfg: &EngineConfig,
    render: impl Fn(&mut [f32], AudioRenderInfo) -> usize + Send + Sync + 'static,
) -> Result<AudioOutput, EngineError> {
    let spec = AudioOutputSpec::new(SampleFormat::F32, cfg.sample_rate, 2)
        .target_latency(cfg.target_latency)
        .app_name("Prune")
        .stream_name("Music")
        .on_render(render);
    let out = match cfg.output {
        OutputMode::Device => AudioOutput::open(spec),
        OutputMode::Silent => AudioOutput::open_silent(spec),
    };
    out.map_err(|e| EngineError::Output(e.to_string()))
}

/// Output devices. Only the system default: Rune's `AudioOutput` has no device selection.
pub fn output_devices() -> Vec<OutputDevice> {
    vec![OutputDevice {
        id: "default".into(),
        name: "System default".into(),
        is_default: true,
    }]
}
