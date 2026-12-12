//! The control thread: owns the decks and the output's transport, turns API calls into render
//! commands, and every 10 ms reads the heard frame to emit events (track switches, buffering,
//! near-end, end) and to pause the device once a pause fade has been heard.

use super::deck::{self, Deck, DeckConfig, DeckReader};
use super::mixer::Switch;
use super::render::{NONE, RenderCmd, RenderCtrl, RenderStatus};
use super::{Current, EngineShared, clock_at, tag, tag_id};
use crate::dsp::{ProcessorChain, db_to_gain};
use crate::output::analyser::Tap;
use crate::output::{OutputEvent, OutputSink, Timeline};
use crate::{CrossfadeConfig, EngineConfig, EngineEvent, ErrorKind, LoadId, SkipSilenceConfig, StreamSource};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use crossbeam_queue::ArrayQueue;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(10);

pub(crate) enum Ctl {
    Load { id: LoadId, src: StreamSource, start_at: f64, autoplay: bool },
    Preload { id: LoadId, src: StreamSource },
    PlayPreloaded,
    CancelPreload,
    Play,
    Pause,
    Stop,
    Seek(f64),
    Crossfade(Option<CrossfadeConfig>),
    SkipSilence(Option<SkipSilenceConfig>),
    Loudness(Option<f32>),
    UpdateUrl { id: LoadId, url: String, headers: Vec<(String, String)> },
    DeckReady { id: LoadId, duration: Option<f64> },
    DeckFailed { id: LoadId, kind: ErrorKind, message: String, fatal: bool },
    Shutdown,
}

pub(crate) struct Control {
    pub(crate) rx: Receiver<Ctl>,
    pub(crate) tx: Sender<Ctl>,
    pub(crate) shared: Arc<EngineShared>,
    pub(crate) ctrl: Arc<RenderCtrl>,
    pub(crate) status: Arc<RenderStatus>,
    pub(crate) cmds: Arc<ArrayQueue<RenderCmd>>,
    pub(crate) deck_garbage: Arc<ArrayQueue<DeckReader>>,
    pub(crate) output: Arc<dyn OutputSink>,
    pub(crate) timeline: Arc<Timeline>,
    pub(crate) tap: Arc<Tap>,
    pub(crate) chain: ProcessorChain,
    pub(crate) deck_cfg: DeckConfig,
    pub(crate) cfg: EngineConfig,
    pub(crate) current: Option<Deck>,
    pub(crate) next: Option<Deck>,
    pub(crate) retiring: Vec<(Deck, Instant)>,
    pub(crate) output_paused: bool,
    /// Paused by an audio session interruption, to resume when it ends.
    pub(crate) resume_after_interruption: bool,
    pub(crate) near_end_sent: bool,
    pub(crate) crossfade: Option<CrossfadeConfig>,
    pub(crate) loudness: Option<f32>,
    pub(crate) buffering: bool,
    pub(crate) failed: HashSet<LoadId>,
}

