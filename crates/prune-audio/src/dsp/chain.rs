//! The plugin-facing processor chain. [`ProcessorChain`] is a handle usable from any thread; the
//! audio thread owns the processors in a [`ChainRt`] and takes edits from a lock-free queue, so
//! the render callback never blocks. Adds, removes, replacements and bypass toggles fade over
//! 20 ms (wet/dry), so nothing clicks. Dropped processors go back through a second queue and are
//! freed off the audio thread.

use super::AudioProcessor;
use crossbeam_queue::ArrayQueue;
use parking_lot::Mutex;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_PROCESSORS: usize = 32;
const RT_CAPACITY: usize = 64;
const FADE_SECS: f32 = 0.02;

enum Op {
    /// Insert after the slot with this key (`None`: at the front).
    Insert {
        after: Option<u64>,
        key: u64,
        proc: Box<dyn AudioProcessor>,
    },
    /// Fade out, then drop.
    Remove {
        key: u64,
    },
    Bypass {
        key: u64,
        bypassed: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChainError {
    #[error("a processor with id {0:?} is already in the chain")]
    DuplicateId(String),
    #[error("no processor with id {0:?}")]
    NotFound(String),
    #[error("the chain is full ({MAX_PROCESSORS} processors)")]
    Full,
    #[error("the audio thread isn't taking edits")]
    Busy,
}

struct Entry {
    key: u64,
    id: String,
    bypassed: bool,
}

struct HandleState {
    entries: Vec<Entry>,
    next_key: u64,
}

struct Inner {
    state: Mutex<HandleState>,
    ops: ArrayQueue<Op>,
    garbage: Arc<ArrayQueue<Box<dyn AudioProcessor>>>,
    sample_rate: u32,
    channels: u16,
}

/// Handle to the engine's DSP chain (cheap to clone, usable from any thread).
#[derive(Clone)]
pub struct ProcessorChain {
    inner: Arc<Inner>,
}

impl ProcessorChain {
    pub(crate) fn new(sample_rate: u32, channels: u16) -> (ProcessorChain, ChainRt) {
        let garbage = Arc::new(ArrayQueue::new(RT_CAPACITY * 2));
        let chain = ProcessorChain {
            inner: Arc::new(Inner {
                state: Mutex::new(HandleState {
                    entries: Vec::new(),
                    next_key: 1,
                }),
                ops: ArrayQueue::new(256),
                garbage: garbage.clone(),
                sample_rate,
                channels,
            }),
        };
        let fade = FADE_SECS * sample_rate as f32;
        let rt = ChainRt {
            chain: chain.clone(),
            slots: Vec::with_capacity(RT_CAPACITY),
            garbage,
            dry: vec![0.0; 4096 * usize::from(channels)],
            step: 1.0 / fade.max(1.0),
            channels: usize::from(channels),
        };
        (chain, rt)
    }

    fn send(&self, mut op: Op) -> Result<(), ChainError> {
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match self.inner.ops.push(op) {
                Ok(()) => return Ok(()),
                Err(back) if Instant::now() < deadline => {
                    op = back;
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => return Err(ChainError::Busy),
            }
        }
    }

    /// Frees processors the audio thread has finished with.
    pub fn collect_garbage(&self) {
        while self.inner.garbage.pop().is_some() {}
    }

    fn prepared(&self, mut proc: Box<dyn AudioProcessor>) -> Box<dyn AudioProcessor> {
        proc.prepare(self.inner.sample_rate, self.inner.channels);
        proc
    }

    /// Appends `proc` to the end of the chain (before the engine's built-in safety limiter).
    pub fn add(&self, proc: Box<dyn AudioProcessor>) -> Result<(), ChainError> {
        let len = self.inner.state.lock().entries.len();
        self.insert(len, proc)
    }

    /// Inserts `proc` at `index` (clamped to the chain length).
    pub fn insert(&self, index: usize, proc: Box<dyn AudioProcessor>) -> Result<(), ChainError> {
        self.collect_garbage();
        let proc = self.prepared(proc);
        let mut st = self.inner.state.lock();
        let id = proc.id().to_owned();
        if st.entries.iter().any(|e| e.id == id) {
            return Err(ChainError::DuplicateId(id));
        }
        if st.entries.len() >= MAX_PROCESSORS {
            return Err(ChainError::Full);
        }
        let index = index.min(st.entries.len());
        let after = index.checked_sub(1).map(|i| st.entries[i].key);
        let key = st.next_key;
        st.next_key += 1;
        self.send(Op::Insert { after, key, proc })?;
        st.entries.insert(
            index,
            Entry {
                key,
                id,
                bypassed: false,
            },
        );
        Ok(())
    }

    /// Removes the processor with `id`. Returns whether there was one.
    pub fn remove(&self, id: &str) -> bool {
        self.collect_garbage();
        let mut st = self.inner.state.lock();
        let Some(i) = st.entries.iter().position(|e| e.id == id) else {
            return false;
        };
        if self
            .send(Op::Remove {
                key: st.entries[i].key,
            })
            .is_err()
        {
            return false;
        }
        st.entries.remove(i);
        true
    }

    /// Swaps the processor with `id` for `proc` in the same place, crossfading between them.
    /// `proc` may have a different id.
    pub fn replace(&self, id: &str, proc: Box<dyn AudioProcessor>) -> Result<(), ChainError> {
        self.collect_garbage();
        let proc = self.prepared(proc);
        let mut st = self.inner.state.lock();
        let i = st
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| ChainError::NotFound(id.into()))?;
        let new_id = proc.id().to_owned();
        if new_id != id && st.entries.iter().any(|e| e.id == new_id) {
            return Err(ChainError::DuplicateId(new_id));
        }
        let old = st.entries[i].key;
        let key = st.next_key;
        st.next_key += 1;
        self.send(Op::Insert {
            after: Some(old),
            key,
            proc,
        })?;
        self.send(Op::Remove { key: old })?;
        st.entries[i] = Entry {
            key,
            id: new_id,
            bypassed: false,
        };
        Ok(())
    }

    /// Bypasses (or re-enables) the processor with `id`. Returns whether there was one.
    pub fn set_bypassed(&self, id: &str, bypassed: bool) -> bool {
        let mut st = self.inner.state.lock();
        let Some(e) = st.entries.iter_mut().find(|e| e.id == id) else {
            return false;
        };
        if e.bypassed != bypassed
            && self
                .send(Op::Bypass {
                    key: e.key,
                    bypassed,
                })
                .is_ok()
        {
            e.bypassed = bypassed;
        }
        true
    }

    pub fn is_bypassed(&self, id: &str) -> Option<bool> {
        self.inner
            .state
            .lock()
            .entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.bypassed)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.inner.state.lock().entries.iter().any(|e| e.id == id)
    }

