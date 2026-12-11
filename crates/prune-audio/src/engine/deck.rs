//! A deck is one loaded track: a [`Source`], a decode thread, and a lock-free ring of decoded
//! blocks that the audio thread reads through a [`DeckReader`].
//!
//! Seeks bump the deck's generation. The decode thread tags every block with its generation;
//! the reader fades out briefly, drops blocks of older generations and fades in on the new one.

use super::control::Ctl;
use super::tag;
use crate::decode::{DecodeError, TrackDecoder};
use crate::dsp::stretch::FrameMeta;
use crate::dsp::{AtomicF32, Ramp};
use crate::source::{Source, SourceError, SourceOptions, SourceStatus};
use crate::{ErrorKind, LoadId, StreamSource};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

pub(crate) const BLOCK: usize = 1024;
/// Frames of fade at seeks and cuts (5 ms).
const DECLICK: usize = 240;
/// After running dry, wait for this many blocks (~0.2 s) before playing on.
const REBUFFER_BLOCKS: usize = 10;

pub(crate) struct Block {
    epoch: u32,
    eos: bool,
    frames: u32,
    pos: f64,
    data: [f32; BLOCK * 2],
}

pub(crate) struct DeckShared {
    pub(crate) id: LoadId,
    seek_epoch: AtomicU32,
    seek_pos: AtomicU64,
    /// Generation whose last block is in the ring (`u32::MAX`: none).
    eos_epoch: AtomicU32,
    duration: AtomicU64,
    pub(crate) ready: AtomicBool,
    closed: AtomicBool,
    /// Loudness-normalization gain (linear).
    pub(crate) gain: AtomicF32,
}

impl DeckShared {
    pub(crate) fn duration(&self) -> Option<f64> {
        let d = f64::from_bits(self.duration.load(Ordering::Relaxed));
        d.is_finite().then_some(d)
    }

    pub(crate) fn epoch(&self) -> u32 {
        self.seek_epoch.load(Ordering::Acquire)
    }
}

enum Cmd {
    Seek { pos: f64, epoch: u32 },
}

/// The control thread's side of a deck. Dropping it stops the decode thread and the download.
pub(crate) struct Deck {
    pub(crate) shared: Arc<DeckShared>,
    pub(crate) src: StreamSource,
    source: Arc<Source>,
    cmd: Sender<Cmd>,
}

impl Deck {
    pub(crate) fn id(&self) -> LoadId {
        self.shared.id
    }

    /// Seeks to `pos`; returns the new generation.
    pub(crate) fn seek(&self, pos: f64) -> u32 {
        let epoch = self
            .shared
            .seek_epoch
            .load(Ordering::Relaxed)
            .wrapping_add(1)
            & 0xFF_FFFF;
        self.shared.seek_pos.store(pos.to_bits(), Ordering::Relaxed);
        self.shared.seek_epoch.store(epoch, Ordering::Release);
        let _ = self.cmd.send(Cmd::Seek { pos, epoch });
        self.source.interrupt();
        epoch
    }

    pub(crate) fn set_url(&self, url: String, headers: Vec<(String, String)>) {
        self.source.set_url(url, headers);
    }

    pub(crate) fn source(&self) -> Arc<Source> {
        self.source.clone()
    }
}

impl Drop for Deck {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        self.source.close();
    }
}

pub(crate) struct DeckConfig {
    pub(crate) out_rate: u32,
    pub(crate) ahead_blocks: usize,
    pub(crate) source: SourceOptions,
}

