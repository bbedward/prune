//! [`OutputSink`] over Rune's `AudioOutput` in pull mode. It follows the default device itself.

use super::{OutputEvent, OutputSink, RenderInfo, Renderer};
use crate::{EngineConfig, EngineError, OutputMode};
use rune_media::{AudioEvent, AudioOutput, AudioOutputSpec, SampleFormat};
use std::time::Duration;

pub(crate) struct RuneSink {
    out: AudioOutput,
}

impl RuneSink {
    pub(crate) fn open(cfg: &EngineConfig, render: Renderer) -> Result<Self, EngineError> {
        let spec = AudioOutputSpec::new(SampleFormat::F32, cfg.sample_rate, 2)
            .target_latency(cfg.target_latency)
            .app_name("Prune")
            .stream_name("Music")
            .on_render(move |out: &mut [f32], info| {
                render(out, RenderInfo { frame_index: info.frame_index(), channels: info.channels() })
            });
        let out = match cfg.output {
            OutputMode::Device => AudioOutput::open(spec),
            OutputMode::Silent => AudioOutput::open_silent(spec),
        };
        out.map(|out| Self { out }).map_err(|e| EngineError::Output(e.to_string()))
    }
}

impl OutputSink for RuneSink {
    fn play(&self) {
        self.out.play();
    }

    fn pause(&self) {
        self.out.pause();
    }

    fn heard_frames(&self) -> u64 {
        self.out.position().heard_frames()
    }

    fn latency(&self) -> Duration {
        self.out.position().latency()
    }

    fn sample_rate(&self) -> u32 {
        self.out.sample_rate()
    }

    fn poll(&self) -> Vec<OutputEvent> {
        let events = self.out.take_events().into_iter();
        events
            .filter_map(|ev| match ev {
                AudioEvent::DeviceLost(m) => Some(OutputEvent::Lost(m)),
                AudioEvent::DeviceChanged { sample_rate, channels } => {
                    Some(OutputEvent::Changed(format!("{sample_rate} Hz, {channels} ch")))
                }
                _ => None,
            })
            .collect()
    }
}
