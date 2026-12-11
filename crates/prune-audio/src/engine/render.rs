//! The render callback: mixer → rate → processor chain → volume → limiter → output, in 512-frame
//! blocks, leaving a timeline anchor per block. No locks, no allocation.
//!
//! Rune's pull output can ask again for frames it already took (a partial write, or a pause /
//! device handoff rolls its cursor back to the heard frame). The last ~1.4 s of output is kept
//! and replayed for those, so the stream stays a pure function of the output frame index and
//! the timeline stays true.

use super::deck::DeckReader;
use super::mixer::{Mixer, Switch};
use crate::dsp::stretch::{FrameMeta, RateStage};
use crate::dsp::{AtomicF32, AudioProcessor, ChainRt, Limiter, Ramp};
use crate::output::analyser::Tap;
use crate::output::{Anchor, Timeline};
use crate::{CrossfadeConfig, SkipSilenceConfig};
use crossbeam_queue::ArrayQueue;
use rune_media::AudioRenderInfo;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const BLOCK: usize = 512;
const HISTORY: usize = 1 << 16;
/// Pause/resume fade.
const TRANSPORT_FADE_SECS: f32 = 0.012;

pub(crate) enum RenderCmd {
    SetCurrent(DeckReader, Switch),
    SetNext(Option<DeckReader>),
    PromoteNext(Switch),
    Clear,
    Crossfade(Option<CrossfadeConfig>),
    SkipSilence(Option<SkipSilenceConfig>),
}

/// Control → audio thread.
pub(crate) struct RenderCtrl {
    pub(crate) playing: AtomicBool,
    pub(crate) volume: AtomicF32,
    pub(crate) muted: AtomicBool,
    pub(crate) rate: AtomicF32,
    pub(crate) preserve_pitch: AtomicBool,
}

pub(crate) const NONE: u64 = u64::MAX;

/// Audio thread → control.
pub(crate) struct RenderStatus {
    pub(crate) starved: AtomicBool,
    /// Tag of a track that ran out with nothing after it, and the output frame where its
    /// silence starts.
    pub(crate) ended_tag: AtomicU64,
    pub(crate) ended_frame: AtomicU64,
    /// Output frame from which the transport is fully faded out (`NONE` while not parked).
    pub(crate) parked_frame: AtomicU64,
}

impl RenderStatus {
    pub(crate) fn new() -> Self {
        Self {
            starved: AtomicBool::new(false),
            ended_tag: AtomicU64::new(NONE),
            ended_frame: AtomicU64::new(NONE),
            parked_frame: AtomicU64::new(NONE),
        }
    }
}

pub(crate) struct Render {
    pub(crate) mixer: Mixer,
    rate: RateStage,
    chain: ChainRt,
    limiter: Limiter,
    ctrl: Arc<RenderCtrl>,
    status: Arc<RenderStatus>,
    cmds: Arc<ArrayQueue<RenderCmd>>,
    timeline: Arc<Timeline>,
    tap: Arc<Tap>,
    work: Vec<f32>,
    meta: Vec<FrameMeta>,
    history: Vec<f32>,
    next_frame: u64,
    transport: Ramp,
    gain: f32,
    gain_coef: f32,
    last: FrameMeta,
    out_rate: f64,
}

pub(crate) struct RenderParts {
    pub(crate) mixer: Mixer,
    pub(crate) chain: ChainRt,
    pub(crate) ctrl: Arc<RenderCtrl>,
    pub(crate) status: Arc<RenderStatus>,
    pub(crate) cmds: Arc<ArrayQueue<RenderCmd>>,
    pub(crate) timeline: Arc<Timeline>,
    pub(crate) tap: Arc<Tap>,
    pub(crate) sample_rate: u32,
}

impl Render {
    pub(crate) fn new(p: RenderParts) -> Self {
        let mut limiter = Limiter::new(-1.0).with_id("engine-limiter");
        limiter.prepare(p.sample_rate, 2);
        let sr = p.sample_rate as f32;
        Self {
            mixer: p.mixer,
            rate: RateStage::new(),
            chain: p.chain,
            limiter,
            gain: p.ctrl.volume.load(),
            ctrl: p.ctrl,
            status: p.status,
            cmds: p.cmds,
            timeline: p.timeline,
            tap: p.tap,
            work: vec![0.0; BLOCK * 2],
            meta: vec![FrameMeta::default(); BLOCK],
            history: vec![0.0; HISTORY * 2],
            next_frame: 0,
            transport: Ramp::new(0.0, TRANSPORT_FADE_SECS * sr),
            gain_coef: 1.0 - (-1.0 / (0.01 * sr)).exp(),
            last: FrameMeta::default(),
            out_rate: f64::from(p.sample_rate),
        }
    }

    fn apply_cmds(&mut self) {
        for _ in 0..16 {
            let Some(cmd) = self.cmds.pop() else { break };
            match cmd {
                RenderCmd::SetCurrent(deck, how) => {
                    if matches!(how, Switch::Cut) {
                        // Don't let old audio buffered in the rate stage play after a cut.
                        self.rate.clear();
                    }
                    self.mixer.set_current(deck, how);
                }
                RenderCmd::SetNext(deck) => self.mixer.set_next(deck),
                RenderCmd::PromoteNext(how) => self.mixer.promote_next(how),
                RenderCmd::Clear => {
                    self.mixer.clear();
                    self.rate.clear();
                    self.last = FrameMeta::default();
                }
                RenderCmd::Crossfade(c) => self.mixer.crossfade = c,
                RenderCmd::SkipSilence(s) => self.mixer.skip = s,
            }
        }
    }

