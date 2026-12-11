//! Feed-forward soft-knee compressor modeled on WebAudio's `DynamicsCompressorNode` (Pear's
//! audio-compressor plugin used one): stereo-linked peak detection, attack/release smoothing
//! in the dB domain, and WebAudio-style automatic makeup gain unless a fixed makeup is set.

use super::{AtomicF32, AudioProcessor, db_to_gain};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorParams {
    pub threshold_db: f32,
    pub knee_db: f32,
    pub ratio: f32,
    /// Seconds.
    pub attack: f32,
    /// Seconds.
    pub release: f32,
    /// Fixed makeup gain in dB; `None` derives it from the curve like WebAudio does.
    pub makeup_db: Option<f32>,
}

impl Default for CompressorParams {
    /// WebAudio's defaults.
    fn default() -> Self {
        Self {
            threshold_db: -24.0,
            knee_db: 30.0,
            ratio: 12.0,
            attack: 0.003,
            release: 0.25,
            makeup_db: None,
        }
    }
}

impl CompressorParams {
    /// Static curve: output level for an input level, both in dB.
    pub fn curve(&self, x: f32) -> f32 {
        let (t, w, r) = (
            self.threshold_db,
            self.knee_db.max(0.0),
            self.ratio.max(1.0),
        );
        let d = x - t;
        if 2.0 * d < -w {
            x
        } else if w > 0.0 && 2.0 * d.abs() <= w {
            x + (1.0 / r - 1.0) * (d + w / 2.0).powi(2) / (2.0 * w)
        } else {
            t + d / r
        }
    }

    pub fn makeup(&self) -> f32 {
        // WebAudio: makeup = (1 / full_range_gain)^0.6, where full_range_gain is the curve at 0 dBFS.
        self.makeup_db.unwrap_or_else(|| -0.6 * self.curve(0.0))
    }
}

struct Shared {
    threshold: AtomicF32,
    knee: AtomicF32,
    ratio: AtomicF32,
    attack: AtomicF32,
    release: AtomicF32,
    /// NaN = automatic.
    makeup: AtomicF32,
    reduction: AtomicF32,
}

/// Live control of a [`Compressor`] from any thread, plus its gain reduction meter.
#[derive(Clone)]
pub struct CompressorHandle {
    shared: Arc<Shared>,
}

impl CompressorHandle {
    pub fn set(&self, p: CompressorParams) {
        let s = &self.shared;
        s.threshold.store(p.threshold_db.clamp(-100.0, 0.0));
        s.knee.store(p.knee_db.clamp(0.0, 40.0));
        s.ratio.store(p.ratio.clamp(1.0, 20.0));
        s.attack.store(p.attack.clamp(0.0, 1.0));
        s.release.store(p.release.clamp(0.0, 1.0));
        s.makeup.store(p.makeup_db.unwrap_or(f32::NAN));
    }

    pub fn params(&self) -> CompressorParams {
        self.shared.params()
    }

    /// Current gain reduction in dB (≥ 0), for a meter.
    pub fn reduction_db(&self) -> f32 {
        self.shared.reduction.load()
    }
}

impl Shared {
    fn params(&self) -> CompressorParams {
        let s = self;
        let m = s.makeup.load();
        CompressorParams {
            threshold_db: s.threshold.load(),
            knee_db: s.knee.load(),
            ratio: s.ratio.load(),
            attack: s.attack.load(),
            release: s.release.load(),
            makeup_db: (!m.is_nan()).then_some(m),
        }
    }
}

pub struct Compressor {
    id: String,
    shared: Arc<Shared>,
    sample_rate: f32,
    channels: usize,
    /// Smoothed gain in dB (≤ 0).
    gain_db: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self::new(CompressorParams::default())
    }
}

