//! Lookahead peak limiter: the engine's last stage, so EQ boosts, loudness gain and crossfade
//! overlaps never clip. Gain is the box-filtered running minimum of the required gain over the
//! lookahead window, which provably reaches each peak's gain by the time that peak plays.

use super::AudioProcessor;

pub struct Limiter {
    id: String,
    ceiling: f32,
    lookahead_secs: f32,
    release_secs: f32,
    channels: usize,
    len: usize,
    /// Delayed audio, `len` frames.
    delay: Vec<f32>,
    /// Monotonic deque of (frame index, required gain) for the running minimum.
    deque: Vec<(u64, f32)>,
    dq_head: usize,
    dq_len: usize,
    /// Running minimums for the box filter (`len + 1` of them).
    boxed: Vec<f32>,
    box_sum: f64,
    t: u64,
    gain: f32,
    release: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new(-1.0)
    }
}

impl Limiter {
    /// A limiter with id `"limiter"`, `ceiling_db` dBFS, 1.5 ms lookahead and 80 ms release.
    pub fn new(ceiling_db: f32) -> Self {
        let mut l = Self {
            id: "limiter".into(),
            ceiling: super::db_to_gain(ceiling_db.min(0.0)),
            lookahead_secs: 0.0015,
            release_secs: 0.08,
            channels: 2,
            len: 0,
            delay: Vec::new(),
            deque: Vec::new(),
            dq_head: 0,
            dq_len: 0,
            boxed: Vec::new(),
            box_sum: 0.0,
            t: 0,
            gain: 1.0,
            release: 0.0,
        };
        l.prepare(48_000, 2);
        l
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    /// Latency in frames.
    pub fn latency(&self) -> usize {
        self.len
    }

    fn dq_push(&mut self, idx: u64, g: f32) {
        let cap = self.deque.len();
        while self.dq_len > 0 {
            let back = (self.dq_head + self.dq_len - 1) % cap;
            if self.deque[back].1 >= g {
                self.dq_len -= 1;
            } else {
                break;
            }
        }
        let at = (self.dq_head + self.dq_len) % cap;
        self.deque[at] = (idx, g);
        self.dq_len += 1;
    }
}

impl AudioProcessor for Limiter {
    fn id(&self) -> &str {
        &self.id
    }

    fn prepare(&mut self, sample_rate: u32, channels: u16) {
        self.channels = usize::from(channels).max(1);
        self.len = ((self.lookahead_secs * sample_rate as f32) as usize).max(1);
        self.delay = vec![0.0; self.len * self.channels];
        self.deque = vec![(0, 1.0); self.len + 2];
        self.boxed = vec![1.0; self.len + 1];
        self.release = (-1.0 / (self.release_secs * sample_rate as f32)).exp();
        self.reset();
    }

    fn process(&mut self, interleaved: &mut [f32]) {
        let ch = self.channels;
        let n = self.len as u64;
        for frame in interleaved.chunks_exact_mut(ch) {
            let peak = frame.iter().fold(0f32, |m, s| {
                m.max(if s.is_finite() { s.abs() } else { 0.0 })
            });
            let need = if peak > self.ceiling {
                self.ceiling / peak
            } else {
                1.0
            };
            let t = self.t;
            self.dq_push(t, need);
            // Drop entries older than the window [t - n, t].
            while self.dq_len > 0 && self.deque[self.dq_head].0 + n < t {
                self.dq_head = (self.dq_head + 1) % self.deque.len();
                self.dq_len -= 1;
            }
            let min = self.deque[self.dq_head].1;
            let slot = (t % (n + 1)) as usize;
            self.box_sum += f64::from(min) - f64::from(self.boxed[slot]);
            self.boxed[slot] = min;
            if slot == 0 {
                // Re-sum now and then so rounding can't drift.
                self.box_sum = self.boxed.iter().map(|&v| f64::from(v)).sum();
            }
            let avg = (self.box_sum / (n + 1) as f64) as f32;
            self.gain = if avg < self.gain {
                avg
            } else {
                avg + (self.gain - avg) * self.release
            };

            let d = (t % n) as usize * ch;
            for (c, s) in frame.iter_mut().enumerate() {
                let x = if s.is_finite() { *s } else { 0.0 };
                let out = self.delay[d + c] * self.gain;
                self.delay[d + c] = x;
                // Box filtering keeps us under the ceiling; the clamp only catches rounding.
                *s = out.clamp(-self.ceiling, self.ceiling);
            }
            self.t += 1;
        }
    }

    fn reset(&mut self) {
        self.delay.iter_mut().for_each(|s| *s = 0.0);
        self.boxed.iter_mut().for_each(|s| *s = 1.0);
        self.box_sum = self.boxed.len() as f64;
        self.dq_head = 0;
        self.dq_len = 0;
        self.t = 0;
        self.gain = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_the_ceiling_without_touching_quiet_audio() {
        let mut l = Limiter::new(-1.0);
        l.prepare(48_000, 2);
        let ceiling = crate::dsp::db_to_gain(-1.0);
        let mut buf: Vec<f32> = (0..48_000)
            .flat_map(|i| {
                let env = if (12_000..24_000).contains(&i) {
                    3.0
                } else {
                    0.5
                };
                let s = (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * env;
                [s, -s]
            })
            .collect();
        let orig = buf.clone();
        l.process(&mut buf);
        let peak = buf.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak <= ceiling + 1e-6, "peak {peak}");
        // How hard it worked: the loud part comes out near the ceiling, not squashed.
        let loud = buf[2 * 20_000..2 * 23_000]
            .iter()
            .fold(0f32, |m, s| m.max(s.abs()));
        assert!(loud > ceiling * 0.97, "loud part only reaches {loud}");
        // Quiet audio before the burst passes through (delayed by the lookahead).
        let lat = l.latency();
        for i in 1_000..10_000 {
            assert!((buf[2 * (i + lat)] - orig[2 * i]).abs() < 1e-6);
        }
    }
}