    /// The `AudioOutputSpec::on_render` callback.
    pub(crate) fn render(&mut self, out: &mut [f32], info: AudioRenderInfo) -> usize {
        let ch = usize::from(info.channels());
        if ch != 2 {
            // We open stereo without format negotiation, so this doesn't happen.
            out.iter_mut().for_each(|s| *s = 0.0);
            return out.len() / ch.max(1);
        }
        let n = out.len() / 2;
        self.apply_cmds();
        let start = info.frame_index();
        let mut done = 0;
        if start < self.next_frame {
            // Replay what was rendered before for these frames.
            let k = ((self.next_frame - start) as usize).min(n);
            for f in 0..k {
                let frame = start + f as u64;
                let (l, r) = if self.next_frame - frame <= HISTORY as u64 {
                    let h = (frame as usize % HISTORY) * 2;
                    (self.history[h], self.history[h + 1])
                } else {
                    (0.0, 0.0)
                };
                out[f * 2] = l;
                out[f * 2 + 1] = r;
            }
            done = k;
        } else {
            self.next_frame = start;
        }
        while done < n {
            let k = (n - done).min(BLOCK);
            self.block(k);
            out[done * 2..(done + k) * 2].copy_from_slice(&self.work[..k * 2]);
            done += k;
        }
        n
    }

    fn block(&mut self, k: usize) {
        let playing = self.ctrl.playing.load(Ordering::Relaxed);
        self.rate.set_rate(
            f64::from(self.ctrl.rate.load()),
            self.ctrl.preserve_pitch.load(Ordering::Relaxed),
        );
        self.transport.set(if playing { 1.0 } else { 0.0 });
        let parked = !playing && self.transport.value == 0.0;
        self.mixer.starved = false;
        let work = &mut self.work[..k * 2];
        let meta = &mut self.meta[..k];
        if parked {
            work.iter_mut().for_each(|s| *s = 0.0);
            meta.iter_mut().for_each(|m| {
                *m = FrameMeta {
                    live: false,
                    ..self.last
                }
            });
            if self.status.parked_frame.load(Ordering::Relaxed) == NONE {
                self.status
                    .parked_frame
                    .store(self.next_frame, Ordering::Release);
            }
        } else {
            self.status.parked_frame.store(NONE, Ordering::Release);
            self.rate.render(&mut self.mixer, work, meta);
            for f in work.as_chunks_mut::<2>().0 {
                let g = self.transport.next(1.0);
                f[0] *= g;
                f[1] *= g;
            }
            self.chain.process(work);
            let target = if self.ctrl.muted.load(Ordering::Relaxed) {
                0.0
            } else {
                self.ctrl.volume.load().max(0.0)
            };
            for f in work.as_chunks_mut::<2>().0 {
                self.gain += (target - self.gain) * self.gain_coef;
                f[0] *= self.gain;
                f[1] *= self.gain;
            }
            self.limiter.process(work);
        }
        self.last = meta[k - 1];

        // History (for replays) and the visualizer tap.
        for (f, s) in work.as_chunks::<2>().0.iter().enumerate() {
            let h = ((self.next_frame as usize + f) % HISTORY) * 2;
            self.history[h] = s[0];
            self.history[h + 1] = s[1];
        }
        self.tap.write(self.next_frame, work);

        // Timeline anchors: one per stretch of same track/generation/liveness.
        let mut s = 0;
        for f in 1..=k {
            let brk = f == k
                || meta[f].tag != meta[s].tag
                || meta[f].live != meta[s].live
                || (meta[f].pos - meta[f - 1].pos).abs() > 0.05;
            if brk {
                let len = f - s;
                let slope = if !meta[s].live {
                    0.0
                } else if len > 1 {
                    (meta[f - 1].pos - meta[s].pos) / (len - 1) as f64
                } else {
                    self.rate.rate() / self.out_rate
                };
                self.timeline.push(Anchor {
                    start: self.next_frame + s as u64,
                    tag: meta[s].tag,
                    pos: meta[s].pos,
                    slope,
                    live: meta[s].live,
                });
                s = f;
            }
        }

        // Status.
        self.status
            .starved
            .store(playing && self.mixer.starved, Ordering::Relaxed);
        if self.mixer.ended {
            if self.status.ended_frame.load(Ordering::Relaxed) == NONE
                && let Some(f) = meta.iter().position(|m| !m.live)
            {
                self.status.ended_tag.store(meta[f].tag, Ordering::Relaxed);
                self.status
                    .ended_frame
                    .store(self.next_frame + f as u64, Ordering::Release);
            }
        } else if self.status.ended_frame.load(Ordering::Relaxed) != NONE {
            self.status.ended_frame.store(NONE, Ordering::Release);
            self.status.ended_tag.store(NONE, Ordering::Relaxed);
        }
        self.next_frame += k as u64;
    }
}
