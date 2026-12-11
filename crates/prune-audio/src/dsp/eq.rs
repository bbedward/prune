//! 10-band graphic equalizer: peaking biquads at octave centers, a preamp, and presets.
//! Gains change live through [`EqualizerHandle`] (atomics), without rebuilding the chain.

use super::biquad::{Coeffs, State};
use super::{AtomicF32, AudioProcessor, db_to_gain};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub const EQ_BANDS: usize = 10;
pub const EQ_FREQUENCIES: [f32; EQ_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];
/// One octave wide.
const Q: f64 = std::f64::consts::SQRT_2;
const MAX_CHANNELS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EqPreset {
    Flat,
    BassBoost,
    Treble,
    Vocal,
    Rock,
    Pop,
    Electronic,
    Jazz,
    Classical,
}

impl EqPreset {
    pub const ALL: [EqPreset; 9] = [
        EqPreset::Flat,
        EqPreset::BassBoost,
        EqPreset::Treble,
        EqPreset::Vocal,
        EqPreset::Rock,
        EqPreset::Pop,
        EqPreset::Electronic,
        EqPreset::Jazz,
        EqPreset::Classical,
    ];

    pub fn name(self) -> &'static str {
        match self {
            EqPreset::Flat => "Flat",
            EqPreset::BassBoost => "Bass boost",
            EqPreset::Treble => "Treble",
            EqPreset::Vocal => "Vocal",
            EqPreset::Rock => "Rock",
            EqPreset::Pop => "Pop",
            EqPreset::Electronic => "Electronic",
            EqPreset::Jazz => "Jazz",
            EqPreset::Classical => "Classical",
        }
    }

    /// Band gains in dB, low to high.
    pub fn gains(self) -> [f32; EQ_BANDS] {
        match self {
            EqPreset::Flat => [0.0; EQ_BANDS],
            EqPreset::BassBoost => [6.0, 5.0, 4.0, 2.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            EqPreset::Treble => [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.5, 4.0, 5.0, 6.0],
            EqPreset::Vocal => [-2.0, -1.5, -1.0, 0.5, 2.0, 3.5, 3.5, 2.0, 0.5, -1.0],
            EqPreset::Rock => [5.0, 4.0, 3.0, 1.5, -0.5, -1.0, 0.5, 2.5, 3.5, 4.5],
            EqPreset::Pop => [-1.0, -0.5, 0.0, 1.5, 3.5, 3.5, 1.5, 0.0, -0.5, -1.0],
            EqPreset::Electronic => [4.5, 4.0, 1.0, 0.0, -2.0, 2.0, 1.0, 1.0, 4.0, 5.0],
            EqPreset::Jazz => [3.5, 2.5, 1.0, 2.0, -1.5, -1.5, 0.0, 1.5, 3.0, 3.5],
            EqPreset::Classical => [4.5, 3.5, 3.0, 2.5, -1.5, -1.5, 0.0, 2.0, 3.0, 3.5],
        }
    }
}

struct Params {
    gains: [AtomicF32; EQ_BANDS],
    preamp_db: AtomicF32,
    version: AtomicU64,
}

/// Live control of an [`Equalizer`] from any thread.
#[derive(Clone)]
pub struct EqualizerHandle {
    params: Arc<Params>,
}

