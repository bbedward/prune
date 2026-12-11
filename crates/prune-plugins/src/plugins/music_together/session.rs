//! A Music Together session: Pear's host and guest listeners (index.ts) driving Prune's player.
//!
//! Both sides keep `shared`, the session's list of `{videoId, ownerId}`. Messages change it and
//! the local queue is then brought in line with [`logic::reconcile`]. The host's own edits are
//! read back from its queue and sent as `SYNC_QUEUE`; a guest's own edits are recognised with
//! [`logic::user_edit`] and sent to the host as Pear's queue messages.

use super::logic::{self, QueueOp, UserEdit};
use super::peer::{self, PeerEvent, PeerHandle};
use super::protocol::{Event, Msg, Permission, Profile, Progress, STATE_PAUSED, STATE_PLAYING, VideoData};
use super::signal::Server;
use crate::api::PluginCx;
use crate::plugins::util::{Shutdown, event_stream};
use futures_util::future::join_all;
use prune_core::{Command, PlaybackStatus, PlayerEvent, PlayerSnapshot, QueueSource, Track};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Host,
    Guest(String),
}

#[derive(Debug)]
pub enum Ctl {
    Permission(Permission),
}

/// How long our own commands' echoes (queue changes, seeks, play/pause) are ignored.
const IGNORE: Duration = Duration::from_millis(1200);
/// Local queue edits settle for this long before they're read back.
const SETTLE: Duration = Duration::from_millis(400);

pub struct Session {
    cx: PluginCx,
    host: bool,
    peer: PeerHandle,
    me: Profile,
    profiles: BTreeMap<String, Profile>,
    permission: Permission,
    shared: Vec<VideoData>,
    /// Guest: the connection to the host. Host: connection id → peer id of each guest.
    host_conn: Option<String>,
    guests: HashMap<String, String>,
    cache: HashMap<String, Track>,
    ignore_until: Instant,
    reconcile_due: Option<Instant>,
    observe_due: Option<Instant>,
    last_local: Option<Vec<String>>,
    pending_index: Option<usize>,
    natural_advance: bool,
    last_track_change: Instant,
}

pub fn set_status(cx: &PluginCx, status: &str, session_id: &str) {
    cx.settings.set("status", Value::String(status.into()));
    cx.settings.set("session_id", Value::String(session_id.into()));
    cx.host.refresh();
}

fn now_ms() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis().to_string())
        .unwrap_or_default()
}

fn local_ids(s: &PlayerSnapshot) -> Vec<String> {
    s.queue.iter().map(|t| t.id.to_string()).collect()
}

fn ids(list: &[VideoData]) -> Vec<String> {
    list.iter().map(|v| v.video_id.clone()).collect()
}

