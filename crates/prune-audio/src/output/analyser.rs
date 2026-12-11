//! Visualizer tap: the render callback writes a mono mix of every output frame into a lock-free
//! ring indexed by output frame; readers take the window ending at the frame being heard (so
//! the picture matches the sound) and run an FFT on their own thread.

use parking_lot::Mutex;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

const RING: usize = 1 << 15;

pub(crate) struct Tap {
    ring: Box<[AtomicU32]>,
    /// One past the newest frame written.
    written: AtomicU64,
    heard: Mutex<(u64, Instant, bool)>,
    sample_rate: u32,
}

impl Tap {
    pub(crate) fn new(sample_rate: u32) -> Arc<Self> {
        Arc::new(Self {
            ring: (0..RING).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicU64::new(0),
            heard: Mutex::new((0, Instant::now(), false)),
            sample_rate,
        })
    }

    /// Audio thread: stereo frames rendered at output frame `start`.
    pub(crate) fn write(&self, start: u64, stereo: &[f32]) {
        for (i, f) in stereo.as_chunks::<2>().0.iter().enumerate() {
            let idx = (start as usize + i) % RING;
            self.ring[idx].store(((f[0] + f[1]) * 0.5).to_bits(), Ordering::Relaxed);
        }
        let end = start + (stereo.len() / 2) as u64;
        self.written.store(end, Ordering::Release);
    }

    /// Control thread: the frame being heard now, and whether it's moving.
    pub(crate) fn set_heard(&self, frame: u64, playing: bool) {
        *self.heard.lock() = (frame, Instant::now(), playing);
    }

    fn end_frame(&self) -> u64 {
        let written = self.written.load(Ordering::Acquire);
        let (heard, at, playing) = *self.heard.lock();
        let ahead = if playing {
            (at.elapsed().as_secs_f64() * f64::from(self.sample_rate)) as u64
        } else {
            0
        };
        (heard + ahead).min(written)
    }
}

struct FftCache {
    planner: FftPlanner<f32>,
    fft: Option<(usize, Arc<dyn Fft<f32>>)>,
    buf: Vec<Complex32>,
    samples: Vec<f32>,
}

/// Visualizer handle: latest samples and FFT magnitudes. Cheap to clone.
#[derive(Clone)]
pub struct Analyser {
    tap: Arc<Tap>,
    fft: Arc<Mutex<FftCache>>,
}

impl Analyser {
    pub(crate) fn new(tap: Arc<Tap>) -> Self {
        Self {
            tap,
            fft: Arc::new(Mutex::new(FftCache {
                planner: FftPlanner::new(),
                fft: None,
                buf: Vec::new(),
                samples: Vec::new(),
            })),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.tap.sample_rate
    }

    /// Fills `out` with the latest mono samples (oldest first), ending at what's heard now.
    pub fn waveform(&self, out: &mut [f32]) {
        let n = out.len().min(RING / 2);
        let end = self.tap.end_frame();
        for (i, o) in out[..n].iter_mut().enumerate() {
            let frame = (end + i as u64).checked_sub(n as u64);
            *o = frame.map_or(0.0, |f| {
                f32::from_bits(self.tap.ring[f as usize % RING].load(Ordering::Relaxed))
            });
        }
        out[n..].iter_mut().for_each(|s| *s = 0.0);
    }

    /// Magnitude spectrum of the latest `fft_size` samples (Hann window): `fft_size / 2` bins,
    /// bin `k` at `k · sample_rate / fft_size` Hz, scaled so a full-scale sine reads about 1.0.
    pub fn spectrum(&self, fft_size: usize, out: &mut Vec<f32>) {
        let size = fft_size.clamp(32, RING / 2).next_power_of_two();
        let mut guard = self.fft.lock();
        let c = &mut *guard;
        c.samples.resize(size, 0.0);
        self.waveform(&mut c.samples);
        if c.fft.as_ref().is_none_or(|(s, _)| *s != size) {
            c.fft = Some((size, c.planner.plan_fft_forward(size)));
        }
        let fft = c.fft.as_ref().expect("planned").1.clone();
        c.buf.clear();
        c.buf.extend(c.samples.iter().enumerate().map(|(i, &s)| {
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / size as f32).cos();
            Complex32::new(s * w, 0.0)
        }));
        fft.process(&mut c.buf);
        // Hann's coherent gain is 0.5, so a sine of amplitude A peaks at A·size/4.
        let scale = 4.0 / size as f32;
        out.clear();
        out.extend(c.buf[..size / 2].iter().map(|v| v.norm() * scale));
    }

    /// [`spectrum`](Self::spectrum) in dBFS, floored at -120.
    pub fn spectrum_db(&self, fft_size: usize, out: &mut Vec<f32>) {
        self.spectrum(fft_size, out);
        out.iter_mut()
            .for_each(|v| *v = (20.0 * v.max(1e-6).log10()).max(-120.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_peaks_in_its_bin() {
        let tap = Tap::new(48_000);
        let freq = 1_500.0; // bin 32 of 1024 at 48 kHz
        let stereo: Vec<f32> = (0..8192)
            .flat_map(|i| {
                let s = (i as f32 * freq * std::f32::consts::TAU / 48_000.0).sin() * 0.5;
                [s, s]
            })
            .collect();
        tap.write(0, &stereo);
        tap.set_heard(8192, false);
        let a = Analyser::new(tap);
        let mut spec = Vec::new();
        a.spectrum(1024, &mut spec);
        assert_eq!(spec.len(), 512);
        let (peak_bin, peak) = spec
            .iter()
            .enumerate()
            .fold((0, 0f32), |m, (i, &v)| if v > m.1 { (i, v) } else { m });
        assert_eq!(peak_bin, 32);
        assert!((peak - 0.5).abs() < 0.05, "peak {peak}");
        let mut wave = vec![0.0; 16];
        a.waveform(&mut wave);
        assert!((wave[15] - stereo[8191 * 2]).abs() < 1e-6);
    }
}