impl EqualizerHandle {
    pub fn set_band(&self, band: usize, gain_db: f32) {
        if let Some(g) = self.params.gains.get(band) {
            g.store(gain_db.clamp(-24.0, 24.0));
            self.params.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn set_gains(&self, gains: [f32; EQ_BANDS]) {
        for (g, v) in self.params.gains.iter().zip(gains) {
            g.store(v.clamp(-24.0, 24.0));
        }
        self.params.version.fetch_add(1, Ordering::Release);
    }

    pub fn set_preset(&self, preset: EqPreset) {
        self.set_gains(preset.gains());
    }

    pub fn set_preamp(&self, gain_db: f32) {
        self.params.preamp_db.store(gain_db.clamp(-24.0, 24.0));
        self.params.version.fetch_add(1, Ordering::Release);
    }

    pub fn gains(&self) -> [f32; EQ_BANDS] {
        std::array::from_fn(|i| self.params.gains[i].load())
    }

    pub fn preamp(&self) -> f32 {
        self.params.preamp_db.load()
    }
}

pub struct Equalizer {
    id: String,
    params: Arc<Params>,
    seen: u64,
    sample_rate: f64,
    channels: usize,
    coeffs: [Coeffs; EQ_BANDS],
    active: [bool; EQ_BANDS],
    preamp: f32,
    states: [[State; EQ_BANDS]; MAX_CHANNELS],
}

impl Default for Equalizer {
    fn default() -> Self {
        Self::new()
    }
}

impl Equalizer {
    /// A flat equalizer with id `"equalizer"`.
    pub fn new() -> Self {
        Self {
            id: "equalizer".into(),
            params: Arc::new(Params {
                gains: std::array::from_fn(|_| AtomicF32::new(0.0)),
                preamp_db: AtomicF32::new(0.0),
                version: AtomicU64::new(1),
            }),
            seen: 0,
            sample_rate: 48_000.0,
            channels: 2,
            coeffs: [Coeffs::IDENTITY; EQ_BANDS],
            active: [false; EQ_BANDS],
            preamp: 1.0,
            states: [[State::default(); EQ_BANDS]; MAX_CHANNELS],
        }
    }

    pub fn with_preset(preset: EqPreset) -> Self {
        let eq = Self::new();
        eq.handle().set_preset(preset);
        eq
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    pub fn handle(&self) -> EqualizerHandle {
        EqualizerHandle {
            params: self.params.clone(),
        }
    }

    fn update(&mut self) {
        let v = self.params.version.load(Ordering::Acquire);
        if v == self.seen {
            return;
        }
        self.seen = v;
        for (i, f) in EQ_FREQUENCIES.iter().enumerate() {
            let g = f64::from(self.params.gains[i].load());
            self.coeffs[i] = Coeffs::peaking(self.sample_rate, f64::from(*f), Q, g);
            self.active[i] = self.coeffs[i] != Coeffs::IDENTITY;
        }
        self.preamp = db_to_gain(self.params.preamp_db.load());
    }

    /// Combined magnitude response in dB at `freq` (preamp included).
    pub fn response_db(&mut self, freq: f64) -> f64 {
        self.update();
        let bands: f64 = self
            .coeffs
            .iter()
            .map(|c| c.response_db(self.sample_rate, freq))
            .sum();
        bands + 20.0 * f64::from(self.preamp).log10()
    }
}

impl AudioProcessor for Equalizer {
    fn id(&self) -> &str {
        &self.id
    }

    fn prepare(&mut self, sample_rate: u32, channels: u16) {
        self.sample_rate = f64::from(sample_rate);
        self.channels = usize::from(channels).clamp(1, MAX_CHANNELS);
        self.seen = 0;
        self.update();
        self.reset();
    }

    fn process(&mut self, interleaved: &mut [f32]) {
        self.update();
        let ch = self.channels;
        for frame in interleaved.chunks_exact_mut(ch) {
            for (c, s) in frame.iter_mut().enumerate() {
                let mut x = f64::from(*s * self.preamp);
                let st = &mut self.states[c];
                for b in 0..EQ_BANDS {
                    if self.active[b] {
                        x = st[b].tick(&self.coeffs[b], x);
                    }
                }
                *s = x as f32;
            }
        }
    }

    fn reset(&mut self) {
        for ch in &mut self.states {
            for s in ch {
                s.reset();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_at_centers() {
        let mut eq = Equalizer::new();
        eq.prepare(48_000, 2);
        let h = eq.handle();
        for band in 0..EQ_BANDS {
            let mut gains = [0.0; EQ_BANDS];
            gains[band] = 9.0;
            h.set_gains(gains);
            let f = f64::from(EQ_FREQUENCIES[band]);
            let r = eq.response_db(f);
            assert!((r - 9.0).abs() < 0.05, "band {band} at {f} Hz: {r} dB");
            // Two octaves away the band does little.
            let away = if f * 4.0 < 20_000.0 { f * 4.0 } else { f / 4.0 };
            let far = eq.response_db(away);
            assert!(far < 2.0, "band {band} leaks {far} dB at {away} Hz");
        }
        h.set_preset(EqPreset::Flat);
        h.set_preamp(-3.0);
        assert!((eq.response_db(1_000.0) + 3.0).abs() < 1e-6);
    }

    #[test]
    fn sine_gain_matches_response() {
        let mut eq = Equalizer::new();
        eq.prepare(48_000, 2);
        let mut gains = [0.0; EQ_BANDS];
        gains[5] = 6.0; // 1 kHz
        gains[2] = -6.0; // 125 Hz
        eq.handle().set_gains(gains);
        for (freq, expect) in [
            (1_000.0f32, eq.response_db(1_000.0)),
            (125.0, eq.response_db(125.0)),
        ] {
            eq.reset();
            let mut buf: Vec<f32> = (0..48_000)
                .flat_map(|i| {
                    let s = (i as f32 * freq * std::f32::consts::TAU / 48_000.0).sin() * 0.25;
                    [s, s]
                })
                .collect();
            eq.process(&mut buf);
            let peak = buf[48_000..].iter().fold(0f32, |m, s| m.max(s.abs()));
            let got = 20.0 * f64::from(peak / 0.25).log10();
            assert!(
                (got - expect).abs() < 0.1,
                "{freq} Hz: {got} dB vs {expect} dB"
            );
        }
    }
}