pub(crate) fn spawn(
    id: LoadId,
    src: StreamSource,
    start_at: f64,
    gain: f32,
    cfg: &DeckConfig,
    ctl: Sender<Ctl>,
) -> (Deck, DeckReader) {
    let start_at = start_at.max(0.0);
    let shared = Arc::new(DeckShared {
        id,
        seek_epoch: AtomicU32::new(0),
        seek_pos: AtomicU64::new(start_at.to_bits()),
        eos_epoch: AtomicU32::new(u32::MAX),
        duration: AtomicU64::new(f64::NAN.to_bits()),
        ready: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        gain: AtomicF32::new(gain),
    });
    let mut opts = cfg.source.clone();
    let status_ctl = ctl.clone();
    let status_shared = shared.clone();
    opts.on_status = Some(Arc::new(move |s: SourceStatus| {
        if let SourceStatus::Failed(err) = s
            && !status_shared.closed.load(Ordering::Relaxed)
        {
            let kind = source_kind(&err);
            let _ = status_ctl.send(Ctl::DeckFailed {
                id,
                kind,
                message: err.to_string(),
                fatal: false,
            });
        }
    }));
    let source = Arc::new(Source::open(&src, opts));
    let (tx, rx) = crossbeam_channel::unbounded();
    let (producer, consumer) = rtrb::RingBuffer::new(cfg.ahead_blocks.max(REBUFFER_BLOCKS * 2));
    let worker = Worker {
        shared: shared.clone(),
        source: source.clone(),
        hint: src.codec,
        out_rate: cfg.out_rate,
        producer,
        cmd: rx,
        ctl,
    };
    let spawned = std::thread::Builder::new()
        .name("prune-audio-decode".into())
        .spawn(move || worker.run(start_at));
    if let Err(e) = spawned {
        tracing::error!("couldn't spawn a decode thread: {e}");
    }
    let reader = DeckReader {
        shared: shared.clone(),
        consumer,
        offset: 0,
        epoch: 0,
        pos: start_at,
        out_rate: f64::from(cfg.out_rate),
        ended: false,
        switching: false,
        fade_out: 0,
        fade_in: DECLICK,
        rebuffering: true,
        gain: Ramp::new(gain, 0.05 * cfg.out_rate as f32),
    };
    (
        Deck {
            shared,
            src,
            source,
            cmd: tx,
        },
        reader,
    )
}

fn source_kind(err: &SourceError) -> ErrorKind {
    match err {
        SourceError::Expired(_) => ErrorKind::Expired,
        SourceError::File(_) => ErrorKind::Decode,
        _ => ErrorKind::Network,
    }
}

struct Worker {
    shared: Arc<DeckShared>,
    source: Arc<Source>,
    hint: crate::CodecHint,
    out_rate: u32,
    producer: rtrb::Producer<Block>,
    cmd: Receiver<Cmd>,
    ctl: Sender<Ctl>,
}

enum Flow {
    Go,
    Stop,
}