    /// Processor ids in processing order.
    pub fn ids(&self) -> Vec<String> {
        self.inner
            .state
            .lock()
            .entries
            .iter()
            .map(|e| e.id.clone())
            .collect()
    }

    pub fn clear(&self) {
        for id in self.ids() {
            self.remove(&id);
        }
    }
}

struct Slot {
    key: u64,
    proc: Box<dyn AudioProcessor>,
    /// Wet amount, ramping toward `target`.
    mix: f32,
    target: f32,
    removing: bool,
}

/// The audio thread's side of the chain.
pub(crate) struct ChainRt {
    chain: ProcessorChain,
    slots: Vec<Slot>,
    garbage: Arc<ArrayQueue<Box<dyn AudioProcessor>>>,
    dry: Vec<f32>,
    step: f32,
    channels: usize,
}

impl ChainRt {
    fn discard(&self, proc: Box<dyn AudioProcessor>) {
        // If the queue is full the box is freed here; rare, and better than leaking.
        let _ = self.garbage.push(proc);
    }

    fn apply_ops(&mut self) {
        for _ in 0..32 {
            let Some(op) = self.chain.inner.ops.pop() else {
                break;
            };
            match op {
                Op::Insert { after, key, proc } => {
                    let at = match after {
                        None => 0,
                        Some(k) => self
                            .slots
                            .iter()
                            .position(|s| s.key == k)
                            .map_or(self.slots.len(), |i| i + 1),
                    };
                    let slot = Slot {
                        key,
                        proc,
                        mix: 0.0,
                        target: 1.0,
                        removing: false,
                    };
                    if self.slots.len() < self.slots.capacity() {
                        self.slots.insert(at, slot);
                    } else {
                        self.discard(slot.proc);
                    }
                }
                Op::Remove { key } => {
                    if let Some(s) = self.slots.iter_mut().find(|s| s.key == key) {
                        s.removing = true;
                        s.target = 0.0;
                    }
                }
                Op::Bypass { key, bypassed } => {
                    if let Some(s) = self.slots.iter_mut().find(|s| s.key == key) {
                        if !bypassed && s.mix == 0.0 {
                            s.proc.reset();
                        }
                        s.target = if bypassed { 0.0 } else { 1.0 };
                    }
                }
            }
        }
    }