/// Runs one session until `stop`, a fatal error or the host going away.
pub async fn run(cx: PluginCx, role: Role, server: Server, mut ctl: mpsc::UnboundedReceiver<Ctl>, stop: Shutdown) {
    let host = role == Role::Host;
    set_status(&cx, if host { "Starting session…" } else { "Joining session…" }, "");
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let peer = match peer::start(cx.http.clone(), server, peer::pear_ice_servers(), ev_tx, stop.clone()).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("music-together: {e}");
            cx.host.toast(if host { "Failed to host Music Together" } else { "Failed to join Music Together" });
            set_status(&cx, &format!("Disconnected ({e})"), "");
            return;
        }
    };
    let mut me = Profile::default_for(&peer.id, &now_ms());
    let name = cx.settings.str("name");
    if !name.trim().is_empty() {
        me.name = name.trim().to_owned();
        me.thumbnail = format!("https://ui-avatars.com/api/?name={}&background=random", me.name.replace(' ', "+"));
    }
    let permission = Permission::parse(&cx.settings.str("permission")).unwrap_or_default();
    let mut s = Session {
        cx: cx.clone(),
        host,
        peer: peer.clone(),
        me: me.clone(),
        profiles: BTreeMap::new(),
        permission,
        shared: Vec::new(),
        host_conn: None,
        guests: HashMap::new(),
        cache: HashMap::new(),
        ignore_until: Instant::now(),
        reconcile_due: None,
        observe_due: None,
        last_local: None,
        pending_index: None,
        natural_advance: false,
        last_track_change: Instant::now(),
    };

    if host {
        s.profiles.insert(peer.id.clone(), me);
        let snap = cx.hub.snapshot();
        s.shared = local_ids(&snap)
            .into_iter()
            .map(|id| VideoData { video_id: id, owner_id: Some(peer.id.clone()) })
            .collect();
        s.last_local = Some(ids(&s.shared));
        cx.host.toast(&format!("Music Together: hosting. Share your session ID {}", peer.id));
    } else {
        let Role::Guest(host_id) = &role else { unreachable!() };
        peer.connect(host_id.trim());
        let joined = tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(ev) = ev_rx.recv().await {
                match ev {
                    PeerEvent::Connected { conn, outgoing: true, .. } => return Some(conn),
                    PeerEvent::Unavailable(_) | PeerEvent::Fatal(_) => return None,
                    _ => {}
                }
            }
            None
        });
        let conn = tokio::select! {
            r = joined => r.ok().flatten(),
            _ = stop.wait() => None,
        };
        let Some(conn) = conn else {
            cx.host.toast("Failed to join Music Together");
            set_status(&cx, "Disconnected (could not reach the host)", "");
            stop.trigger();
            return;
        };
        s.host_conn = Some(conn);
        // The guest's player follows the host: no radio of its own (Pear drops ADD_AUTOMIX_ITEMS).
        if let Some(p) = cx.host.player() {
            p.set_autoplay_radio(false);
        }
        // onJoin: introduce ourselves, then ask for profiles, permission and the queue.
        s.send(Msg::Identify(Some(s.me.clone())).into());
        s.send(Msg::SyncProfile(None).into());
        s.send(Msg::Permission(None).into());
        s.send(Msg::SyncQueue(None).into());
        cx.host.toast("Joined Music Together");
    }
    s.update_status();

    let mut hub = event_stream(&cx.hub, &stop);
    let mut second = tokio::time::interval(Duration::from_secs(1));
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let ended_by_host = loop {
        tokio::select! {
            _ = stop.wait() => break false,
            Some(c) = ctl.recv() => match c {
                Ctl::Permission(p) if s.host && p != s.permission => {
                    s.permission = p;
                    s.send(Msg::Permission(Some(p)).into());
                    cx.host.toast(&format!("Music Together permission changed to \"{}\"", p.label()));
                    s.update_status();
                }
                _ => {}
            },
            ev = ev_rx.recv() => match ev {
                Some(PeerEvent::Data { conn, peer: from, data }) => {
                    if let Some(e) = Event::from_json(&data) {
                        if s.host { s.host_event(Some((&conn, &from)), e).await } else { s.guest_event(e).await }
                    }
                }
                Some(PeerEvent::Connected { conn, peer: from, .. }) => {
                    if s.host { s.guests.insert(conn, from); s.update_status(); }
                }
                Some(PeerEvent::Closed { conn, peer: from }) => {
                    if s.host {
                        s.guests.remove(&conn);
                        let name = s.profiles.remove(&from).map(|p| p.name).unwrap_or_else(|| "Unknown User".into());
                        cx.host.toast(&format!("{name} left Music Together"));
                        s.update_status();
                    } else if s.host_conn.as_deref() == Some(conn.as_str()) {
                        break true;
                    }
                }
                Some(PeerEvent::Fatal(e)) => { tracing::warn!("music-together: {e}"); break !s.host; }
                Some(_) => {}
                None => break true,
            },
            Some(e) = hub.recv() => s.on_player(e),
            _ = second.tick() => {
                if s.host {
                    let snap = cx.hub.snapshot();
                    let p = Progress { progress: Some(snap.clock.now()), state: Some(player_state(&snap)), index: Some(snap.queue_index.unwrap_or(0) as i64) };
                    s.send(Msg::SyncProgress(Some(p)).into());
                }
            }
            _ = tick.tick() => s.on_tick().await,
        }
    };
    if !s.host
        && let Some(p) = cx.host.player()
    {
        p.set_autoplay_radio(true);
    }
    if let Some(c) = &s.host_conn {
        s.peer.close(c);
    }
    stop.trigger();
    cx.host.toast(if ended_by_host { "Music Together disconnected" } else { "Music Together closed" });
    set_status(&cx, "Disconnected", "");
}

