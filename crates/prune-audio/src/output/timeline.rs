//! Output frame → track position map. The render callback leaves an [`Anchor`] for every block
//! it renders (more at seeks, track changes and pauses); readers look up the output's heard
//! frame to learn which track position is coming out of the speakers right now.
//!
//! Single writer (the audio thread), many readers, no locks: each slot is a seqlock.

use std::sync::atomic::{AtomicU64, Ordering, fence};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    /// Output frame index where this stretch starts.
    pub start: u64,
    /// Load id and seek generation of the audio (see `Engine`); 0 for nothing.
    pub tag: u64,
    /// Track time at `start`.
    pub pos: f64,
    /// Track seconds per output frame (0 when not moving).
    pub slope: f64,
    /// Whether real audio is moving forward (not paused, buffering or ended).
    pub live: bool,
}

impl Anchor {
    pub fn pos_at(&self, frame: u64) -> f64 {
        self.pos + frame.saturating_sub(self.start) as f64 * self.slope
    }
}

struct Slot {
    seq: AtomicU64,
    start: AtomicU64,
    tag: AtomicU64,
    pos: AtomicU64,
    slope: AtomicU64,
    live: AtomicU64,
}

pub struct Timeline {
    slots: Box<[Slot]>,
    count: AtomicU64,
}

impl Timeline {
    pub fn new(capacity: usize) -> Self {
        let slots = (0..capacity.max(2))
            .map(|_| Slot {
                seq: AtomicU64::new(0),
                start: AtomicU64::new(0),
                tag: AtomicU64::new(0),
                pos: AtomicU64::new(0),
                slope: AtomicU64::new(0),
                live: AtomicU64::new(0),
            })
            .collect();
        Self {
            slots,
            count: AtomicU64::new(0),
        }
    }

    /// Appends an anchor. Only one thread may push.
    pub fn push(&self, a: Anchor) {
        let i = self.count.load(Ordering::Relaxed);
        let slot = &self.slots[(i % self.slots.len() as u64) as usize];
        // Odd while writing; 2·(i+1) once anchor `i` is complete.
        slot.seq.store(2 * i + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        slot.start.store(a.start, Ordering::Relaxed);
        slot.tag.store(a.tag, Ordering::Relaxed);
        slot.pos.store(a.pos.to_bits(), Ordering::Relaxed);
        slot.slope.store(a.slope.to_bits(), Ordering::Relaxed);
        slot.live.store(u64::from(a.live), Ordering::Relaxed);
        slot.seq.store(2 * i + 2, Ordering::Release);
        self.count.store(i + 1, Ordering::Release);
    }

    fn read(&self, i: u64) -> Option<Anchor> {
        let slot = &self.slots[(i % self.slots.len() as u64) as usize];
        let want = 2 * i + 2;
        for _ in 0..4 {
            let s1 = slot.seq.load(Ordering::Acquire);
            if s1 != want {
                if s1 > want || s1 == want + 1 {
                    return None; // overwritten by a newer anchor
                }
                std::hint::spin_loop();
                continue;
            }
            let a = Anchor {
                start: slot.start.load(Ordering::Relaxed),
                tag: slot.tag.load(Ordering::Relaxed),
                pos: f64::from_bits(slot.pos.load(Ordering::Relaxed)),
                slope: f64::from_bits(slot.slope.load(Ordering::Relaxed)),
                live: slot.live.load(Ordering::Relaxed) != 0,
            };
            fence(Ordering::Acquire);
            if slot.seq.load(Ordering::Relaxed) == s1 {
                return Some(a);
            }
        }
        None
    }

    /// The newest anchor starting at or before `frame`.
    pub fn lookup(&self, frame: u64) -> Option<Anchor> {
        let count = self.count.load(Ordering::Acquire);
        let oldest = count.saturating_sub(self.slots.len() as u64 - 1);
        (oldest..count)
            .rev()
            .filter_map(|i| self.read(i))
            .find(|a| a.start <= frame)
    }

    /// The newest anchor written.
    pub fn latest(&self) -> Option<Anchor> {
        let count = self.count.load(Ordering::Acquire);
        count.checked_sub(1).and_then(|i| self.read(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_maps_heard_frames_to_track_time() {
        let t = Timeline::new(8);
        let rate = 1.0 / 48_000.0;
        // Track A from 10 s, then a seek to 100 s at frame 960, then paused at 1440.
        t.push(Anchor {
            start: 0,
            tag: 1,
            pos: 10.0,
            slope: rate,
            live: true,
        });
        t.push(Anchor {
            start: 480,
            tag: 1,
            pos: 10.01,
            slope: rate,
            live: true,
        });
        t.push(Anchor {
            start: 960,
            tag: 2,
            pos: 100.0,
            slope: rate,
            live: true,
        });
        t.push(Anchor {
            start: 1440,
            tag: 2,
            pos: 100.01,
            slope: 0.0,
            live: false,
        });
        let a = t.lookup(240).unwrap();
        assert_eq!(a.tag, 1);
        assert!((a.pos_at(240) - 10.005).abs() < 1e-9);
        assert!((t.lookup(1200).unwrap().pos_at(1200) - 100.005).abs() < 1e-9);
        let paused = t.lookup(5000).unwrap();
        assert!(!paused.live && paused.pos_at(5000) == 100.01);
        // A rollback re-renders from 1200: the newer anchor wins for frames after it.
        t.push(Anchor {
            start: 1200,
            tag: 3,
            pos: 0.0,
            slope: rate,
            live: true,
        });
        assert_eq!(t.lookup(1300).unwrap().tag, 3);
        assert_eq!(t.lookup(1000).unwrap().tag, 2);
        // Old anchors fall out of the ring.
        for i in 0..10 {
            t.push(Anchor {
                start: 2000 + i * 100,
                tag: 4,
                pos: 0.0,
                slope: rate,
                live: true,
            });
        }
        assert!(t.lookup(100).is_none());
        assert_eq!(t.latest().unwrap().start, 2900);
    }

    #[test]
    fn concurrent_readers_see_whole_anchors() {
        let t = std::sync::Arc::new(Timeline::new(64));
        let w = t.clone();
        let writer = std::thread::spawn(move || {
            for i in 0..200_000u64 {
                w.push(Anchor {
                    start: i,
                    tag: i,
                    pos: i as f64,
                    slope: i as f64,
                    live: true,
                });
            }
        });
        let mut seen = 0;
        while !writer.is_finished() {
            if let Some(a) = t.latest() {
                assert!(a.tag == a.start && a.pos == a.start as f64 && a.slope == a.pos);
                seen += 1;
            }
        }
        writer.join().unwrap();
        assert!(seen > 0);
    }
}
