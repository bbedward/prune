//! Playback rate: passthrough at 1×, varispeed (cubic Hermite resampling, pitch follows) or
//! WSOLA time-stretching (pitch kept). Every frame carries its track position ([`FrameMeta`])
//! through the stage, so the clock stays exact whatever the rate.
//!
//! All buffers are allocated up front; `render` runs on the audio thread.

/// Where a rendered frame came from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FrameMeta {
    /// Track time of this frame, seconds.
    pub pos: f64,
    /// Which load/seek this frame belongs to (see `engine::tag`).
    pub tag: u64,
    /// Real audio moving forward (false for silence while paused, buffering or ended).
    pub live: bool,
}

/// Something that fills exactly `out.len() / 2` stereo frames.
pub(crate) trait FrameSource {
    fn pull(&mut self, out: &mut [f32], meta: &mut [FrameMeta]);
}

const W: usize = 1536; // 32 ms window at 48 kHz
const HS: usize = W / 2; // synthesis hop
const TOL: usize = 384; // ±8 ms search
const IN_CAP: usize = 16_384; // input frames buffered

pub(crate) struct RateStage {
    rate: f64,
    preserve_pitch: bool,
    /// Input frames not yet consumed, stereo, `len` frames from index 0.
    inb: Vec<f32>,
    inm: Vec<FrameMeta>,
    len: usize,
    // Varispeed read position (frames into `inb`).
    vpos: f64,
    // WSOLA.
    window: Vec<f32>,
    acc: Vec<f32>,
    ready: Vec<f32>,
    ready_meta: Vec<FrameMeta>,
    ready_len: usize,
    ready_at: usize,
    ana: f64,
    /// Where the last chosen segment naturally continues (next hop's match target).
    next_natural: usize,
    started: bool,
    mode: Mode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Pass,
    Vari,
    Wsola,
}