impl Control {
    pub(crate) fn run(mut self) {
        let mut last_tick = Instant::now();
        loop {
            match self.rx.recv_timeout(TICK) {
                Ok(Ctl::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if last_tick.elapsed() >= TICK {
                last_tick = Instant::now();
                self.tick();
            }
        }
        self.ctrl.playing.store(false, Ordering::Relaxed);
        self.output.pause();
        self.send_render(RenderCmd::Clear);
        self.current = None;
        self.next = None;
        self.retiring.clear();
    }

    fn emit(&self, ev: EngineEvent) {
        self.shared.emit(ev);
    }

    fn send_render(&self, mut cmd: RenderCmd) {
        for _ in 0..200 {
            match self.cmds.push(cmd) {
                Ok(()) => return,
                Err(back) => {
                    cmd = back;
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        tracing::error!("audio thread isn't taking commands; dropping one");
    }

    fn playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    fn gain_for(&self, src: &StreamSource) -> f32 {
        match (self.loudness, src.loudness_db) {
            (Some(target), Some(l)) => db_to_gain((target - l).clamp(-24.0, 6.0)),
            _ => 1.0,
        }
    }

    fn retire(&mut self, deck: Deck, keep: f64) {
        self.retiring.push((deck, Instant::now() + Duration::from_secs_f64(keep.max(0.5))));
    }

    fn set_current_info(&self, deck: &Deck, pending_pos: f64) {
        *self.shared.current.lock() = Current {
            id: Some(deck.id()),
            epoch: deck.shared.epoch(),
            pending_pos,
            duration: deck.shared.duration(),
            ended: false,
            source: Some(deck.source()),
        };
    }

    fn handle(&mut self, msg: Ctl) {
        match msg {
            Ctl::Load { id, src, start_at, autoplay } => self.load(id, src, start_at, autoplay),
            Ctl::Preload { id, src } => {
                self.emit(EngineEvent::Loading(id));
                let gain = self.gain_for(&src);
                let (deck, reader) = deck::spawn(id, src, 0.0, gain, &self.deck_cfg, self.tx.clone());
                self.send_render(RenderCmd::SetNext(Some(reader)));
                self.next = Some(deck);
            }
            Ctl::PlayPreloaded => self.play_preloaded(),
            Ctl::CancelPreload => {
                if self.next.take().is_some() {
                    self.send_render(RenderCmd::SetNext(None));
                }
            }
            Ctl::Play => {
                self.resume_after_interruption = false;
                self.play();
            }
            Ctl::Pause => {
                self.resume_after_interruption = false;
                self.pause();
            }
            Ctl::Stop => {
                self.pause();
                self.send_render(RenderCmd::Clear);
                self.current = None;
                self.next = None;
                *self.shared.current.lock() = Current::default();
                self.emit(EngineEvent::Stopped);
            }
            Ctl::Seek(t) => self.seek(t),
            Ctl::Crossfade(c) => {
                self.crossfade = c.filter(|c| c.duration > 0.0);
                self.send_render(RenderCmd::Crossfade(self.crossfade));
            }
            Ctl::SkipSilence(s) => self.send_render(RenderCmd::SkipSilence(s)),
            Ctl::Loudness(target) => {
                self.loudness = target;
                for d in self.current.iter().chain(self.next.iter()) {
                    d.shared.gain.store(self.gain_for(&d.src));
                }
            }
            Ctl::UpdateUrl { id, url, headers } => {
                let decks = self.current.iter().chain(self.next.iter()).chain(self.retiring.iter().map(|r| &r.0));
                if let Some(d) = decks.into_iter().find(|d| d.id() == id) {
                    d.set_url(url, headers);
                }
            }
            Ctl::DeckReady { id, duration } => {
                let mut cur = self.shared.current.lock();
                if cur.id == Some(id) {
                    cur.duration = duration;
                }
                drop(cur);
                self.emit(EngineEvent::Ready { id, duration });
            }
            Ctl::DeckFailed { id, kind, message, fatal } => {
                if fatal {
                    self.failed.insert(id);
                }
                self.emit(EngineEvent::Error { id, kind, message });
            }
            Ctl::Shutdown => {}
        }
    }

    fn load(&mut self, id: LoadId, src: StreamSource, start_at: f64, autoplay: bool) {
        self.emit(EngineEvent::Loading(id));
        let gain = self.gain_for(&src);
        let (deck, reader) = deck::spawn(id, src, start_at, gain, &self.deck_cfg, self.tx.clone());
        let ended = self.shared.current.lock().ended;
        let how = match self.crossfade {
            Some(c) if self.playing() && self.current.is_some() && !ended => Switch::Crossfade(c),
            _ => Switch::Cut,
        };
        let keep = match how {
            // The old track plays until the new one has audio, then fades out.
            Switch::Crossfade(c) => c.duration + 20.0,
            Switch::Cut => 1.0,
        };
        if let Some(old) = self.current.take() {
            self.retire(old, keep);
        }
        self.send_render(RenderCmd::SetCurrent(reader, how));
        self.set_current_info(&deck, start_at.max(0.0));
        self.current = Some(deck);
        self.near_end_sent = false;
        if autoplay {
            self.play();
        } else {
            self.pause();
        }
    }

    fn play_preloaded(&mut self) {
        let Some(next) = self.next.take() else { return };
        let ended = self.shared.current.lock().ended;
        let how = match self.crossfade {
            Some(c) if self.playing() && self.current.is_some() && !ended => Switch::Crossfade(c),
            _ => Switch::Cut,
        };
        let keep = match how {
            Switch::Crossfade(c) => c.duration + 20.0,
            Switch::Cut => 1.0,
        };
        if let Some(old) = self.current.take() {
            self.retire(old, keep);
        }
        self.send_render(RenderCmd::PromoteNext(how));
        let id = next.id();
        self.set_current_info(&next, 0.0);
        self.current = Some(next);
        self.near_end_sent = false;
        self.emit(EngineEvent::SwitchedToPreloaded(id));
        if ended {
            self.play();
        }
    }

    fn play(&mut self) {
        let ended = self.shared.current.lock().ended;
        if ended {
            self.seek(0.0);
        }
        let was = self.shared.playing.swap(true, Ordering::Relaxed);
        self.ctrl.playing.store(true, Ordering::Relaxed);
        if self.output_paused {
            self.output.play();
            self.output_paused = false;
        }
        if !was {
            self.emit(EngineEvent::Playing);
        }
    }

    fn pause(&mut self) {
        let was = self.shared.playing.swap(false, Ordering::Relaxed);
        self.ctrl.playing.store(false, Ordering::Relaxed);
        if was {
            self.emit(EngineEvent::Paused);
        }
    }

    fn near_end_threshold(&self) -> f64 {
        let xf = self.crossfade.map_or(0.0, |c| c.duration + 5.0);
        self.cfg.near_end.max(xf)
    }

    fn seek(&mut self, t: f64) {
        let Some(deck) = &self.current else { return };
        let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
        let epoch = deck.seek(t);
        let duration = {
            let mut cur = self.shared.current.lock();
            cur.epoch = epoch;
            cur.pending_pos = t;
            cur.ended = false;
            cur.duration
        };
        if duration.is_some_and(|d| d - t > self.near_end_threshold()) {
            self.near_end_sent = false;
        }
        self.emit(EngineEvent::Seeked(t));
    }

    fn tick(&mut self) {
        while self.deck_garbage.pop().is_some() {}
        self.chain.collect_garbage();
        let now = Instant::now();
        self.retiring.retain(|(_, until)| *until > now);

        for ev in self.output.poll() {
            self.output_event(ev);
        }

        let heard = self.output.heard_frames();
        let playing = self.playing();
        self.tap.set_heard(heard, playing && !self.output_paused);
        let anchor = self.timeline.lookup(heard);

        // The preloaded track is now what's heard: it took over (gapless or crossfade).
        if let (Some(a), Some(next)) = (anchor, &self.next)
            && tag_id(a.tag) == next.id()
        {
            let next = self.next.take().expect("checked");
            let keep = self.crossfade.map_or(1.0, |c| c.duration + 1.0);
            if let Some(old) = self.current.take() {
                self.retire(old, keep);
            }
            let id = next.id();
            self.set_current_info(&next, 0.0);
            self.current = Some(next);
            self.near_end_sent = false;
            self.emit(EngineEvent::SwitchedToPreloaded(id));
        }

        let cur = self.shared.current.lock().clone();
        let Some(id) = cur.id else {
            self.park_if_done(heard);
            return;
        };
        let cur_tag = tag(id, cur.epoch);

        let buffering = playing && !cur.ended && self.status.starved.load(Ordering::Relaxed);
        if buffering != self.buffering {
            self.buffering = buffering;
            self.shared.buffering.store(buffering, Ordering::Relaxed);
            self.emit(EngineEvent::Buffering(buffering));
        }

        // The end, once it's heard.
        let ended_frame = self.status.ended_frame.load(Ordering::Acquire);
        if !cur.ended
            && ended_frame != NONE
            && heard >= ended_frame
            && self.status.ended_tag.load(Ordering::Relaxed) == cur_tag
        {
            self.shared.current.lock().ended = true;
            self.shared.playing.store(false, Ordering::Relaxed);
            self.ctrl.playing.store(false, Ordering::Relaxed);
            if !self.failed.contains(&id) {
                self.emit(EngineEvent::Ended(id));
            }
        }

        if !self.near_end_sent
            && let Some(d) = cur.duration
        {
            let pos = clock_at(&self.timeline, &self.shared, heard, Instant::now()).position;
            let remaining = d - pos;
            if pos > 0.0 && remaining <= self.near_end_threshold() {
                self.near_end_sent = true;
                self.emit(EngineEvent::NearEnd { id, remaining: remaining.max(0.0) });
            }
        }
        self.park_if_done(heard);
    }

    fn output_event(&mut self, ev: OutputEvent) {
        match ev {
            // Not the track's fault: no id, so players don't skip it. The output keeps retrying.
            OutputEvent::Lost(m) => {
                self.emit(EngineEvent::Error { id: LoadId::default(), kind: ErrorKind::Output, message: m })
            }
            OutputEvent::Changed(m) => tracing::info!("audio output moved: {m}"),
            OutputEvent::Interrupted => {
                tracing::info!("audio output interrupted");
                if self.playing() {
                    self.pause();
                    self.resume_after_interruption = true;
                }
                // The OS has already silenced it: no fade to wait for.
                self.output.pause();
                self.output_paused = true;
            }
            OutputEvent::InterruptionEnded { resume } => {
                tracing::info!("audio output interruption ended (resume: {resume})");
                if std::mem::take(&mut self.resume_after_interruption) && resume {
                    self.play();
                }
            }
        }
    }

    /// Pauses the device once the pause fade has been heard, so it doesn't play silence.
    fn park_if_done(&mut self, heard: u64) {
        if self.playing() || self.output_paused {
            return;
        }
        let parked = self.status.parked_frame.load(Ordering::Acquire);
        if parked != NONE && heard >= parked {
            self.output.pause();
            self.output_paused = true;
        }
    }
}