    /// Runs the chain over `buf` (interleaved, at most 4096 frames).
    pub(crate) fn process(&mut self, buf: &mut [f32]) {
        self.apply_ops();
        let ch = self.channels;
        let n = buf.len().min(self.dry.len());
        let buf = &mut buf[..n];
        let mut i = 0;
        while i < self.slots.len() {
            let slot = &mut self.slots[i];
            if slot.mix == 0.0 && slot.target == 0.0 {
                if slot.removing {
                    let s = self.slots.remove(i);
                    self.discard(s.proc);
                    continue;
                }
                i += 1;
                continue;
            }
            let ramping = slot.mix != slot.target;
            if ramping {
                self.dry[..n].copy_from_slice(buf);
            }
            let ok = catch_unwind(AssertUnwindSafe(|| slot.proc.process(buf))).is_ok();
            if !ok {
                // A panicking plugin: restore the dry signal and drop the processor.
                if ramping {
                    buf.copy_from_slice(&self.dry[..n]);
                }
                slot.mix = 0.0;
                slot.target = 0.0;
                slot.removing = true;
                i += 1;
                continue;
            }
            if ramping {
                let step = self.step;
                for (f, frame) in buf.chunks_exact_mut(ch).enumerate() {
                    let d = slot.target - slot.mix;
                    slot.mix = if d.abs() <= step {
                        slot.target
                    } else {
                        slot.mix + step * d.signum()
                    };
                    let m = slot.mix;
                    for (c, s) in frame.iter_mut().enumerate() {
                        *s = self.dry[f * ch + c] * (1.0 - m) + *s * m;
                    }
                }
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Gain(&'static str, f32);
    impl AudioProcessor for Gain {
        fn id(&self) -> &str {
            self.0
        }
        fn prepare(&mut self, _: u32, _: u16) {}
        fn process(&mut self, b: &mut [f32]) {
            b.iter_mut().for_each(|s| *s *= self.1);
        }
    }

    struct Boom;
    impl AudioProcessor for Boom {
        fn id(&self) -> &str {
            "boom"
        }
        fn prepare(&mut self, _: u32, _: u16) {}
        fn process(&mut self, _: &mut [f32]) {
            panic!("plugin bug");
        }
    }

    fn run(rt: &mut ChainRt, frames: usize) -> f32 {
        let mut last = 0.0;
        for _ in 0..frames / 256 {
            let mut buf = vec![1.0f32; 512];
            rt.process(&mut buf);
            last = buf[510];
        }
        last
    }

    #[test]
    fn add_bypass_replace_remove() {
        let (chain, mut rt) = ProcessorChain::new(48_000, 2);
        chain.add(Box::new(Gain("half", 0.5))).unwrap();
        assert_eq!(
            chain.add(Box::new(Gain("half", 0.5))),
            Err(ChainError::DuplicateId("half".into()))
        );
        // Fades in over 20 ms, then fully wet.
        let mut buf = vec![1.0f32; 512];
        rt.process(&mut buf);
        assert!(buf[0] > 0.99 && buf[510] < 0.99, "should ramp in");
        assert!((run(&mut rt, 4800) - 0.5).abs() < 1e-6);

        chain.insert(0, Box::new(Gain("quarter", 0.25))).unwrap();
        assert_eq!(chain.ids(), vec!["quarter", "half"]);
        assert!((run(&mut rt, 4800) - 0.125).abs() < 1e-6);

        assert!(chain.set_bypassed("quarter", true));
        assert!((run(&mut rt, 4800) - 0.5).abs() < 1e-6);
        chain.set_bypassed("quarter", false);

        chain
            .replace("half", Box::new(Gain("double", 2.0)))
            .unwrap();
        assert_eq!(chain.ids(), vec!["quarter", "double"]);
        assert!((run(&mut rt, 4800) - 0.5).abs() < 1e-6);

        assert!(chain.remove("quarter"));
        assert!(!chain.remove("quarter"));
        assert!((run(&mut rt, 4800) - 2.0).abs() < 1e-6);
        assert_eq!(rt.slots.len(), 1);
        chain.collect_garbage();
    }

    #[test]
    fn panicking_processor_is_dropped() {
        let (chain, mut rt) = ProcessorChain::new(48_000, 2);
        chain.add(Box::new(Boom)).unwrap();
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let out = run(&mut rt, 4800);
        std::panic::set_hook(prev);
        assert_eq!(out, 1.0);
        assert!(rt.slots.is_empty());
    }
}