impl RateStage {
    pub(crate) fn new() -> Self {
        let window = (0..W)
            .map(|n| 0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / W as f32).cos())
            .collect();
        Self {
            rate: 1.0,
            preserve_pitch: true,
            inb: vec![0.0; IN_CAP * 2],
            inm: vec![FrameMeta::default(); IN_CAP],
            len: 0,
            vpos: 1.0,
            window,
            acc: vec![0.0; W * 2],
            ready: vec![0.0; HS * 2],
            ready_meta: vec![FrameMeta::default(); HS],
            ready_len: 0,
            ready_at: 0,
            ana: 0.0,
            next_natural: 0,
            started: false,
            mode: Mode::Pass,
        }
    }

    pub(crate) fn rate(&self) -> f64 {
        self.rate
    }

    pub(crate) fn set_rate(&mut self, rate: f64, preserve_pitch: bool) {
        self.rate = rate.clamp(0.25, 4.0);
        self.preserve_pitch = preserve_pitch;
    }

    /// Drops buffered input (after a hard cut, where old audio must not play on).
    pub(crate) fn clear(&mut self) {
        self.len = 0;
        self.ready_len = 0;
        self.ready_at = 0;
        self.started = false;
        self.vpos = 1.0;
    }

    fn wanted_mode(&self) -> Mode {
        if (self.rate - 1.0).abs() < 1e-4 {
            Mode::Pass
        } else if self.preserve_pitch {
            Mode::Wsola
        } else {
            Mode::Vari
        }
    }

    /// Fills `out` (stereo) and `meta`, one entry per output frame.
    pub(crate) fn render(
        &mut self,
        src: &mut impl FrameSource,
        out: &mut [f32],
        meta: &mut [FrameMeta],
    ) {
        let want = self.wanted_mode();
        if want != self.mode {
            self.switch_mode(want);
        }
        match self.mode {
            Mode::Pass => self.pass(src, out, meta),
            Mode::Vari => self.vari(src, out, meta),
            Mode::Wsola => self.wsola(src, out, meta),
        }
    }

    fn switch_mode(&mut self, to: Mode) {
        // Keep unplayed input so nothing is skipped; WSOLA output already made plays first.
        match self.mode {
            Mode::Vari => {
                let start = (self.vpos.floor() as usize).min(self.len);
                self.consume(start);
            }
            Mode::Wsola => {
                let start = self.next_natural.min(self.len);
                self.consume(start);
            }
            Mode::Pass => {}
        }
        self.vpos = 0.0;
        self.started = false;
        self.mode = to;
    }

    fn consume(&mut self, frames: usize) {
        let frames = frames.min(self.len);
        if frames == 0 {
            return;
        }
        self.inb.copy_within(frames * 2..self.len * 2, 0);
        self.inm.copy_within(frames..self.len, 0);
        self.len -= frames;
    }

    /// Makes sure at least `frames` input frames are buffered.
    fn fill(&mut self, src: &mut impl FrameSource, frames: usize) {
        let frames = frames.min(IN_CAP);
        if self.len < frames {
            let (a, b) = (self.len, frames);
            src.pull(&mut self.inb[a * 2..b * 2], &mut self.inm[a..b]);
            self.len = b;
        }
    }

    fn drain_ready(&mut self, out: &mut [f32], meta: &mut [FrameMeta], mut done: usize) -> usize {
        let n = out.len() / 2;
        while done < n && self.ready_at < self.ready_len {
            out[done * 2] = self.ready[self.ready_at * 2];
            out[done * 2 + 1] = self.ready[self.ready_at * 2 + 1];
            meta[done] = self.ready_meta[self.ready_at];
            self.ready_at += 1;
            done += 1;
        }
        done
    }

    fn pass(&mut self, src: &mut impl FrameSource, out: &mut [f32], meta: &mut [FrameMeta]) {
        let n = out.len() / 2;
        let mut done = self.drain_ready(out, meta, 0);
        // Leftover input from another mode first.
        let k = self.len.min(n - done);
        out[done * 2..(done + k) * 2].copy_from_slice(&self.inb[..k * 2]);
        meta[done..done + k].copy_from_slice(&self.inm[..k]);
        self.consume(k);
        done += k;
        if done < n {
            src.pull(&mut out[done * 2..], &mut meta[done..]);
        }
    }

    fn vari(&mut self, src: &mut impl FrameSource, out: &mut [f32], meta: &mut [FrameMeta]) {
        let n = out.len() / 2;
        let mut f = self.drain_ready(out, meta, 0);
        while f < n {
            // Output frames we can make with the input buffer's room.
            let room = ((IN_CAP as f64 - 4.0 - self.vpos) / self.rate)
                .floor()
                .max(1.0) as usize;
            let chunk = (n - f).min(room);
            let need = (self.vpos + chunk as f64 * self.rate).floor() as usize + 3;
            self.fill(src, need);
            for _ in 0..chunk {
                let i = self.vpos.floor() as usize;
                let t = (self.vpos - i as f64) as f32;
                let i1 = i.max(1);
                for c in 0..2 {
                    let y0 = self.inb[(i1 - 1) * 2 + c];
                    let y1 = self.inb[i * 2 + c];
                    let y2 = self.inb[(i + 1) * 2 + c];
                    let y3 = self.inb[(i + 2) * 2 + c];
                    out[f * 2 + c] = hermite(y0, y1, y2, y3, t);
                }
                let (m1, m2) = (self.inm[i], self.inm[i + 1]);
                meta[f] = m1;
                if m1.tag == m2.tag && m1.live && m2.live {
                    meta[f].pos = m1.pos + (m2.pos - m1.pos) * f64::from(t);
                }
                self.vpos += self.rate;
                f += 1;
            }
            // Keep one frame of history for the interpolator.
            let drop = (self.vpos.floor() as usize).saturating_sub(1);
            self.consume(drop);
            self.vpos -= drop as f64;
        }
    }

    fn wsola(&mut self, src: &mut impl FrameSource, out: &mut [f32], meta: &mut [FrameMeta]) {
        let n = out.len() / 2;
        let mut done = self.drain_ready(out, meta, 0);
        while done < n {
            self.hop(src);
            done = self.drain_ready(out, meta, done);
        }
    }

    /// One WSOLA hop: picks the input segment that best continues the last one, overlap-adds
    /// it, and leaves `HS` finished frames in `ready`.
    fn hop(&mut self, src: &mut impl FrameSource) {
        if !self.started {
            self.acc.iter_mut().for_each(|s| *s = 0.0);
            self.ana = 0.0;
            self.next_natural = 0;
        }
        let nominal = self.ana.round() as usize;
        self.fill(src, nominal + TOL + W + 1);
        let chosen = if !self.started {
            nominal
        } else {
            let natural = self.next_natural;
            let lo = nominal.saturating_sub(TOL);
            let hi = (nominal + TOL).min(self.len.saturating_sub(W));
            self.best_match(natural, lo, hi)
        };
        // Overlap-add the windowed segment.
        for k in 0..W {
            let w = self.window[k];
            self.acc[k * 2] += self.inb[(chosen + k) * 2] * w;
            self.acc[k * 2 + 1] += self.inb[(chosen + k) * 2 + 1] * w;
        }
        self.ready[..HS * 2].copy_from_slice(&self.acc[..HS * 2]);
        self.ready_meta[..HS].copy_from_slice(&self.inm[chosen..chosen + HS]);
        self.ready_len = HS;
        self.ready_at = 0;
        self.acc.copy_within(HS * 2.., 0);
        self.acc[(W - HS) * 2..].iter_mut().for_each(|s| *s = 0.0);
        self.started = true;
        self.next_natural = chosen + HS;
        self.ana += HS as f64 * self.rate;
        // Forget input nothing will look at again.
        let keep_from = self
            .next_natural
            .min((self.ana.round() as usize).saturating_sub(TOL));
        self.consume(keep_from);
        self.next_natural -= keep_from;
        self.ana -= keep_from as f64;
    }

    /// Candidate start in `lo..=hi` whose first half-window best matches `natural`'s
    /// (normalized cross-correlation on a mono mix, coarse then fine).
    fn best_match(&self, natural: usize, lo: usize, hi: usize) -> usize {
        if hi <= lo {
            return lo.min(self.len.saturating_sub(W));
        }
        let score = |cand: usize| -> f32 {
            let (mut xy, mut yy) = (0f32, 1e-9f32);
            let mut k = 0;
            while k < HS {
                let x = self.inb[(natural + k) * 2] + self.inb[(natural + k) * 2 + 1];
                let y = self.inb[(cand + k) * 2] + self.inb[(cand + k) * 2 + 1];
                xy += x * y;
                yy += y * y;
                k += 2;
            }
            xy / yy.sqrt()
        };
        let mut best = lo;
        let mut best_s = f32::MIN;
        let mut c = lo;
        while c <= hi {
            let s = score(c);
            if s > best_s {
                best_s = s;
                best = c;
            }
            c += 4;
        }
        let (flo, fhi) = (best.saturating_sub(3).max(lo), (best + 3).min(hi));
        for c in flo..=fhi {
            let s = score(c);
            if s > best_s {
                best_s = s;
                best = c;
            }
        }
        best
    }
}