impl Worker {
    fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::Relaxed)
    }

    fn fail(&self, err: &DecodeError) {
        if self.closed() || matches!(err, DecodeError::Interrupted) {
            return;
        }
        let kind = match err {
            DecodeError::Source(e) => source_kind(e),
            DecodeError::Io(_) => ErrorKind::Network,
            _ => ErrorKind::Decode,
        };
        let id = self.shared.id;
        let _ = self.ctl.send(Ctl::DeckFailed {
            id,
            kind,
            message: err.to_string(),
            fatal: true,
        });
    }

    fn run(mut self, start_at: f64) {
        let mut dec = loop {
            match TrackDecoder::open(self.source.reader(), self.hint, self.out_rate) {
                Ok(d) => break d,
                // A seek before the header arrived: just open again.
                Err(DecodeError::Interrupted) if !self.closed() => continue,
                Err(e) => {
                    self.fail(&e);
                    self.push_eos(0, start_at);
                    return;
                }
            }
        };
        let duration = dec.duration();
        self.shared
            .duration
            .store(duration.unwrap_or(f64::NAN).to_bits(), Ordering::Relaxed);
        let _ = self.ctl.send(Ctl::DeckReady {
            id: self.shared.id,
            duration,
        });

        let mut epoch = 0u32;
        let mut pending: Vec<f32> = Vec::with_capacity(BLOCK * 16);
        let mut pending_pos = start_at;
        let mut flush_eos = false;
        let mut eos_sent = false;
        // The latest seek wins (one may have come in while opening).
        let (mut target, mut seek_needed) = (start_at, start_at > 0.0);
        if self.shared.epoch() != 0 {
            epoch = self.shared.epoch();
            target = f64::from_bits(self.shared.seek_pos.load(Ordering::Relaxed));
            seek_needed = true;
        }

        loop {
            if self.closed() {
                return;
            }
            // Commands: only the newest seek matters.
            let mut flow = Flow::Go;
            loop {
                match self.cmd.try_recv() {
                    Ok(Cmd::Seek { pos, epoch: g }) => {
                        epoch = g;
                        target = pos;
                        seek_needed = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        flow = Flow::Stop;
                        break;
                    }
                }
            }
            if let Flow::Stop = flow {
                return;
            }
            if seek_needed {
                seek_needed = false;
                pending.clear();
                flush_eos = false;
                eos_sent = false;
                pending_pos = target;
                if let Err(e) = dec.seek(target) {
                    if matches!(e, DecodeError::Interrupted) {
                        seek_needed = true;
                        continue;
                    }
                    self.fail(&e);
                    flush_eos = true;
                }
            }

            let frames = pending.len() / 2;
            if frames >= BLOCK || (flush_eos && !eos_sent) {
                if self.producer.is_full() {
                    self.wait(
                        Duration::from_millis(10),
                        &mut epoch,
                        &mut target,
                        &mut seek_needed,
                    );
                    continue;
                }
                let n = frames.min(BLOCK);
                let eos = flush_eos && frames <= BLOCK;
                let mut block = Block {
                    epoch,
                    eos,
                    frames: n as u32,
                    pos: pending_pos,
                    data: [0.0; BLOCK * 2],
                };
                block.data[..n * 2].copy_from_slice(&pending[..n * 2]);
                let _ = self.producer.push(block);
                pending.drain(..n * 2);
                pending_pos += n as f64 / f64::from(self.out_rate);
                if eos {
                    eos_sent = true;
                    self.shared.eos_epoch.store(epoch, Ordering::Release);
                }
                continue;
            }
            if eos_sent || flush_eos {
                self.wait(
                    Duration::from_millis(100),
                    &mut epoch,
                    &mut target,
                    &mut seek_needed,
                );
                continue;
            }
            let was_empty = pending.is_empty();
            match dec.next_chunk(&mut pending) {
                Ok(Some(p)) => {
                    if was_empty {
                        pending_pos = p;
                    }
                    if !self.shared.ready.swap(true, Ordering::Relaxed) {
                        tracing::trace!("deck {:?} has audio", self.shared.id);
                    }
                }
                Ok(None) => flush_eos = true,
                Err(DecodeError::Interrupted) => {}
                Err(e) => {
                    self.fail(&e);
                    flush_eos = true;
                }
            }
        }
    }

    fn wait(&mut self, t: Duration, epoch: &mut u32, target: &mut f64, seek_needed: &mut bool) {
        match self.cmd.recv_timeout(t) {
            Ok(Cmd::Seek { pos, epoch: g }) => {
                *epoch = g;
                *target = pos;
                *seek_needed = true;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                self.shared.closed.store(true, Ordering::Relaxed)
            }
        }
    }

    fn push_eos(&mut self, epoch: u32, pos: f64) {
        let _ = self.producer.push(Block {
            epoch,
            eos: true,
            frames: 0,
            pos,
            data: [0.0; BLOCK * 2],
        });
        self.shared.eos_epoch.store(epoch, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReadState {
    pub(crate) ended: bool,
    pub(crate) starved: bool,
}

/// The audio thread's side of a deck.
pub(crate) struct DeckReader {
    pub(crate) shared: Arc<DeckShared>,
    consumer: rtrb::Consumer<Block>,
    offset: usize,
    epoch: u32,
    /// Track time of the next frame.
    pub(crate) pos: f64,
    out_rate: f64,
    pub(crate) ended: bool,
    switching: bool,
    fade_out: usize,
    fade_in: usize,
    rebuffering: bool,
    gain: Ramp,
}

impl DeckReader {
    pub(crate) fn tag(&self) -> u64 {
        tag(self.shared.id, self.epoch)
    }

    pub(crate) fn duration(&self) -> Option<f64> {
        self.shared.duration()
    }

    /// Enough audio buffered to start (or the whole rest of the track is in).
    pub(crate) fn has_data(&self) -> bool {
        let g = self.shared.epoch();
        self.consumer.slots() >= REBUFFER_BLOCKS
            || self.shared.eos_epoch.load(Ordering::Acquire) == g
    }

    /// Meta for silence at the current position.
    pub(crate) fn idle_meta(&self) -> FrameMeta {
        FrameMeta {
            pos: self.pos,
            tag: self.tag(),
            live: false,
        }
    }

    /// Reads up to `out.len() / 2` frames. Stops early at the end of the track or when the ring
    /// runs dry.
    pub(crate) fn read(&mut self, out: &mut [f32], meta: &mut [FrameMeta]) -> (usize, ReadState) {
        let n = out.len() / 2;
        let target = self.shared.epoch();
        if target != self.epoch && !self.switching {
            self.switching = true;
            // Fade the old audio out if we were playing it.
            self.fade_out = if self.ended || self.rebuffering {
                0
            } else {
                DECLICK
            };
        }
        let mut st = ReadState::default();
        let mut i = 0;
        self.gain.set(self.shared.gain.load());
        while i < n {
            if self.switching && self.fade_out == 0 {
                // Drop everything from older generations.
                loop {
                    match self.consumer.peek() {
                        Ok(b) if b.epoch != target => {
                            if let Ok(c) = self.consumer.read_chunk(1) {
                                c.commit_all();
                            }
                        }
                        _ => break,
                    }
                }
                self.epoch = target;
                self.pos = f64::from_bits(self.shared.seek_pos.load(Ordering::Relaxed));
                self.offset = 0;
                self.ended = false;
                self.switching = false;
                self.rebuffering = true;
                self.fade_in = DECLICK;
            }
            if self.ended {
                st.ended = true;
                break;
            }
            if self.rebuffering && !self.switching {
                if !self.has_data() {
                    st.starved = true;
                    break;
                }
                self.rebuffering = false;
            }
            let Ok(block) = self.consumer.peek() else {
                if self.switching {
                    self.fade_out = 0;
                    continue;
                }
                self.rebuffering = true;
                st.starved = true;
                break;
            };
            if block.epoch != self.epoch {
                if self.switching {
                    // Nothing left of the old audio to fade; switch now.
                    self.fade_out = 0;
                    continue;
                }
                if let Ok(c) = self.consumer.read_chunk(1) {
                    c.commit_all();
                }
                continue;
            }
            let avail = block.frames as usize - self.offset;
            let mut k = avail.min(n - i);
            if self.switching {
                k = k.min(self.fade_out);
            }
            let tag = tag(self.shared.id, self.epoch);
            let base = block.pos + self.offset as f64 / self.out_rate;
            for j in 0..k {
                let mut g = self.gain.next(1.0);
                if self.switching {
                    g *= (self.fade_out - j) as f32 / DECLICK as f32;
                } else if self.fade_in > 0 {
                    g *= 1.0 - self.fade_in as f32 / DECLICK as f32;
                    self.fade_in -= 1;
                }
                let s = (self.offset + j) * 2;
                out[(i + j) * 2] = block.data[s] * g;
                out[(i + j) * 2 + 1] = block.data[s + 1] * g;
                meta[i + j] = FrameMeta {
                    pos: base + j as f64 / self.out_rate,
                    tag,
                    live: true,
                };
            }
            let block_eos = block.eos;
            let block_frames = block.frames as usize;
            if self.switching {
                self.fade_out -= k;
            }
            self.offset += k;
            i += k;
            self.pos = base + k as f64 / self.out_rate;
            if self.offset >= block_frames {
                if let Ok(c) = self.consumer.read_chunk(1) {
                    c.commit_all();
                }
                self.offset = 0;
                if block_eos && !self.switching {
                    self.ended = true;
                }
            }
        }
        (i, st)
    }
}

/// A deck fed by hand, for mixer tests: `frames` frames of `sample(frame_index)` then the end.
#[cfg(test)]
pub(crate) fn test_deck(id: u64, frames: usize, sample: impl Fn(usize) -> f32) -> DeckReader {
    let shared = Arc::new(DeckShared {
        id: LoadId(id),
        seek_epoch: AtomicU32::new(0),
        seek_pos: AtomicU64::new(0f64.to_bits()),
        eos_epoch: AtomicU32::new(0),
        duration: AtomicU64::new((frames as f64 / 48_000.0).to_bits()),
        ready: AtomicBool::new(true),
        closed: AtomicBool::new(false),
        gain: AtomicF32::new(1.0),
    });
    let (mut producer, consumer) = rtrb::RingBuffer::new(frames / BLOCK + 2);
    let mut f = 0;
    while f < frames {
        let n = (frames - f).min(BLOCK);
        let mut block = Block {
            epoch: 0,
            eos: f + n == frames,
            frames: n as u32,
            pos: f as f64 / 48_000.0,
            data: [0.0; BLOCK * 2],
        };
        for i in 0..n {
            let s = sample(f + i);
            block.data[i * 2] = s;
            block.data[i * 2 + 1] = s;
        }
        assert!(producer.push(block).is_ok(), "ring sized to fit");
        f += n;
    }
    DeckReader {
        shared,
        consumer,
        offset: 0,
        epoch: 0,
        pos: 0.0,
        out_rate: 48_000.0,
        ended: false,
        switching: false,
        fade_out: 0,
        fade_in: 0,
        rebuffering: false,
        gain: Ramp::new(1.0, 2_400.0),
    }
}
