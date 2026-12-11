//! Track-level mixing on the audio thread: the current deck, gapless hand-off to the preloaded
//! deck, crossfades (at the end of a track or on a manual change), short cut fades, and
//! skip-silence. Runs as the [`FrameSource`] feeding the rate stage.

use super::deck::DeckReader;
use crate::dsp::stretch::{FrameMeta, FrameSource};
use crate::{CrossfadeConfig, CrossfadeCurve, SkipSilenceConfig};
use crossbeam_queue::ArrayQueue;
use std::sync::Arc;

/// A cut (no crossfade) still fades the old track out over 10 ms.
const CUT_FADE_SECS: f64 = 0.01;
const MAX_FRAMES: usize = 16_384;

struct Outgoing {
    deck: DeckReader,
    t: usize,
    len: usize,
    curve: CrossfadeCurve,
}

pub(crate) enum Switch {
    Cut,
    Crossfade(CrossfadeConfig),
}

pub(crate) struct Mixer {
    pub(crate) current: Option<DeckReader>,
    /// Preloaded: takes over at the end of `current` (or a crossfade before it).
    pub(crate) next: Option<DeckReader>,
    /// Loaded while playing with crossfade on: starts fading in once it has audio.
    incoming: Option<(DeckReader, CrossfadeConfig)>,
    outgoing: Option<Outgoing>,
    pub(crate) crossfade: Option<CrossfadeConfig>,
    pub(crate) skip: Option<SkipSilenceConfig>,
    silent_run: usize,
    heard_sound: bool,
    scratch: Vec<f32>,
    scratch_meta: Vec<FrameMeta>,
    rate: f64,
    garbage: Arc<ArrayQueue<DeckReader>>,
    last: FrameMeta,
    // Per-pull status for the control thread.
    pub(crate) starved: bool,
    pub(crate) ended: bool,
}

impl Mixer {
    pub(crate) fn new(rate: u32, garbage: Arc<ArrayQueue<DeckReader>>) -> Self {
        Self {
            current: None,
            next: None,
            incoming: None,
            outgoing: None,
            crossfade: None,
            skip: None,
            silent_run: 0,
            heard_sound: false,
            scratch: vec![0.0; MAX_FRAMES * 2],
            scratch_meta: vec![FrameMeta::default(); MAX_FRAMES],
            rate: f64::from(rate),
            garbage,
            last: FrameMeta::default(),
            starved: false,
            ended: false,
        }
    }

    pub(crate) fn discard(&self, deck: DeckReader) {
        // Freed by the control thread. If the queue is somehow full it drops here.
        let _ = self.garbage.push(deck);
    }

    fn start_fade(&mut self, old: DeckReader, secs: f64, curve: CrossfadeCurve) {
        if let Some(o) = self.outgoing.take() {
            self.discard(o.deck);
        }
        if old.ended {
            self.discard(old);
            return;
        }
        let len = ((secs * self.rate) as usize).max(1);
        self.outgoing = Some(Outgoing {
            deck: old,
            t: 0,
            len,
            curve,
        });
    }

    /// Makes `deck` current.
    pub(crate) fn set_current(&mut self, deck: DeckReader, how: Switch) {
        if let Some((d, _)) = self.incoming.take() {
            self.discard(d);
        }
        self.heard_sound = false;
        self.silent_run = 0;
        self.ended = false;
        match (self.current.take(), how) {
            (None, _) => self.current = Some(deck),
            (Some(old), Switch::Cut) => {
                self.start_fade(old, CUT_FADE_SECS, CrossfadeCurve::Linear);
                self.current = Some(deck);
            }
            (Some(old), Switch::Crossfade(cfg)) => {
                // The old track keeps playing until the new one has audio.
                self.current = Some(old);
                self.incoming = Some((deck, cfg));
            }
        }
    }

    pub(crate) fn set_next(&mut self, deck: Option<DeckReader>) {
        if let Some(old) = std::mem::replace(&mut self.next, deck) {
            self.discard(old);
        }
    }

    pub(crate) fn promote_next(&mut self, how: Switch) {
        if let Some(next) = self.next.take() {
            self.set_current(next, how);
        }
    }

    pub(crate) fn clear(&mut self) {
        for d in [
            self.current.take(),
            self.next.take(),
            self.incoming.take().map(|x| x.0),
            self.outgoing.take().map(|o| o.deck),
        ]
        .into_iter()
        .flatten()
        {
            self.discard(d);
        }
        self.last = FrameMeta::default();
    }

    fn maybe_start_crossfade(&mut self) {
        if self.outgoing.is_some() {
            return;
        }
        if let Some((deck, cfg)) = self.incoming.take() {
            let current_done = self.current.as_ref().is_none_or(|c| c.ended);
            if deck.has_data() || current_done {
                let old = self.current.replace(deck);
                if let Some(old) = old {
                    self.start_fade(old, cfg.duration, cfg.curve);
                }
            } else {
                self.incoming = Some((deck, cfg));
            }
            return;
        }
        // Crossfade into the preloaded track before the current one ends.
        let (Some(cfg), Some(cur), Some(next)) = (self.crossfade, &self.current, &self.next) else {
            return;
        };
        let Some(dur) = cur.duration() else { return };
        if cfg.duration > 0.0 && cur.pos >= dur - cfg.duration && !cur.ended && next.has_data() {
            let remaining = (dur - cur.pos).max(0.05);
            let next = self.next.take().expect("checked");
            let old = self.current.replace(next).expect("checked");
            self.heard_sound = false;
            self.start_fade(old, remaining.min(cfg.duration), cfg.curve);
        }
    }