/// YouTube's `getPlayerState()` for the snapshot: 1 playing, 2 paused, 3 buffering.
fn player_state(s: &PlayerSnapshot) -> i64 {
    match s.status {
        _ if s.buffering && s.status == PlaybackStatus::Playing => 3,
        PlaybackStatus::Playing => STATE_PLAYING,
        _ => STATE_PAUSED,
    }
}

impl Session {
    fn send(&self, e: Event) {
        let v = e.to_json();
        match (&self.host_conn, self.host) {
            (Some(c), false) => self.peer.send_to(c, v),
            _ => self.peer.broadcast(v),
        }
    }

    fn update_status(&self) {
        let status = if self.host {
            let mut names: Vec<String> =
                self.profiles.iter().filter(|(id, _)| **id != self.peer.id).map(|(_, p)| p.name.clone()).collect();
            let anonymous = self.guests.len().saturating_sub(names.len());
            names.extend(std::iter::repeat_n("Guest".to_owned(), anonymous));
            let users = if names.is_empty() { "No connected users".to_owned() } else { names.join(", ") };
            format!("Connected as Host · {} · {users}", self.permission.label())
        } else {
            let others: Vec<String> =
                self.profiles.iter().filter(|(id, _)| **id != self.peer.id).map(|(_, p)| p.name.clone()).collect();
            format!(
                "Connected as Guest · {} · with {}",
                self.permission.label(),
                if others.is_empty() { "the host".into() } else { others.join(", ") }
            )
        };
        set_status(&self.cx, &status, if self.host { &self.peer.id } else { "" });
    }

    fn command(&mut self, c: Command) {
        self.ignore_until = Instant::now() + IGNORE;
        self.cx.hub.send(c);
    }

    fn schedule_reconcile(&mut self) {
        self.reconcile_due = Some(Instant::now() + Duration::from_millis(50));
    }

    // ---------------------------------------------------------------- shared-list edits

    fn apply_add(&mut self, list: &[VideoData], index: Option<usize>) {
        let at = index.filter(|&i| i <= self.shared.len()).unwrap_or(self.shared.len());
        self.shared.splice(at..at, list.iter().cloned());
        self.schedule_reconcile();
    }

    fn apply_remove(&mut self, index: usize) {
        if index < self.shared.len() {
            self.shared.remove(index);
            self.schedule_reconcile();
        }
    }

    fn apply_move(&mut self, from: usize, to: usize) {
        if from < self.shared.len() && to < self.shared.len() {
            let v = self.shared.remove(from);
            self.shared.insert(to, v);
            self.schedule_reconcile();
        }
    }

    /// Index `i` of the shared list, if the local queue currently plays it there.
    fn jump_if_needed(&mut self, i: usize) {
        let snap = self.cx.hub.snapshot();
        let Some(want) = self.shared.get(i) else { return };
        let playing_it = snap.track.as_ref().is_some_and(|t| *t.id == *want.video_id) && snap.queue_index == Some(i);
        if !playing_it && i < snap.queue_len && local_ids(&snap) == ids(&self.shared) {
            self.command(Command::JumpTo(i));
        } else if !playing_it {
            self.pending_index = Some(i);
            self.schedule_reconcile();
        }
    }

