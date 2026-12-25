//! The player thread: one loop that owns the queue and the audio engine and answers commands,
//! engine events and finished background jobs.

use crate::backend::{Audio, AudioEvent, Catalog, LoadId, Playable, Resolve};
use crate::options::{Persisted, PlayerOptions};
use crate::queue::Queue;
use crossbeam_channel::{Receiver, Sender, select, unbounded};
use parking_lot::RwLock;
use prune_core::{
    Command, Hub, LikeStatus, PlaybackStatus, PlayerEvent, PositionClock, QueueSource, RepeatMode,
    SEEK_DRIFT_THRESHOLD, Settings, Track,
};
use std::sync::Arc;
use std::time::Duration;

const TICK: Duration = Duration::from_millis(250);
const PERSIST_KEY: &str = "player";

enum Job {
    Resolved { token: u64, purpose: Purpose, result: Result<Playable, String> },
    Radio { turn: u64, result: Result<Vec<Track>, String> },
    RateFailed { id: Arc<str>, previous: LikeStatus, message: String },
}

#[derive(Clone, Copy)]
enum Purpose {
    Play { start_at: f64, autoplay: bool },
    Preload { index: usize },
}

struct Current {
    track: Arc<Track>,
    load: Option<LoadId>,
    retries: u8,
}

pub(crate) struct Run {
    hub: Hub,
    audio: Box<dyn Audio>,
    audio_rx: Receiver<AudioEvent>,
    resolve: Arc<dyn Resolve>,
    catalog: Arc<dyn Catalog>,
    rt: tokio::runtime::Handle,
    settings: Settings,
    opts: Arc<RwLock<PlayerOptions>>,
    jobs_tx: Sender<Job>,
    jobs_rx: Receiver<Job>,
    queue: Queue,
    current: Option<Current>,
    preloaded: Option<(LoadId, usize)>,
    preload_requested: Option<usize>,
    token: u64,
    want_play: bool,
    status: PlaybackStatus,
    volume: f32,
    muted: bool,
    rate: f32,
    repeat: RepeatMode,
    radio_pending: bool,
    /// Goes up when the queue is replaced, so a radio for the old one is dropped.
    radio_turn: u64,
    /// The queue ran out while waiting for the radio: play its first track when it comes.
    radio_starts: bool,
    failures: u8,
    source: QueueSource,
    last_tick: std::time::Instant,
}

impl Run {
    pub(crate) fn new(
        hub: Hub,
        audio: Box<dyn Audio>,
        resolve: Arc<dyn Resolve>,
        catalog: Arc<dyn Catalog>,
        rt: tokio::runtime::Handle,
        settings: Settings,
        opts: Arc<RwLock<PlayerOptions>>,
    ) -> Self {
        let audio_rx = audio.events();
        let (jobs_tx, jobs_rx) = unbounded();
        let persisted: Persisted = settings.get(PERSIST_KEY);
        let mut run = Self {
            hub,
            audio,
            audio_rx,
            resolve,
            catalog,
            rt,
            settings,
            opts,
            jobs_tx,
            jobs_rx,
            queue: Queue::new(),
            current: None,
            preloaded: None,
            preload_requested: None,
            token: 0,
            want_play: false,
            status: PlaybackStatus::Stopped,
            volume: persisted.volume.unwrap_or(1.0).clamp(0.0, 1.0),
            muted: persisted.muted,
            rate: persisted.rate.unwrap_or(1.0),
            repeat: persisted.repeat,
            radio_pending: false,
            radio_turn: 0,
            radio_starts: false,
            failures: 0,
            source: QueueSource::None,
            last_tick: std::time::Instant::now(),
        };
        if persisted.shuffle {
            run.queue.set_shuffle(true);
        }
        run.apply_gain();
        run.audio.set_muted(run.muted);
        run.audio.set_rate(run.rate);
        let (volume, muted, rate, repeat, shuffle) = (run.volume, run.muted, run.rate, run.repeat, persisted.shuffle);
        run.hub.update(|s| {
            s.volume = volume;
            s.muted = muted;
            s.rate = rate;
            s.repeat = repeat;
            s.shuffle = shuffle;
        });
        run
    }