    /// Reads the current deck into `out`, applying skip-silence. Returns frames written.
    fn read_current(&mut self, out: &mut [f32], meta: &mut [FrameMeta]) -> usize {
        let n = out.len() / 2;
        let mut w = 0;
        let mut budget = (self.rate * 2.0) as usize; // skip at most 2 s per call
        while w < n {
            let Some(cur) = self.current.as_mut() else {
                break;
            };
            let (got, st) = cur.read(&mut out[w * 2..], &mut meta[w..]);
            let skipping = self
                .skip
                .filter(|s| !(s.only_beginning && self.heard_sound) && self.outgoing.is_none());
            if let Some(cfg) = skipping {
                let thr = crate::dsp::db_to_gain(cfg.threshold_db);
                let min = (cfg.min_duration * self.rate) as usize;
                let mut keep = w;
                for f in w..w + got {
                    let loud = out[f * 2].abs().max(out[f * 2 + 1].abs()) >= thr;
                    if loud {
                        self.silent_run = 0;
                        self.heard_sound = true;
                    } else {
                        self.silent_run += 1;
                    }
                    if loud || self.silent_run <= min || budget == 0 {
                        out.copy_within(f * 2..f * 2 + 2, keep * 2);
                        meta[keep] = meta[f];
                        keep += 1;
                    } else {
                        budget -= 1;
                    }
                }
                w = keep;
            } else {
                w += got;
            }
            if st.ended {
                // Gapless: carry straight on into the preloaded track.
                if let Some(next) = self.next.take() {
                    let old = self.current.replace(next).expect("current");
                    self.discard(old);
                    self.heard_sound = false;
                    self.silent_run = 0;
                    continue;
                }
                if let Some((deck, _)) = self.incoming.take() {
                    let old = self.current.replace(deck).expect("current");
                    self.discard(old);
                    continue;
                }
                self.ended = true;
                break;
            }
            if st.starved {
                self.starved = true;
                break;
            }
            if got == 0 {
                break;
            }
        }
        w
    }

    fn mix_outgoing(&mut self, out: &mut [f32]) {
        let n = out.len() / 2;
        let Some(o) = self.outgoing.as_mut() else {
            return;
        };
        let (got, _) = o
            .deck
            .read(&mut self.scratch[..n * 2], &mut self.scratch_meta[..n]);
        self.scratch[got * 2..n * 2]
            .iter_mut()
            .for_each(|s| *s = 0.0);
        for f in 0..n {
            let t = (o.t as f32 / o.len as f32).min(1.0);
            let (g_out, g_in) = o.curve.gains(t);
            out[f * 2] = out[f * 2] * g_in + self.scratch[f * 2] * g_out;
            out[f * 2 + 1] = out[f * 2 + 1] * g_in + self.scratch[f * 2 + 1] * g_out;
            o.t += 1;
        }
        if o.t >= o.len || (got == 0 && o.deck.ended) {
            let o = self.outgoing.take().expect("outgoing");
            self.discard(o.deck);
        }
    }
}