    fn apply_progress(&mut self, p: &Progress, level: u8) {
        let snap = self.cx.hub.snapshot();
        let synced = local_ids(&snap) == ids(&self.shared);
        let a = logic::progress_action(
            p,
            level,
            snap.clock.now(),
            snap.is_playing(),
            if synced { snap.queue_index } else { None },
            if synced { snap.queue_len } else { usize::MAX },
        );
        if let Some(t) = a.seek {
            self.command(Command::Seek(t));
        }
        match a.play {
            Some(true) => self.command(Command::Play),
            Some(false) => self.command(Command::Pause),
            None => {}
        }
        if let Some(i) = a.jump {
            self.jump_if_needed(i);
        }
    }

    // ---------------------------------------------------------------- host

    /// index.ts `onHost` listener; `from` is `None` for the host's own events.
    async fn host_event(&mut self, from: Option<(&str, &str)>, event: Event) {
        let mut next = Some(event);
        while let Some(Event { msg, mut after }) = next.take() {
            let guest = from.is_some();
            let host_only = guest && self.permission == Permission::HostOnly;
            let resync = |s: &Self| s.send(Msg::SyncQueue(Some(s.shared.clone())).into());
            match msg {
                Msg::ClearQueue if host_only => return resync(self),
                Msg::ClearQueue => {
                    self.shared.clear();
                    self.schedule_reconcile();
                    self.send(Msg::ClearQueue.into());
                }
                Msg::SetIndex { index } => {
                    self.jump_if_needed(index);
                    self.send(Msg::SetIndex { index }.into());
                }
                Msg::AddSongs { .. } | Msg::RemoveSong { .. } if host_only => return resync(self),
                Msg::MoveSong { .. } if host_only => {
                    resync(self);
                    break;
                }
                Msg::AddSongs { video_list, index } => {
                    let owner = from.map(|(_, p)| p.to_owned()).unwrap_or_else(|| self.peer.id.clone());
                    let list: Vec<VideoData> = video_list
                        .into_iter()
                        .map(|v| VideoData { owner_id: v.owner_id.or_else(|| Some(owner.clone())), ..v })
                        .collect();
                    self.apply_add(&list, index);
                    self.send(Event { msg: Msg::AddSongs { video_list: list, index }, after: after.clone() });
                }
                Msg::RemoveSong { index } => {
                    self.apply_remove(index);
                    self.send(Msg::RemoveSong { index }.into());
                }
                Msg::MoveSong { from: a, to: b } => {
                    self.apply_move(a, b);
                    self.send(Msg::MoveSong { from: a, to: b }.into());
                }
                Msg::Identify(profile) => {
                    let (Some(p), Some((_, peer))) = (profile, from) else { break };
                    self.cx.host.toast(&format!("{} joined Music Together", p.name));
                    self.profiles.insert(peer.to_owned(), p);
                    self.update_status();
                }
                Msg::SyncProfile(_) => self.send(Msg::SyncProfile(Some(self.profiles.clone())).into()),
                Msg::Permission(_) => self.send(Msg::Permission(Some(self.permission)).into()),
                Msg::SyncQueue(_) => resync(self),
                Msg::SyncProgress(Some(p)) => self.apply_progress(&p, logic::host_level(self.permission, guest)),
                Msg::SyncProgress(None) | Msg::ConnectionClosed => {}
            }
            if !after.is_empty() {
                let mut first = after.remove(0);
                first.after = after;
                next = Some(first);
            }
        }
    }

    // ---------------------------------------------------------------- guest