    pub(crate) fn run(mut self) {
        let commands = self.hub.command_receiver();
        loop {
            select! {
                recv(commands) -> c => match c {
                    Ok(c) => self.command(c),
                    Err(_) => break,
                },
                recv(self.audio_rx) -> e => if let Ok(e) = e { self.audio_event(e) },
                recv(self.jobs_rx) -> j => if let Ok(j) = j { self.job(j) },
                default(TICK) => {},
            }
            self.tick();
        }
        self.audio.stop();
    }

    // ---- commands ----

    fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::PlayPause => {
                if self.want_play && self.status != PlaybackStatus::Stopped {
                    self.pause()
                } else {
                    self.play()
                }
            }
            Command::Stop => {
                self.want_play = false;
                self.audio.stop();
                self.set_status(PlaybackStatus::Stopped);
                self.seek_publish(0.0);
            }
            Command::Next => self.advance(false),
            Command::Previous => self.previous(),
            Command::Seek(s) => self.seek(s),
            Command::SeekBy(d) => {
                let pos = self.hub.read(|s| s.clock.now());
                self.seek(pos + d);
            }
            Command::SetVolume(v) => self.set_volume(v),
            Command::VolumeBy(d) => self.set_volume(self.volume + d),
            Command::SetMuted(m) => self.set_muted(m),
            Command::ToggleMute => self.set_muted(!self.muted),
            Command::SetRate(r) => {
                self.rate = r.clamp(0.25, 4.0);
                self.audio.set_rate(self.rate);
                let (rate, clock) = (self.rate, self.audio.clock());
                self.hub.update(|s| {
                    s.rate = rate;
                    s.clock = clock;
                });
                self.hub.publish(PlayerEvent::RateChanged(rate));
                self.persist();
            }
            Command::SetShuffle(on) => self.set_shuffle(on),
            Command::ToggleShuffle => self.set_shuffle(!self.queue.shuffled()),
            Command::SetRepeat(r) => self.set_repeat(r),
            Command::CycleRepeat => self.set_repeat(self.repeat.next()),
            Command::PlayTracks { tracks, start, source } => {
                let start_id = tracks.get(start).map(|t| t.id.clone());
                self.source = source;
                self.drop_radio();
                self.queue.set(tracks.into_iter().map(Arc::new).collect(), start);
                let idx = start_id.and_then(|id| self.queue.items().iter().position(|t| t.id == id)).unwrap_or(0);
                self.want_play = !self.opts.read().start_paused;
                self.queue_changed();
                self.start_track(idx, 0.0);
            }
            Command::PlayRadio(track) => {
                self.source = QueueSource::Radio(track.id.to_string());
                self.drop_radio();
                self.queue.set(vec![Arc::new(track)], 0);
                self.want_play = !self.opts.read().start_paused;
                self.queue_changed();
                self.start_track(0, 0.0);
                self.fetch_radio(false);
            }
            Command::Enqueue(tracks) => {
                let was_empty = self.current.is_none();
                self.queue.append(tracks.into_iter().map(Arc::new).collect());
                self.queue_changed();
                if was_empty {
                    self.want_play = true;
                    self.start_track(self.queue.index().unwrap_or(0), 0.0);
                }
            }
            Command::PlayNext(tracks) => {
                let was_empty = self.current.is_none();
                self.queue.insert_next(tracks.into_iter().map(Arc::new).collect());
                self.preloaded = None;
                self.preload_requested = None;
                self.queue_changed();
                if was_empty {
                    self.want_play = true;
                    self.start_track(self.queue.index().unwrap_or(0), 0.0);
                }
            }
            Command::JumpTo(i) => {
                if i < self.queue.len() {
                    self.want_play = true;
                    self.start_track(i, 0.0);
                }
            }
            Command::RemoveFromQueue(i) => {
                let was_current = self.queue.index() == Some(i);
                self.queue.remove(i);
                self.preloaded = None;
                self.preload_requested = None;
                if was_current {
                    match self.queue.index() {
                        Some(n) => self.start_track(n, 0.0),
                        None => self.stop_all(),
                    }
                }
                self.queue_changed();
            }
            Command::MoveInQueue { from, to } => {
                self.queue.move_item(from, to);
                self.preloaded = None;
                self.preload_requested = None;
                self.queue_changed();
            }
            Command::ClearQueue => {
                self.drop_radio();
                self.queue.clear();
                self.stop_all();
                self.queue_changed();
            }
            Command::SetLike(l) => self.set_like(l),
            Command::ToggleLike => {
                let cur = self.current_like();
                self.set_like(if cur == LikeStatus::Like { LikeStatus::Indifferent } else { LikeStatus::Like });
            }
            Command::ToggleDislike => {
                let cur = self.current_like();
                self.set_like(if cur == LikeStatus::Dislike { LikeStatus::Indifferent } else { LikeStatus::Dislike });
            }
        }
    }

    fn play(&mut self) {
        self.want_play = true;
        match &self.current {
            Some(c) if c.load.is_some() => {
                if self.status == PlaybackStatus::Stopped {
                    // Played to the end with nothing after it: start over.
                    if let Some(i) = self.queue.index() {
                        self.start_track(i, 0.0);
                    }
                } else {
                    self.audio.play();
                }
            }
            Some(_) => {} // resolving; it will autoplay
            None => {
                if !self.queue.is_empty() {
                    self.start_track(self.queue.index().unwrap_or(0), 0.0);
                }
            }
        }
    }

    fn pause(&mut self) {
        self.want_play = false;
        if self.current.as_ref().is_some_and(|c| c.load.is_some()) {
            self.audio.pause();
        } else if self.status != PlaybackStatus::Stopped {
            self.set_status(PlaybackStatus::Paused);
        }
    }

    fn previous(&mut self) {
        let pos = self.hub.read(|s| s.clock.now());
        if pos > self.opts.read().restart_threshold || self.queue.prev_index(self.repeat).is_none() {
            self.seek(0.0);
            return;
        }
        if let Some(i) = self.queue.prev_index(self.repeat) {
            self.want_play = true;
            self.start_track(i, 0.0);
        }
    }

    fn seek(&mut self, seconds: f64) {
        if self.current.is_none() {
            return;
        }
        let max = self.hub.read(|s| s.duration()).unwrap_or(f64::MAX);
        let s = seconds.clamp(0.0, (max - 0.05).max(0.0));
        self.audio.seek(s);
        self.seek_publish(s);
    }

    /// Moves the published clock to `s` and tells everyone it jumped.
    fn seek_publish(&mut self, s: f64) {
        let rate = if self.status == PlaybackStatus::Playing { f64::from(self.rate) } else { 0.0 };
        let clock = PositionClock::new(s, rate);
        self.hub.update(|snap| snap.clock = clock);
        self.hub.publish(PlayerEvent::Seeked(s));
    }

    fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        self.apply_gain();
        let (volume, muted) = (self.volume, self.muted);
        self.hub.update(|s| s.volume = volume);
        self.hub.publish(PlayerEvent::VolumeChanged { volume, muted });
        self.persist();
    }

    fn set_muted(&mut self, m: bool) {
        self.muted = m;
        self.audio.set_muted(m);
        let (volume, muted) = (self.volume, self.muted);
        self.hub.update(|s| s.muted = muted);
        self.hub.publish(PlayerEvent::VolumeChanged { volume, muted });
        self.persist();
    }

    fn apply_gain(&mut self) {
        let curve = self.opts.read().volume_curve;
        self.audio.set_gain(curve.gain(self.volume));
    }

    fn set_shuffle(&mut self, on: bool) {
        self.queue.set_shuffle(on);
        self.preloaded = None;
        self.preload_requested = None;
        self.hub.update(|s| s.shuffle = on);
        self.hub.publish(PlayerEvent::ShuffleChanged(on));
        self.queue_changed();
        self.persist();
    }

    fn set_repeat(&mut self, r: RepeatMode) {
        self.repeat = r;
        self.preloaded = None;
        self.preload_requested = None;
        self.hub.update(|s| s.repeat = r);
        self.hub.publish(PlayerEvent::RepeatChanged(r));
        self.sync_queue_info();
        self.persist();
    }

    fn current_like(&self) -> LikeStatus {
        self.current.as_ref().map_or(LikeStatus::Indifferent, |c| c.track.like)
    }

    fn set_like(&mut self, like: LikeStatus) {
        let Some(cur) = &self.current else { return };
        let id = cur.track.id.clone();
        let previous = cur.track.like;
        if let Some(t) = self.queue.update_track(&id, |t| t.like = like) {
            self.current.as_mut().unwrap().track = t.clone();
            self.hub.update(|s| s.track = Some(t));
        }
        self.queue_changed();
        self.hub.publish(PlayerEvent::LikeChanged(like));
        let catalog = self.catalog.clone();
        let tx = self.jobs_tx.clone();
        self.rt.spawn(async move {
            if let Err(e) = catalog.rate(id.clone(), like).await {
                let _ = tx.send(Job::RateFailed { id, previous, message: e.to_string() });
            }
        });
        if like == LikeStatus::Dislike && self.opts.read().skip_disliked {
            self.advance(false);
        }
    }

    // ---- tracks ----

    fn start_track(&mut self, index: usize, start_at: f64) {
        let Some(track) = self.queue.jump(index).cloned() else { return };
        self.token += 1;
        self.radio_starts = false;
        let token = self.token;
        if self.opts.read().skip_disliked && track.like == LikeStatus::Dislike && self.failures < 50 {
            self.failures += 1;
            if let Some(n) = self.queue.skip_index(self.repeat).filter(|&n| n != index) {
                self.start_track(n, 0.0);
                return;
            }
        }
        if let Some(prev) = &self.current
            && prev.load.is_some()
        {
            self.audio.stop();
        }
        self.preloaded = None;
        self.preload_requested = None;
        self.current = Some(Current { track: track.clone(), load: None, retries: 0 });
        let duration = track.duration;
        self.hub.update(|s| {
            s.track = Some(track.clone());
            s.duration = duration;
            s.clock = PositionClock::new(start_at, 0.0);
            s.buffering = true;
            s.error = None;
        });
        self.sync_queue_info();
        self.hub.publish(PlayerEvent::TrackChanged(Some(track.clone())));
        self.hub.publish(PlayerEvent::Seeked(start_at));
        self.hub.publish(PlayerEvent::Buffering(true));
        if self.want_play && self.status != PlaybackStatus::Playing {
            // Show "playing" intent right away; the clock stays frozen until audio starts.
            self.set_status(PlaybackStatus::Playing);
        }
        let autoplay = self.want_play;
        self.spawn_resolve(token, track.id.clone(), Purpose::Play { start_at, autoplay });
        let upcoming: Vec<Arc<str>> = self.queue.upcoming(self.opts.read().prefetch).map(|t| t.id.clone()).collect();
        if !upcoming.is_empty() {
            self.resolve.prefetch(upcoming);
        }
        self.maybe_fill_radio();
    }

    fn spawn_resolve(&self, token: u64, id: Arc<str>, purpose: Purpose) {
        let resolve = self.resolve.clone();
        let tx = self.jobs_tx.clone();
        self.rt.spawn(async move {
            let result = resolve.resolve(id).await.map_err(|e| e.to_string());
            let _ = tx.send(Job::Resolved { token, purpose, result });
        });
    }

    /// Moves to the next track. `auto` when the last one ended on its own.
    fn advance(&mut self, auto: bool) {
        let next = if auto { self.queue.next_index(self.repeat) } else { self.queue.skip_index(self.repeat) };
        match next {
            Some(i) if auto && Some(i) == self.queue.index() => {
                // Repeat one.
                self.audio.seek(0.0);
                self.audio.play();
                self.seek_publish(0.0);
            }
            Some(i) => {
                if !auto {
                    self.want_play = true;
                }
                if self.preloaded.is_some_and(|(_, pi)| pi == i) {
                    self.audio.play_preloaded();
                } else {
                    self.start_track(i, 0.0);
                }
            }
            None => {
                if self.opts.read().autoplay_radio && self.current.is_some() {
                    self.fetch_radio(true);
                } else if auto {
                    self.want_play = false;
                    self.set_status(PlaybackStatus::Stopped);
                }
            }
        }
    }

    fn maybe_fill_radio(&mut self) {
        if !self.opts.read().autoplay_radio || self.repeat != RepeatMode::None || self.radio_pending {
            return;
        }
        if self.queue.upcoming(2).count() < 2
            && !matches!(self.source, QueueSource::Album(_) | QueueSource::Playlist(_))
        {
            self.fetch_radio(false);
        }
    }

    fn drop_radio(&mut self) {
        self.radio_turn += 1;
        self.radio_pending = false;
        self.radio_starts = false;
    }

    fn fetch_radio(&mut self, start_after: bool) {
        self.radio_starts |= start_after;
        if self.radio_pending {
            return;
        }
        let Some(seed) = self.queue.items().last().cloned().or_else(|| self.current.as_ref().map(|c| c.track.clone()))
        else {
            return;
        };
        self.radio_pending = true;
        let catalog = self.catalog.clone();
        let tx = self.jobs_tx.clone();
        let turn = self.radio_turn;
        self.rt.spawn(async move {
            let result = catalog.radio(seed).await.map_err(|e| e.to_string());
            let _ = tx.send(Job::Radio { turn, result });
        });
    }

    fn stop_all(&mut self) {
        self.token += 1;
        self.audio.stop();
        self.current = None;
        self.preloaded = None;
        self.preload_requested = None;
        self.want_play = false;
        self.hub.update(|s| {
            s.track = None;
            s.duration = None;
            s.clock = PositionClock::default();
            s.buffering = false;
        });
        self.set_status(PlaybackStatus::Stopped);
        self.hub.publish(PlayerEvent::TrackChanged(None));
    }

    // ---- engine events ----

    fn is_current(&self, id: LoadId) -> bool {
        self.current.as_ref().and_then(|c| c.load) == Some(id)
    }

    fn audio_event(&mut self, e: AudioEvent) {
        match e {
            AudioEvent::Ready { id, duration } if self.is_current(id) => {
                if let Some(d) = duration {
                    self.hub.update(|s| s.duration = Some(d));
                    self.hub.publish(PlayerEvent::DurationChanged(d));
                }
            }
            AudioEvent::Ready { id, .. } => {
                if self.preloaded.is_some_and(|(p, _)| p == id) {
                    // fine: preloaded track is ready
                }
            }
            AudioEvent::Playing => {
                self.failures = 0;
                self.set_buffering(false);
                self.set_status(PlaybackStatus::Playing);
            }
            AudioEvent::Paused => {
                if self.status != PlaybackStatus::Stopped {
                    self.set_status(PlaybackStatus::Paused);
                }
            }
            AudioEvent::Buffering(b) => self.set_buffering(b),
            AudioEvent::Seeked(_) => {
                // We already published the seek when it was asked for; the next tick corrects
                // any drift over the threshold.
            }
            AudioEvent::NearEnd { id, .. } if self.is_current(id) => self.request_preload(),
            AudioEvent::NearEnd { .. } => {}
            AudioEvent::Ended(id) if self.is_current(id) => {
                if let Some(c) = &self.current {
                    self.hub.publish(PlayerEvent::TrackEnded(c.track.clone()));
                }
                self.advance(true);
            }
            AudioEvent::Ended(_) => {}
            AudioEvent::SwitchedToPreloaded(id) => {
                let Some((pid, index)) = self.preloaded.take() else { return };
                if pid != id {
                    return;
                }
                if let Some(c) = &self.current {
                    self.hub.publish(PlayerEvent::TrackEnded(c.track.clone()));
                }
                let Some(track) = self.queue.jump(index).cloned() else { return };
                self.token += 1;
                self.preload_requested = None;
                self.current = Some(Current { track: track.clone(), load: Some(id), retries: 0 });
                let duration = self.audio.duration().or(track.duration);
                let clock = self.audio.clock();
                self.hub.update(|s| {
                    s.track = Some(track.clone());
                    s.duration = duration;
                    s.clock = clock;
                    s.error = None;
                });
                self.sync_queue_info();
                self.hub.publish(PlayerEvent::TrackChanged(Some(track)));
                self.hub.publish(PlayerEvent::Seeked(clock.now()));
                if let Some(d) = duration {
                    self.hub.publish(PlayerEvent::DurationChanged(d));
                }
                let upcoming: Vec<Arc<str>> =
                    self.queue.upcoming(self.opts.read().prefetch).map(|t| t.id.clone()).collect();
                self.resolve.prefetch(upcoming);
                self.maybe_fill_radio();
            }
            AudioEvent::Error { id, message, expired } if self.is_current(id) => {
                let Some(c) = self.current.as_mut() else { return };
                if expired && c.retries < 2 {
                    c.retries += 1;
                    let vid = c.track.id.clone();
                    self.resolve.invalidate(&vid);
                    let pos = self.audio.clock().now();
                    self.token += 1;
                    c.load = None;
                    let autoplay = self.want_play;
                    self.spawn_resolve(self.token, vid, Purpose::Play { start_at: pos, autoplay });
                } else {
                    self.fail(message);
                }
            }
            // The audio device, not a track: say so without skipping. The engine keeps retrying.
            AudioEvent::Error { id: 0, message, .. } => {
                self.hub.update(|s| s.error = Some(message.clone()));
                self.hub.publish(PlayerEvent::Error(message));
            }
            AudioEvent::Error { id, .. } => {
                if self.preloaded.is_some_and(|(p, _)| p == id) {
                    self.preloaded = None;
                }
            }
        }
    }

    fn request_preload(&mut self) {
        let Some(next) = self.queue.next_index(self.repeat) else { return };
        if Some(next) == self.queue.index() || self.preload_requested == Some(next) {
            return;
        }
        let Some(track) = self.queue.items().get(next).cloned() else { return };
        self.preload_requested = Some(next);
        self.spawn_resolve(self.token, track.id.clone(), Purpose::Preload { index: next });
    }

    fn fail(&mut self, message: String) {
        self.hub.update(|s| {
            s.error = Some(message.clone());
            s.buffering = false;
        });
        self.hub.publish(PlayerEvent::Error(message));
        self.failures += 1;
        if self.failures < 3 && self.want_play {
            self.advance(false);
        } else {
            self.want_play = false;
            self.set_status(PlaybackStatus::Paused);
        }
    }

    // ---- background jobs ----

    fn job(&mut self, job: Job) {
        match job {
            Job::Resolved { token, purpose, result } => {
                if token != self.token {
                    return;
                }
                match (purpose, result) {
                    (Purpose::Play { start_at, autoplay }, Ok(p)) => {
                        let autoplay = autoplay && self.want_play;
                        if let Some(d) = p.duration {
                            self.hub.update(|s| {
                                if s.duration.is_none() {
                                    s.duration = Some(d);
                                }
                            });
                        }
                        let id = self.audio.load(p, start_at, autoplay);
                        if let Some(c) = self.current.as_mut() {
                            c.load = Some(id);
                        }
                        if !autoplay {
                            self.set_buffering(false);
                            self.set_status(PlaybackStatus::Paused);
                        }
                    }
                    (Purpose::Play { .. }, Err(e)) => self.fail(e),
                    (Purpose::Preload { index }, Ok(p)) => {
                        if self.preload_requested == Some(index) {
                            let id = self.audio.preload(p);
                            self.preloaded = Some((id, index));
                        }
                    }
                    (Purpose::Preload { .. }, Err(_)) => self.preload_requested = None,
                }
            }
            Job::Radio { turn, .. } if turn != self.radio_turn => {}
            Job::Radio { result, .. } => {
                self.radio_pending = false;
                let start_after = std::mem::take(&mut self.radio_starts);
                let Ok(tracks) = result else {
                    if start_after {
                        self.want_play = false;
                        self.set_status(PlaybackStatus::Stopped);
                    }
                    return;
                };
                // A track started from a bare id (a link, `--play`) gets its metadata from the radio,
                // which leads with the seed.
                for t in &tracks {
                    let bare = self.queue.items().iter().any(|q| q.id == t.id && q.title.is_empty());
                    if bare {
                        let full = t.clone();
                        if let Some(nt) = self.queue.update_track(&t.id, |q| {
                            let like = q.like;
                            *q = full.clone();
                            q.like = like;
                        }) && self.current.as_ref().is_some_and(|c| c.track.id == nt.id)
                        {
                            self.current.as_mut().unwrap().track = nt.clone();
                            let dur = self.hub.read(|s| s.duration).or(nt.duration);
                            self.hub.update(|s| {
                                s.track = Some(nt.clone());
                                s.duration = dur;
                            });
                            self.hub.publish(PlayerEvent::TrackChanged(Some(nt)));
                        }
                    }
                }
                let have: std::collections::HashSet<Arc<str>> =
                    self.queue.items().iter().map(|t| t.id.clone()).collect();
                let fresh: Vec<Arc<Track>> =
                    tracks.into_iter().filter(|t| !have.contains(&t.id)).map(Arc::new).collect();
                if fresh.is_empty() {
                    if start_after {
                        self.want_play = false;
                        self.set_status(PlaybackStatus::Stopped);
                    }
                    return;
                }
                self.queue.append(fresh);
                self.queue_changed();
                if start_after && let Some(n) = self.queue.skip_index(RepeatMode::None) {
                    self.start_track(n, 0.0);
                }
            }
            Job::RateFailed { id, previous, message } => {
                if let Some(t) = self.queue.update_track(&id, |t| t.like = previous)
                    && self.current.as_ref().is_some_and(|c| c.track.id == id)
                {
                    self.current.as_mut().unwrap().track = t.clone();
                    self.hub.update(|s| s.track = Some(t));
                    self.hub.publish(PlayerEvent::LikeChanged(previous));
                }
                self.queue_changed();
                self.hub.publish(PlayerEvent::Error(format!("Couldn't save rating: {message}")));
            }
        }
    }

    // ---- clock ----

    /// Every turn of the loop: refresh the published clock from the engine, and publish
    /// Seeked only when the engine disagrees with the extrapolated clock by more than 100 ms.
    fn tick(&mut self) {
        if self.current.as_ref().is_none_or(|c| c.load.is_none()) {
            return;
        }
        let engine = self.audio.clock();
        let published = self.hub.read(|s| s.clock);
        let drifted = if published.rate == 0.0 && engine.rate > 0.0 {
            // Audio just became audible: the engine may have moved on by up to the time since our
            // frozen sample. That's playback starting, not a jump.
            let since = engine.at.saturating_duration_since(published.at).as_secs_f64() * engine.rate;
            let ahead = engine.position - published.position;
            ahead < -SEEK_DRIFT_THRESHOLD || ahead > since + SEEK_DRIFT_THRESHOLD
        } else {
            published.drift(&engine) > SEEK_DRIFT_THRESHOLD
        };
        let started_or_stopped = (published.rate == 0.0) != (engine.rate == 0.0);
        let moved = engine.rate != published.rate || engine.position != published.position;
        if !moved {
            return;
        }
        self.hub.update(|s| s.clock = engine);
        if drifted {
            self.hub.publish(PlayerEvent::Seeked(engine.now()));
        } else if started_or_stopped {
            // The clock started or stopped moving: listeners that extrapolate (macOS Now
            // Playing, MPRIS Rate) need the new rate, without a Seeked.
            self.hub.publish(PlayerEvent::StatusChanged(self.status));
        }
        if self.status == PlaybackStatus::Playing && self.last_tick.elapsed() >= TICK - Duration::from_millis(20) {
            self.last_tick = std::time::Instant::now();
            self.hub.publish(PlayerEvent::Tick(engine));
        }
    }

    // ---- snapshot helpers ----

    fn set_status(&mut self, status: PlaybackStatus) {
        // The clock's rate follows the status; re-take it so readers stop or start extrapolating
        // from the right place (no Seeked: play/pause is not a jump).
        let clock = if self.current.as_ref().is_some_and(|c| c.load.is_some()) {
            self.audio.clock()
        } else {
            let c = self.hub.read(|s| s.clock);
            PositionClock::new(c.now(), 0.0)
        };
        let old_rate = self.hub.read(|s| s.clock.rate);
        let changed = self.status != status || (old_rate == 0.0) != (clock.rate == 0.0);
        self.status = status;
        self.hub.update(|s| {
            s.status = status;
            s.clock = clock;
        });
        if changed {
            self.hub.publish(PlayerEvent::StatusChanged(status));
        }
    }

    fn set_buffering(&mut self, b: bool) {
        let changed = self.hub.read(|s| s.buffering != b);
        if changed {
            self.hub.update(|s| s.buffering = b);
            self.hub.publish(PlayerEvent::Buffering(b));
        }
    }

    fn sync_queue_info(&mut self) {
        let index = self.queue.index();
        let len = self.queue.len();
        let can_next = self.queue.skip_index(self.repeat).is_some() || self.opts.read().autoplay_radio;
        let can_previous = self.current.is_some();
        let list = Arc::new(self.queue.items().to_vec());
        self.hub.update(|s| {
            s.queue_index = index;
            s.queue_len = len;
            s.queue = list;
            s.can_next = can_next;
            s.can_previous = can_previous;
        });
    }

    fn queue_changed(&mut self) {
        self.sync_queue_info();
        self.hub.publish(PlayerEvent::QueueChanged);
    }

    fn persist(&self) {
        let p = Persisted {
            volume: Some(self.volume),
            muted: self.muted,
            shuffle: self.queue.shuffled(),
            repeat: self.repeat,
            rate: Some(self.rate),
        };
        self.settings.set(PERSIST_KEY, &p);
    }
}
