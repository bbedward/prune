//! Fixed-ratio stereo resampling (AAC's 44.1 kHz to the output's 48 kHz) with rubato's FFT
//! resampler, delay-compensated so output frame 0 lines up with input frame 0.

use rubato::{FftFixedIn, Resampler as _};

pub(crate) struct Resampler {
    inner: FftFixedIn<f32>,
    ratio: f64,
    input: [Vec<f32>; 2],
    output: Vec<Vec<f32>>,
    /// Output frames still to drop to cancel the resampler's delay.
    skip: usize,
    in_total: u64,
    out_total: u64,
}

impl Resampler {
    pub(crate) fn new(from: u32, to: u32) -> Option<Self> {
        let inner = FftFixedIn::<f32>::new(from as usize, to as usize, 1024, 2, 2).ok()?;
        let output = vec![vec![0.0; inner.output_frames_max()]; 2];
        let skip = inner.output_delay();
        Some(Self {
            inner,
            ratio: f64::from(to) / f64::from(from),
            input: [Vec::with_capacity(4096), Vec::with_capacity(4096)],
            output,
            skip,
            in_total: 0,
            out_total: 0,
        })
    }

    pub(crate) fn reset(&mut self) {
        self.inner.reset();
        self.input[0].clear();
        self.input[1].clear();
        self.skip = self.inner.output_delay();
        self.in_total = 0;
        self.out_total = 0;
    }

    /// Feeds interleaved stereo; appends whatever output is ready to `out` (interleaved stereo).
    pub(crate) fn push(&mut self, interleaved: &[f32], out: &mut Vec<f32>) {
        for f in interleaved.as_chunks::<2>().0 {
            self.input[0].push(f[0]);
            self.input[1].push(f[1]);
        }
        self.in_total += (interleaved.len() / 2) as u64;
        loop {
            let need = self.inner.input_frames_next();
            if self.input[0].len() < need {
                break;
            }
            let res = self.inner.process_into_buffer(
                &[&self.input[0][..need], &self.input[1][..need]],
                &mut self.output,
                None,
            );
            let Ok((_, produced)) = res else { break };
            self.input[0].drain(..need);
            self.input[1].drain(..need);
            self.emit(produced, out, u64::MAX);
        }
    }

    /// At the end of the stream: pushes the tail through so the output length matches the input.
    pub(crate) fn flush(&mut self, out: &mut Vec<f32>) {
        let expected = (self.in_total as f64 * self.ratio).round() as u64;
        let mut guard = 0;
        while self.out_total < expected && guard < 8 {
            guard += 1;
            let have = self.input[0].len().min(self.inner.input_frames_next());
            let res = if have > 0 {
                let r = self.inner.process_partial_into_buffer(
                    Some(&[&self.input[0][..have], &self.input[1][..have]]),
                    &mut self.output,
                    None,
                );
                self.input[0].drain(..have);
                self.input[1].drain(..have);
                r
            } else {
                self.inner
                    .process_partial_into_buffer(None::<&[&[f32]]>, &mut self.output, None)
            };
            let Ok((_, produced)) = res else { break };
            self.emit(produced, out, expected);
        }
    }

    fn emit(&mut self, produced: usize, out: &mut Vec<f32>, limit: u64) {
        let start = self.skip.min(produced);
        self.skip -= start;
        for i in start..produced {
            if self.out_total >= limit {
                break;
            }
            out.push(self.output[0][i]);
            out.push(self.output[1][i]);
            self.out_total += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_and_alignment() {
        let mut r = Resampler::new(44_100, 48_000).unwrap();
        // A 441-sample period sine at 44.1 kHz is 100 Hz: 480 samples per period at 48 kHz.
        let input: Vec<f32> = (0..44_100 * 2)
            .flat_map(|i| {
                let s = (i as f32 * std::f32::consts::TAU / 441.0).sin() * 0.5;
                [s, s]
            })
            .collect();
        let mut out = Vec::new();
        for chunk in input.chunks(2 * 1000) {
            r.push(chunk, &mut out);
        }
        r.flush(&mut out);
        assert_eq!(out.len() / 2, 96_000);
        // Phase lines up: output frame 4800 (0.1 s) should match sin(2π·100·0.1) = 0.
        for k in [4800usize, 24_000, 48_120] {
            let t = k as f32 / 48_000.0;
            let expect = (t * 100.0 * std::f32::consts::TAU).sin() * 0.5;
            assert!(
                (out[k * 2] - expect).abs() < 0.02,
                "frame {k}: {} vs {expect}",
                out[k * 2]
            );
        }
    }
}
