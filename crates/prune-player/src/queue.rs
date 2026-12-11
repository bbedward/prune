//! The play queue: order, shuffle and repeat, with no I/O.

use prune_core::{RepeatMode, Track};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Queue {
    items: Vec<Arc<Track>>,
    /// The unshuffled order, kept while shuffle is on so turning it off restores it.
    original: Option<Vec<Arc<Track>>>,
    index: Option<usize>,
    rng: u64,
}

impl Queue {
    pub fn new() -> Self {
        Self { rng: seed(), ..Default::default() }
    }

    pub fn items(&self) -> &[Arc<Track>] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn index(&self) -> Option<usize> {
        self.index
    }

    pub fn current(&self) -> Option<&Arc<Track>> {
        self.index.and_then(|i| self.items.get(i))
    }

    pub fn shuffled(&self) -> bool {
        self.original.is_some()
    }

    /// Replace everything; `start` becomes current. With shuffle on, the rest is shuffled
    /// around it.
    pub fn set(&mut self, tracks: Vec<Arc<Track>>, start: usize) {
        let shuffle = self.shuffled();
        self.items = tracks;
        self.original = None;
        self.index = if self.items.is_empty() { None } else { Some(start.min(self.items.len() - 1)) };
        if shuffle {
            self.set_shuffle(true);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.original = None;
        self.index = None;
    }

    pub fn append(&mut self, tracks: Vec<Arc<Track>>) {
        if let Some(orig) = &mut self.original {
            orig.extend(tracks.iter().cloned());
        }
        self.items.extend(tracks);
        if self.index.is_none() && !self.items.is_empty() {
            self.index = Some(0);
        }
    }

    /// Insert right after the current track.
    pub fn insert_next(&mut self, tracks: Vec<Arc<Track>>) {
        let at = self.index.map_or(0, |i| i + 1).min(self.items.len());
        if let Some(orig) = &mut self.original {
            let cur = self.index.and_then(|i| self.items.get(i)).cloned();
            let oat = cur.and_then(|c| orig.iter().position(|t| Arc::ptr_eq(t, &c))).map_or(orig.len(), |p| p + 1);
            for (k, t) in tracks.iter().enumerate() {
                orig.insert(oat + k, t.clone());
            }
        }
        for (k, t) in tracks.into_iter().enumerate() {
            self.items.insert(at + k, t);
        }
        if self.index.is_none() && !self.items.is_empty() {
            self.index = Some(0);
        }
    }

    pub fn remove(&mut self, i: usize) -> Option<Arc<Track>> {
        if i >= self.items.len() {
            return None;
        }
        let t = self.items.remove(i);
        if let Some(orig) = &mut self.original {
            if let Some(p) = orig.iter().position(|o| Arc::ptr_eq(o, &t)) {
                orig.remove(p);
            }
        }
        self.index = match self.index {
            _ if self.items.is_empty() => None,
            Some(cur) if i < cur => Some(cur - 1),
            Some(cur) if cur >= self.items.len() => Some(self.items.len() - 1),
            other => other,
        };
        Some(t)
    }

    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return;
        }
        let t = self.items.remove(from);
        self.items.insert(to, t);
        self.index = self.index.map(|cur| {
            if cur == from {
                to
            } else if from < cur && to >= cur {
                cur - 1
            } else if from > cur && to <= cur {
                cur + 1
            } else {
                cur
            }
        });
    }

    pub fn jump(&mut self, i: usize) -> Option<&Arc<Track>> {
        if i < self.items.len() {
            self.index = Some(i);
        }
        self.current()
    }

    /// The index after the current one, honouring repeat. `None` at the end with repeat off.
    pub fn next_index(&self, repeat: RepeatMode) -> Option<usize> {
        let cur = self.index?;
        match repeat {
            RepeatMode::One => Some(cur),
            _ if cur + 1 < self.items.len() => Some(cur + 1),
            RepeatMode::All if !self.items.is_empty() => Some(0),
            _ => None,
        }
    }

    /// Like `next_index`, but a user pressing Next moves on even with repeat-one.
    pub fn skip_index(&self, repeat: RepeatMode) -> Option<usize> {
        let r = if repeat == RepeatMode::One { RepeatMode::All } else { repeat };
        self.next_index(r)
    }

    pub fn prev_index(&self, repeat: RepeatMode) -> Option<usize> {
        let cur = self.index?;
        if cur > 0 {
            Some(cur - 1)
        } else if repeat == RepeatMode::All && !self.items.is_empty() {
            Some(self.items.len() - 1)
        } else {
            None
        }
    }

    /// Tracks coming up after the current one (for prefetching).
    pub fn upcoming(&self, n: usize) -> impl Iterator<Item = &Arc<Track>> {
        let start = self.index.map_or(0, |i| i + 1);
        self.items.iter().skip(start).take(n)
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on {
            if self.original.is_none() {
                self.original = Some(self.items.clone());
            }
            // Keep the current track first; shuffle the rest after it.
            let cur = self.index.map(|i| self.items.remove(i));
            let mut rest = std::mem::take(&mut self.items);
            for i in (1..rest.len()).rev() {
                let j = (self.next_rand() % (i as u64 + 1)) as usize;
                rest.swap(i, j);
            }
            if let Some(c) = cur {
                self.items.push(c);
                self.index = Some(0);
            }
            self.items.extend(rest);
        } else if let Some(orig) = self.original.take() {
            let cur = self.current().cloned();
            self.items = orig;
            self.index = cur.and_then(|c| self.items.iter().position(|t| Arc::ptr_eq(t, &c))).or(self.index);
        }
    }

    /// Replace a track (e.g. its like status changed) everywhere it appears, by id.
    pub fn update_track(&mut self, id: &str, f: impl Fn(&mut Track)) -> Option<Arc<Track>> {
        let mut out = None;
        let mut patch = |list: &mut Vec<Arc<Track>>| {
            for t in list.iter_mut() {
                if &*t.id == id {
                    let mut nt = (**t).clone();
                    f(&mut nt);
                    *t = Arc::new(nt);
                    out = Some(t.clone());
                }
            }
        };
        patch(&mut self.items);
        if let Some(o) = &mut self.original {
            patch(o);
        }
        out
    }

    fn next_rand(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng.max(1);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

fn seed() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0x9E37_79B9, |d| d.as_nanos() as u64) | 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(n: usize) -> Vec<Arc<Track>> {
        (0..n).map(|i| Arc::new(Track::new(format!("id{i}"), format!("t{i}")))).collect()
    }

    fn ids(q: &Queue) -> Vec<String> {
        q.items().iter().map(|t| t.id.to_string()).collect()
    }

    #[test]
    fn next_and_repeat() {
        let mut q = Queue::new();
        q.set(tracks(3), 2);
        assert_eq!(q.next_index(RepeatMode::None), None);
        assert_eq!(q.next_index(RepeatMode::All), Some(0));
        assert_eq!(q.next_index(RepeatMode::One), Some(2));
        assert_eq!(q.skip_index(RepeatMode::One), Some(0));
        q.jump(0);
        assert_eq!(q.prev_index(RepeatMode::None), None);
        assert_eq!(q.prev_index(RepeatMode::All), Some(2));
    }

    #[test]
    fn shuffle_keeps_current_first_and_restores_order() {
        let mut q = Queue::new();
        q.set(tracks(20), 5);
        q.set_shuffle(true);
        assert_eq!(q.index(), Some(0));
        assert_eq!(&*q.current().unwrap().id, "id5");
        let mut sorted = ids(&q);
        sorted.sort();
        let mut all: Vec<String> = (0..20).map(|i| format!("id{i}")).collect();
        all.sort();
        assert_eq!(sorted, all);
        q.jump(3);
        let cur = q.current().unwrap().id.clone();
        q.set_shuffle(false);
        assert_eq!(ids(&q), (0..20).map(|i| format!("id{i}")).collect::<Vec<_>>());
        assert_eq!(q.current().unwrap().id, cur);
    }

    #[test]
    fn remove_and_move_track_current() {
        let mut q = Queue::new();
        q.set(tracks(5), 2);
        q.remove(0);
        assert_eq!(&*q.current().unwrap().id, "id2");
        q.move_item(1, 3);
        assert_eq!(&*q.current().unwrap().id, "id2");
        assert_eq!(q.index(), Some(3));
        q.insert_next(tracks(1));
        assert_eq!(&*q.items()[4].id, "id0");
    }
}