impl FrameSource for Mixer {
    fn pull(&mut self, out: &mut [f32], meta: &mut [FrameMeta]) {
        let n = out.len() / 2;
        let mut done = 0;
        while done < n {
            // Chunked so the outgoing scratch buffer always fits.
            let k = (n - done).min(MAX_FRAMES);
            let o = &mut out[done * 2..(done + k) * 2];
            let m = &mut meta[done..done + k];
            self.maybe_start_crossfade();
            let w = self.read_current(o, m);
            if w > 0 {
                self.last = m[w - 1];
            }
            let idle = self.current.as_ref().map_or(
                FrameMeta {
                    live: false,
                    ..self.last
                },
                |c| c.idle_meta(),
            );
            o[w * 2..].iter_mut().for_each(|s| *s = 0.0);
            m[w..].iter_mut().for_each(|x| *x = idle);
            self.mix_outgoing(o);
            done += k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LoadId;
    use crate::engine::deck::test_deck;
    use crate::engine::{tag, tag_id};

    fn mixer() -> Mixer {
        Mixer::new(48_000, Arc::new(ArrayQueue::new(64)))
    }

    fn pull(m: &mut Mixer, frames: usize) -> (Vec<f32>, Vec<FrameMeta>) {
        let mut out = vec![0.0; frames * 2];
        let mut meta = vec![FrameMeta::default(); frames];
        for (o, mm) in out.chunks_mut(1024).zip(meta.chunks_mut(512)) {
            m.pull(o, mm);
        }
        (out, meta)
    }

    #[test]
    fn gapless_hand_off_has_no_gap() {
        let mut m = mixer();
        m.set_current(test_deck(1, 10_000, |_| 0.5), Switch::Cut);
        m.set_next(Some(test_deck(2, 10_000, |_| -0.5)));
        let (out, meta) = pull(&mut m, 15_000);
        // Every frame is audio: 10 000 from the first deck, then the second straight after.
        assert!(meta.iter().all(|x| x.live));
        assert!(out[..20_000].iter().all(|&s| s == 0.5));
        assert!(out[20_000..].iter().all(|&s| s == -0.5));
        assert_eq!(tag_id(meta[9_999].tag), LoadId(1));
        assert_eq!(meta[10_000].tag, tag(LoadId(2), 0));
        assert_eq!(meta[10_000].pos, 0.0);
        assert!((meta[14_999].pos - 4_999.0 / 48_000.0).abs() < 1e-9);
        assert!(!m.ended);
        let (_, meta) = pull(&mut m, 6_000);
        assert!(m.ended && !meta[5_999].live);
    }

    #[test]
    fn crossfade_gains_sum_to_one() {
        let mut m = mixer();
        m.crossfade = Some(CrossfadeConfig {
            duration: 0.1,
            curve: CrossfadeCurve::Linear,
        });
        // 0.5 s and 0.5 s of DC: the mix stays at 1.0 through the fade.
        m.set_current(test_deck(1, 24_000, |_| 1.0), Switch::Cut);
        m.set_next(Some(test_deck(2, 24_000, |_| 1.0)));
        let (out, meta) = pull(&mut m, 30_000);
        assert!(
            out.iter().all(|&s| (s - 1.0).abs() < 1e-5),
            "the sum dips: {:?}",
            out.iter().cloned().fold(2.0f32, f32::min)
        );
        // The new track took over 0.1 s before the old one's end.
        let first_new = meta
            .iter()
            .position(|x| tag_id(x.tag) == LoadId(2))
            .unwrap();
        assert!(
            (first_new as i64 - 19_200).abs() <= 512,
            "crossfade started at {first_new}"
        );

        // Different levels: out = a·g_out + b·g_in, checked mid-fade.
        let mut m = mixer();
        m.crossfade = Some(CrossfadeConfig {
            duration: 0.1,
            curve: CrossfadeCurve::EqualPower,
        });
        m.set_current(test_deck(1, 24_000, |_| 0.8), Switch::Cut);
        m.set_next(Some(test_deck(2, 24_000, |_| 0.2)));
        let (out, meta) = pull(&mut m, 30_000);
        let start = meta
            .iter()
            .position(|x| tag_id(x.tag) == LoadId(2))
            .unwrap();
        // The fade is timed to finish exactly as the old track ends.
        let len = 24_000 - start;
        let mid = start + len / 2;
        let (go, gi) = CrossfadeCurve::EqualPower.gains((len / 2) as f32 / len as f32);
        assert!((out[mid * 2] - (0.8 * go + 0.2 * gi)).abs() < 1e-3);
    }

    #[test]
    fn skips_long_silences() {
        let mut m = mixer();
        m.skip = Some(SkipSilenceConfig {
            threshold_db: -50.0,
            min_duration: 0.25,
            only_beginning: false,
        });
        // 1 s tone, 2 s silence, 1 s tone.
        let tone = |i: usize| (i as f32 * 0.05).sin() * 0.5;
        m.set_current(
            test_deck(1, 192_000, move |i| {
                if (48_000..144_000).contains(&i) {
                    0.0
                } else {
                    tone(i)
                }
            }),
            Switch::Cut,
        );
        let (_, meta) = pull(&mut m, 120_000);
        // 1 s of tone + 0.25 s of the silence + 1 s of tone ≈ 2.25 s of output for 4 s of track.
        let live = meta.iter().take_while(|x| x.live).count();
        assert!((live as i64 - 108_000).abs() < 600, "played {live} frames");
        // The track position jumps over the skipped silence.
        let jump = meta
            .windows(2)
            .position(|w| w[1].pos - w[0].pos > 0.5)
            .unwrap();
        assert!(
            (meta[jump].pos - 1.25).abs() < 0.01 && (meta[jump + 1].pos - 3.0).abs() < 0.01,
            "{:?} -> {:?}",
            meta[jump],
            meta[jump + 1]
        );

        // only_beginning: leading silence goes, the middle stays.
        let mut m = mixer();
        m.skip = Some(SkipSilenceConfig {
            threshold_db: -50.0,
            min_duration: 0.0,
            only_beginning: true,
        });
        m.set_current(
            test_deck(1, 96_000, move |i| {
                if i < 24_000 || (48_000..60_000).contains(&i) {
                    0.0
                } else {
                    tone(i)
                }
            }),
            Switch::Cut,
        );
        let (_, meta) = pull(&mut m, 96_000);
        let live = meta.iter().take_while(|x| x.live).count();
        assert!((live as i64 - 72_000).abs() < 600, "played {live} frames");
    }
}