#[inline]
fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 220 Hz sine whose frames carry their own time.
    struct Sine {
        i: u64,
    }
    impl FrameSource for Sine {
        fn pull(&mut self, out: &mut [f32], meta: &mut [FrameMeta]) {
            for (f, m) in out.as_chunks_mut::<2>().0.iter_mut().zip(meta) {
                let t = self.i as f64 / 48_000.0;
                let s = (t * 220.0 * std::f64::consts::TAU).sin() as f32 * 0.5;
                f[0] = s;
                f[1] = s;
                *m = FrameMeta {
                    pos: t,
                    tag: 1,
                    live: true,
                };
                self.i += 1;
            }
        }
    }

    fn run(rate: f64, pitch: bool) -> (Vec<f32>, Vec<FrameMeta>, u64) {
        let mut stage = RateStage::new();
        stage.set_rate(rate, pitch);
        let mut src = Sine { i: 0 };
        let (mut out, mut meta) = (Vec::new(), Vec::new());
        for _ in 0..200 {
            let mut o = vec![0.0; 480 * 2];
            let mut m = vec![FrameMeta::default(); 480];
            stage.render(&mut src, &mut o, &mut m);
            out.extend(o);
            meta.extend(m);
        }
        (out, meta, src.i)
    }

    /// Zero crossings per second of the left channel, after the start-up.
    fn freq(out: &[f32]) -> f64 {
        let l: Vec<f32> = out.chunks(2).map(|f| f[0]).skip(9600).collect();
        let z = l.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        z as f64 / (l.len() as f64 / 48_000.0)
    }

    #[test]
    fn positions_follow_rate() {
        for (rate, pitch) in [
            (1.0, true),
            (1.5, true),
            (0.75, true),
            (2.0, false),
            (0.5, false),
        ] {
            let (out, meta, _) = run(rate, pitch);
            let n = meta.len();
            // Over 2 s of output, track time advances 2·rate s.
            let dt = meta[n - 1].pos - meta[9600].pos;
            let expect = (n - 1 - 9600) as f64 / 48_000.0 * rate;
            assert!((dt - expect).abs() < 0.02, "rate {rate}: {dt} vs {expect}");
            let f = freq(&out);
            let expect_f = if pitch { 220.0 } else { 220.0 * rate };
            assert!(
                (f - expect_f).abs() < expect_f * 0.03,
                "rate {rate} pitch {pitch}: {f} Hz"
            );
        }
    }

    #[test]
    fn wsola_output_is_smooth() {
        let (out, _, _) = run(1.25, true);
        let l: Vec<f32> = out.chunks(2).map(|f| f[0]).skip(4800).collect();
        // A 220 Hz sine at 0.5 changes by at most ~0.0144 per sample; allow a little slack.
        let max_step = l
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0f32, f32::max);
        assert!(max_step < 0.03, "discontinuity of {max_step}");
        let peak = l.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.05, "level {peak}");
    }
}