impl Compressor {
    /// A compressor with id `"compressor"`.
    pub fn new(params: CompressorParams) -> Self {
        let shared = Arc::new(Shared {
            threshold: AtomicF32::new(0.0),
            knee: AtomicF32::new(0.0),
            ratio: AtomicF32::new(1.0),
            attack: AtomicF32::new(0.0),
            release: AtomicF32::new(0.0),
            makeup: AtomicF32::new(f32::NAN),
            reduction: AtomicF32::new(0.0),
        });
        CompressorHandle {
            shared: shared.clone(),
        }
        .set(params);
        Self {
            id: "compressor".into(),
            shared,
            sample_rate: 48_000.0,
            channels: 2,
            gain_db: 0.0,
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    pub fn handle(&self) -> CompressorHandle {
        CompressorHandle {
            shared: self.shared.clone(),
        }
    }
}

fn coeff(seconds: f32, sample_rate: f32) -> f32 {
    if seconds <= 0.0 {
        0.0
    } else {
        (-1.0 / (seconds * sample_rate)).exp()
    }
}

impl AudioProcessor for Compressor {
    fn id(&self) -> &str {
        &self.id
    }

    fn prepare(&mut self, sample_rate: u32, channels: u16) {
        self.sample_rate = sample_rate as f32;
        self.channels = usize::from(channels).max(1);
        self.reset();
    }

    fn process(&mut self, interleaved: &mut [f32]) {
        let p = self.shared.params();
        let att = coeff(p.attack, self.sample_rate);
        let rel = coeff(p.release, self.sample_rate);
        let makeup = db_to_gain(p.makeup());
        let mut max_red = 0f32;
        for frame in interleaved.chunks_exact_mut(self.channels) {
            let peak = frame.iter().fold(0f32, |m, s| m.max(s.abs()));
            let level = 20.0 * peak.max(1e-6).log10();
            let target = p.curve(level) - level;
            let c = if target < self.gain_db { att } else { rel };
            self.gain_db = target + (self.gain_db - target) * c;
            let g = db_to_gain(self.gain_db) * makeup;
            for s in frame {
                *s *= g;
            }
            max_red = max_red.max(-self.gain_db);
        }
        self.shared.reduction.store(max_red);
    }

    fn reset(&mut self) {
        self.gain_db = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amp: f32, secs: f32) -> Vec<f32> {
        (0..(48_000.0 * secs) as usize)
            .flat_map(|i| {
                let s = (i as f32 * 1_000.0 * std::f32::consts::TAU / 48_000.0).sin() * amp;
                [s, s]
            })
            .collect()
    }

    fn peak_db(buf: &[f32]) -> f32 {
        20.0 * buf.iter().fold(0f32, |m, s| m.max(s.abs())).log10()
    }

    #[test]
    fn hard_knee_gain_reduction() {
        let p = CompressorParams {
            threshold_db: -24.0,
            knee_db: 0.0,
            ratio: 4.0,
            attack: 0.001,
            release: 0.2,
            makeup_db: Some(0.0),
        };
        let mut c = Compressor::new(p);
        c.prepare(48_000, 2);
        let mut buf = sine(0.5, 1.0); // -6 dBFS
        c.process(&mut buf);
        // -6 dB in, 18 dB over: -24 + 18/4 = -19.5 dB out, 13.5 dB of reduction.
        let out = peak_db(&buf[48_000..]);
        assert!((out + 19.5).abs() < 0.6, "output peak {out} dB");
        assert!((c.handle().reduction_db() - 13.5).abs() < 0.6);

        // Below threshold: untouched.
        c.reset();
        let mut quiet = sine(0.01, 0.5); // -40 dBFS
        let orig = quiet.clone();
        c.process(&mut quiet);
        assert!(quiet.iter().zip(&orig).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn web_audio_defaults() {
        let p = CompressorParams::default();
        // Inside the 30 dB knee the curve bends smoothly; far above it's threshold + d/ratio.
        assert!((p.curve(-60.0) + 60.0).abs() < 1e-6);
        assert!((p.curve(12.0) - (-24.0 + 36.0 / 12.0)).abs() < 1e-4);
        assert!(p.curve(-24.0) < -24.0 && p.curve(-24.0) > -30.0);
        assert!(p.makeup() > 0.0);
        let mut c = Compressor::default();
        c.prepare(48_000, 2);
        let mut buf = sine(1.0, 0.5);
        c.process(&mut buf);
        assert!(c.handle().reduction_db() > 10.0);
    }
}
