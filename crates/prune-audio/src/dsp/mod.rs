//! DSP: the processor trait and chain, built-in processors (equalizer, compressor, limiter) and
//! the playback-rate stage.

pub mod biquad;
mod chain;
mod compressor;
mod eq;
mod limiter;
pub(crate) mod stretch;

pub(crate) use chain::ChainRt;
pub use chain::{ChainError, ProcessorChain};
pub use compressor::{Compressor, CompressorHandle, CompressorParams};
pub use eq::{EQ_BANDS, EQ_FREQUENCIES, EqPreset, Equalizer, EqualizerHandle};
pub use limiter::Limiter;

use std::sync::atomic::{AtomicU32, Ordering};

/// An effect in the [`ProcessorChain`]. `process` runs on the audio thread: it must not block,
/// allocate or panic (a panicking processor is bypassed and dropped).
pub trait AudioProcessor: Send {
    /// Unique within a chain.
    fn id(&self) -> &str;
    /// Called off the audio thread before the processor joins the chain.
    fn prepare(&mut self, sample_rate: u32, channels: u16);
    /// Interleaved samples, a whole number of frames.
    fn process(&mut self, interleaved: &mut [f32]);
    /// Forget filter state (called when it is un-bypassed).
    fn reset(&mut self) {}
}

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-9).log10()
}

/// An `f32` in an `AtomicU32`.
pub(crate) struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub(crate) fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    pub(crate) fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    pub(crate) fn store(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// A linear ramp toward a target, per frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ramp {
    pub(crate) value: f32,
    pub(crate) target: f32,
    step: f32,
}

impl Ramp {
    pub(crate) fn new(value: f32, frames: f32) -> Self {
        Self {
            value,
            target: value,
            step: 1.0 / frames.max(1.0),
        }
    }

    pub(crate) fn set(&mut self, target: f32) {
        self.target = target;
    }

    /// Moves at most `step * span` (`span` = max distance the ramp may need to travel, so a
    /// ramp over a large range keeps its duration).
    #[inline]
    pub(crate) fn next(&mut self, span: f32) -> f32 {
        let d = self.target - self.value;
        let s = self.step * span;
        self.value = if d.abs() <= s {
            self.target
        } else {
            self.value + s * d.signum()
        };
        self.value
    }
}
