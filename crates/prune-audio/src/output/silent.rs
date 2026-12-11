//! A clock-paced [`OutputSink`] that makes no sound, for [`OutputMode::Silent`](crate::OutputMode)
//! when Rune (whose silent output is used otherwise) isn't built in. A thread renders `LEAD`
//! ahead of a wall-clock heard frame.

use super::{OutputEvent, OutputSink, RenderInfo, Renderer};
use crate::EngineError;
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const LEAD: Duration = Duration::from_millis(20);
const PERIOD: Duration = Duration::from_millis(5);

struct Shared {
    rate: u32,
    /// Heard frame at the last play/pause, and when playing started.
    clock: Mutex<(u64, Option<Instant>)>,
    rendered: AtomicU64,
    stop: AtomicBool,
}

impl Shared {
    fn heard(&self) -> u64 {
        let (base, since) = *self.clock.lock();
        let ran = since.map_or(0, |t| (t.elapsed().as_secs_f64() * f64::from(self.rate)) as u64);
        (base + ran).min(self.rendered.load(Ordering::Acquire))
    }
}

pub(crate) struct SilentSink {
    shared: Arc<Shared>,
}

impl SilentSink {
    pub(crate) fn open(rate: u32, render: Renderer) -> Result<Self, EngineError> {
        let shared = Arc::new(Shared {
            rate,
            clock: Mutex::new((0, None)),
            rendered: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let s = shared.clone();
        std::thread::Builder::new()
            .name("prune-audio-silent".into())
            .spawn(move || run(&s, &render))
            .map_err(|e| EngineError::Output(e.to_string()))?;
        Ok(Self { shared })
    }
}

fn run(s: &Shared, render: &Renderer) {
    let lead = (LEAD.as_secs_f64() * f64::from(s.rate)) as u64;
    let mut buf = vec![0.0f32; 1024 * 2];
    while !s.stop.load(Ordering::Relaxed) {
        std::thread::sleep(PERIOD);
        if s.clock.lock().1.is_none() {
            continue;
        }
        let target = s.heard() + lead;
        let mut at = s.rendered.load(Ordering::Relaxed);
        while at < target {
            let n = ((target - at) as usize).min(buf.len() / 2);
            render(&mut buf[..n * 2], RenderInfo { frame_index: at, channels: 2 });
            at += n as u64;
            s.rendered.store(at, Ordering::Release);
        }
    }
}

impl Drop for SilentSink {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

impl OutputSink for SilentSink {
    fn play(&self) {
        let mut c = self.shared.clock.lock();
        if c.1.is_none() {
            // Whatever was rendered ahead while paused plays first.
            c.1 = Some(Instant::now());
        }
    }

    fn pause(&self) {
        let heard = self.shared.heard();
        *self.shared.clock.lock() = (heard, None);
    }

    fn heard_frames(&self) -> u64 {
        self.shared.heard()
    }

    fn latency(&self) -> Duration {
        let ahead = self.shared.rendered.load(Ordering::Acquire).saturating_sub(self.shared.heard());
        Duration::from_secs_f64(ahead as f64 / f64::from(self.shared.rate))
    }

    fn sample_rate(&self) -> u32 {
        self.shared.rate
    }

    fn poll(&self) -> Vec<OutputEvent> {
        Vec::new()
    }
}