    /// index.ts `onJoin` listener for the host's messages.
    async fn guest_event(&mut self, event: Event) {
        let Event { msg, after } = event;
        match msg {
            Msg::ClearQueue => {
                self.shared.clear();
                self.schedule_reconcile();
            }
            Msg::SetIndex { index } => self.jump_if_needed(index),
            Msg::AddSongs { video_list, index } => {
                let me = self.peer.id.clone();
                let list: Vec<VideoData> = video_list
                    .into_iter()
                    .map(|v| VideoData { owner_id: v.owner_id.or_else(|| Some(me.clone())), ..v })
                    .collect();
                self.apply_add(&list, index);
                if let Some(Event { msg: Msg::SetIndex { index }, .. }) = after.first() {
                    self.pending_index = Some(*index);
                }
            }
            Msg::RemoveSong { index } => self.apply_remove(index),
            Msg::MoveSong { from, to } => self.apply_move(from, to),
            Msg::SyncQueue(Some(list)) => {
                self.shared = list;
                self.schedule_reconcile();
            }
            Msg::SyncProfile(Some(profiles)) => {
                self.profiles.extend(profiles);
                self.update_status();
            }
            Msg::SyncProgress(Some(p)) => self.apply_progress(&p, 3),
            Msg::Permission(Some(p)) => {
                self.permission = p;
                self.cx.host.toast(&format!("Music Together permission changed to \"{}\"", p.label()));
                self.update_status();
            }
            Msg::Identify(_)
            | Msg::SyncQueue(None)
            | Msg::SyncProfile(None)
            | Msg::SyncProgress(None)
            | Msg::Permission(None)
            | Msg::ConnectionClosed => {}
        }
    }

    /// The guest's own edit, sent the way Pear's queue injection reports it.
    fn send_user_edit(&mut self, edit: UserEdit) {
        let me = self.peer.id.clone();
        let vd = |ids: Vec<String>| {
            ids.into_iter().map(|id| VideoData { video_id: id, owner_id: Some(me.clone()) }).collect::<Vec<_>>()
        };
        match edit {
            UserEdit::Add { ids, index } => self.send(Msg::AddSongs { video_list: vd(ids), index }.into()),
            UserEdit::Remove { index, count } => {
                for _ in 0..count {
                    self.send(Msg::RemoveSong { index }.into());
                }
            }
            UserEdit::Move { from, to } => self.send(Msg::MoveSong { from, to }.into()),
            UserEdit::Clear => self.send(Msg::ClearQueue.into()),
            UserEdit::Replace { ids } => {
                let index = self.cx.hub.read(|s| s.queue_index).unwrap_or(0);
                self.send(Msg::ClearQueue.into());
                self.send(Event {
                    msg: Msg::AddSongs { video_list: vd(ids), index: None },
                    after: vec![Msg::SetIndex { index }.into()],
                });
            }
        }
    }

    // ---------------------------------------------------------------- local player

    fn on_player(&mut self, e: PlayerEvent) {
        let ours = Instant::now() < self.ignore_until;
        match e {
            // Read back after our own echoes have passed; an edit made meanwhile still shows.
            PlayerEvent::QueueChanged => self.observe_due = Some(Instant::now() + SETTLE),
            PlayerEvent::TrackEnded(_) => self.natural_advance = true,
            PlayerEvent::TrackChanged(_) => {
                self.last_track_change = Instant::now();
                let natural = std::mem::take(&mut self.natural_advance);
                if !self.host && !ours && !natural {
                    // The guest picked another track: Pear sends SET_INDEX as SYNC_PROGRESS { index }.
                    let snap = self.cx.hub.snapshot();
                    if local_ids(&snap) == ids(&self.shared)
                        && let Some(i) = snap.queue_index
                    {
                        self.guest_progress(Progress { index: Some(i as i64), ..Default::default() });
                    }
                }
            }
            PlayerEvent::StatusChanged(st) if !self.host && !ours && self.permission == Permission::All => {
                let state = match st {
                    PlaybackStatus::Playing => STATE_PLAYING,
                    PlaybackStatus::Paused => STATE_PAUSED,
                    PlaybackStatus::Stopped => return,
                };
                self.guest_progress(Progress { state: Some(state), ..Default::default() });
            }
            PlayerEvent::Seeked(pos)
                if !self.host
                    && !ours
                    && self.permission == Permission::All
                    && self.last_track_change.elapsed() > Duration::from_millis(1500) =>
            {
                let snap = self.cx.hub.snapshot();
                self.guest_progress(Progress { progress: Some(pos), state: Some(player_state(&snap)), index: None });
            }
            _ => {}
        }
    }

    /// index.ts guest `queueListener` for `SYNC_PROGRESS`: host-only sessions get a resync request.
    fn guest_progress(&mut self, p: Progress) {
        if self.permission == Permission::HostOnly {
            self.send(Msg::SyncQueue(None).into());
        } else {
            self.send(Msg::SyncProgress(Some(p)).into());
        }
    }

    async fn on_tick(&mut self) {
        let now = Instant::now();
        if self.reconcile_due.is_some_and(|d| now >= d) {
            self.reconcile_due = None;
            self.reconcile().await;
        }
        if self.observe_due.is_some_and(|d| now >= d) && self.reconcile_due.is_none() && now >= self.ignore_until {
            self.observe_due = None;
            self.observe_local();
        }
    }

    /// Reads back a local queue edit: the host publishes it, a guest asks the host for it.
    fn observe_local(&mut self) {
        let local = self.cx.hub.read(local_ids);
        if self.last_local.as_ref() == Some(&local) {
            return;
        }
        self.last_local = Some(local.clone());
        let shared = ids(&self.shared);
        if local == shared {
            return;
        }
        if self.host {
            // Keep each entry's owner by matching ids in order; new ones are the host's.
            let mut pool: Vec<Option<VideoData>> = self.shared.drain(..).map(Some).collect();
            let me = self.peer.id.clone();
            self.shared = local
                .into_iter()
                .map(|id| {
                    let found =
                        pool.iter_mut().find(|v| v.as_ref().is_some_and(|v| v.video_id == id)).and_then(Option::take);
                    found.unwrap_or(VideoData { video_id: id, owner_id: Some(me.clone()) })
                })
                .collect();
            self.send(Msg::SyncQueue(Some(self.shared.clone())).into());
        } else if let Some(edit) = logic::user_edit(&shared, &local) {
            self.send_user_edit(edit);
        }
    }

    async fn tracks(&mut self, ids: &[String]) -> Vec<Track> {
        let missing: Vec<String> = ids
            .iter()
            .filter(|id| !self.cache.contains_key(*id))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let fetched = join_all(missing.iter().map(|id| self.cx.host.track(id))).await;
        for (id, r) in missing.into_iter().zip(fetched) {
            let t = r.unwrap_or_else(|_| Track::new(id.clone(), id.clone()));
            self.cache.insert(id, t);
        }
        ids.iter().map(|id| self.cache.get(id).cloned().unwrap_or_else(|| Track::new(id.clone(), id.clone()))).collect()
    }

    /// Brings the local queue in line with `shared`.
    async fn reconcile(&mut self) {
        let snap = self.cx.hub.snapshot();
        let target = ids(&self.shared);
        let ops = logic::reconcile(&local_ids(&snap), snap.queue_index, &target, self.pending_index);
        for op in ops {
            let cmd = match op {
                QueueOp::Remove(i) => Command::RemoveFromQueue(i),
                QueueOp::Append(ids) => Command::Enqueue(self.tracks(&ids).await),
                QueueOp::Move { from, to } => Command::MoveInQueue { from, to },
                QueueOp::Replace { ids, start } => {
                    self.pending_index = None;
                    Command::PlayTracks { tracks: self.tracks(&ids).await, start, source: QueueSource::None }
                }
                QueueOp::Clear => Command::ClearQueue,
            };
            self.command(cmd);
        }
        if let Some(i) = self.pending_index.take() {
            let cur = self.cx.hub.read(|s| s.track.as_ref().map(|t| t.id.to_string()));
            if self.shared.get(i).is_some_and(|v| Some(&v.video_id) != cur.as_ref()) {
                self.command(Command::JumpTo(i));
            }
        }
        self.last_local = Some(target);
    }
}
