//! Linux: MPRIS 2.2 over the session bus with zbus (pure Rust).
//!
//! `Position` is computed from the snapshot's clock when a client asks, so it is as precise as
//! the audio output's heard-frame counter. `Seeked` is sent for
//! [`PlayerEvent::Seeked`](prune_core::PlayerEvent::Seeked), and when the audio starts or stalls
//! while Playing so that clients extrapolating from their last read would be more than 100 ms
//! off (pear-desktop#4768). Never on play/pause.

use crate::art::ArtCache;
use crate::logic::{self, Caps, ClientClock, Metadata, Pending, Prop};
use crate::pump::{self, Wake};
use crate::{SessionError, SessionHandle, SessionOptions};
use parking_lot::Mutex;
use prune_core::{Command, Hub, PlaybackStatus, PlayerEvent, RepeatMode};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use zbus::blocking::Connection;
use zbus::fdo;
use zbus::names::BusName;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const PATH: &str = "/org/mpris/MediaPlayer2";
const BUS_NAME: &str = "org.mpris.MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Default)]
struct Writes {
    volume: Pending<f64>,
    rate: Pending<f64>,
    shuffle: Pending<bool>,
    repeat: Pending<RepeatMode>,
}

struct Shared {
    hub: Hub,
    art: ArtCache,
    writes: Mutex<Writes>,
}

impl Shared {
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let snap = self.hub.snapshot();
        let local = snap.track.as_ref().and_then(|t| self.art.path(&t.id));
        metadata_map(Metadata::from_snapshot(&snap, local.as_deref()).as_ref())
    }

    fn volume(&self) -> f64 {
        let pending = self.writes.lock().volume.get(Instant::now());
        pending.unwrap_or_else(|| self.hub.read(logic::volume_to_mpris))
    }

    fn rate(&self) -> f64 {
        let pending = self.writes.lock().rate.get(Instant::now());
        pending.unwrap_or_else(|| self.hub.read(|s| logic::f32_to_f64(s.rate)))
    }

    fn shuffle(&self) -> bool {
        let pending = self.writes.lock().shuffle.get(Instant::now());
        pending.unwrap_or_else(|| self.hub.read(|s| s.shuffle))
    }

    fn loop_status(&self) -> &'static str {
        let pending = self.writes.lock().repeat.get(Instant::now());
        pending.unwrap_or_else(|| self.hub.read(|s| s.repeat)).mpris()
    }

    fn caps(&self) -> Caps {
        self.hub.read(Caps::of)
    }

    fn value(&self, p: Prop) -> OwnedValue {
        let caps = self.caps();
        let v: Value<'_> = match p {
            Prop::PlaybackStatus => self.hub.read(|s| s.status.mpris()).into(),
            Prop::LoopStatus => self.loop_status().into(),
            Prop::Rate => self.rate().into(),
            Prop::Shuffle => self.shuffle().into(),
            Prop::Metadata => return OwnedValue::try_from(Value::from(self.metadata())).expect("metadata has no fds"),
            Prop::Volume => self.volume().into(),
            Prop::CanGoNext => caps.can_go_next.into(),
            Prop::CanGoPrevious => caps.can_go_previous.into(),
            Prop::CanPlay => caps.can_play.into(),
            Prop::CanPause => caps.can_pause.into(),
            Prop::CanSeek => caps.can_seek.into(),
        };
        OwnedValue::try_from(v).expect("plain values have no fds")
    }
}

fn owned<'a>(v: impl Into<Value<'a>>) -> OwnedValue {
    OwnedValue::try_from(v.into()).expect("plain values have no fds")
}

fn metadata_map(m: Option<&Metadata>) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    let Some(m) = m else {
        map.insert("mpris:trackid".into(), owned(ObjectPath::from_static_str_unchecked(logic::NO_TRACK_PATH)));
        return map;
    };
    if let Ok(path) = ObjectPath::try_from(m.trackid.clone()) {
        map.insert("mpris:trackid".into(), owned(path));
    }
    if let Some(len) = m.length_us {
        map.insert("mpris:length".into(), owned(len));
    }
    if let Some(art) = &m.art_url {
        map.insert("mpris:artUrl".into(), owned(art.as_str()));
    }
    map.insert("xesam:title".into(), owned(m.title.as_str()));
    map.insert("xesam:artist".into(), owned(m.artists.clone()));
    if let Some(album) = &m.album {
        map.insert("xesam:album".into(), owned(album.as_str()));
    }
    map.insert("xesam:url".into(), owned(m.url.as_str()));
    map
}

struct Root {
    identity: String,
    desktop_entry: String,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}
    fn quit(&self) {}

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_quit(&self) -> bool {
        false
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn identity(&self) -> String {
        self.identity.clone()
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn desktop_entry(&self) -> String {
        self.desktop_entry.clone()
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_uri_schemes(&self) -> Vec<String> {
        vec!["https".into(), "http".into()]
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    shared: Arc<Shared>,
}

impl Player {
    fn send(&self, cmd: Command) {
        self.shared.hub.send(cmd);
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.send(Command::Next);
    }
    fn previous(&self) {
        self.send(Command::Previous);
    }
    fn pause(&self) {
        self.send(Command::Pause);
    }
    fn play_pause(&self) {
        self.send(Command::PlayPause);
    }
    fn stop(&self) {
        self.send(Command::Stop);
    }
    fn play(&self) {
        self.send(Command::Play);
    }
    /// Relative, µs; fractions of a second are kept.
    fn seek(&self, offset: i64) {
        if let Some(cmd) = self.shared.hub.read(|s| logic::seek_by_command(s, offset, Instant::now())) {
            self.send(cmd);
        }
    }
    /// Ignored when `track_id` is not the current track (spec).
    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        if let Some(cmd) = self.shared.hub.read(|s| logic::set_position_command(s, track_id.as_str(), position)) {
            self.send(cmd);
        }
    }
    fn open_uri(&self, uri: &str) -> fdo::Result<()> {
        let cmd = logic::open_uri_command(uri)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("not a YouTube link: {uri}")))?;
        self.send(cmd);
        Ok(())
    }

    #[zbus(property)]
    fn playback_status(&self) -> &'static str {
        self.shared.hub.read(|s| s.status.mpris())
    }
    #[zbus(property)]
    fn loop_status(&self) -> &'static str {
        self.shared.loop_status()
    }
    #[zbus(property)]
    fn set_loop_status(&mut self, status: String) -> fdo::Result<()> {
        let mode = logic::loop_status_to_repeat(&status).ok_or_else(|| fdo::Error::InvalidArgs(status.clone()))?;
        self.shared.writes.lock().repeat.set(mode, Instant::now());
        self.send(Command::SetRepeat(mode));
        Ok(())
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        self.shared.rate()
    }
    #[zbus(property)]
    fn set_rate(&mut self, rate: f64) {
        if let Some(cmd) = logic::rate_command(rate) {
            if let Command::SetRate(r) = cmd {
                self.shared.writes.lock().rate.set(logic::f32_to_f64(r), Instant::now());
            }
            self.send(cmd);
        }
    }
    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.shared.shuffle()
    }
    #[zbus(property)]
    fn set_shuffle(&mut self, shuffle: bool) {
        self.shared.writes.lock().shuffle.set(shuffle, Instant::now());
        self.send(Command::SetShuffle(shuffle));
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        self.shared.metadata()
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.shared.volume()
    }
    #[zbus(property)]
    fn set_volume(&mut self, volume: f64) {
        let muted = self.shared.hub.read(|s| s.muted);
        let cmds = logic::volume_commands(volume, muted);
        if !cmds.is_empty() {
            // Report exactly what was written until the player confirms it (pear-desktop#4672).
            self.shared.writes.lock().volume.set(volume.clamp(0.0, 1.0), Instant::now());
        }
        for c in cmds {
            self.send(c);
        }
    }
    /// Computed when asked from the audio clock; never cached, never sampled.
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.shared.hub.read(|s| logic::position_us(s, Instant::now()))
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn minimum_rate(&self) -> f64 {
        logic::MIN_RATE
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn maximum_rate(&self) -> f64 {
        logic::MAX_RATE
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.shared.caps().can_go_next
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.shared.caps().can_go_previous
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.shared.caps().can_play
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.shared.caps().can_pause
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.shared.caps().can_seek
    }
    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

fn dbus_err(e: zbus::Error) -> SessionError {
    SessionError::DBus(e.to_string())
}

fn connect(name: &str, root: Root, player: Player) -> Result<Connection, SessionError> {
    zbus::blocking::connection::Builder::session()
        .and_then(|b| b.name(name.to_owned()))
        .and_then(|b| b.serve_at(PATH, root))
        .and_then(|b| b.serve_at(PATH, player))
        .and_then(|b| b.build())
        .map_err(dbus_err)
}

pub(crate) fn start(hub: Hub, opts: SessionOptions) -> Result<SessionHandle, SessionError> {
    let events = hub.subscribe();
    let (art_tx, art_rx) = pump::art_channel();
    let art = ArtCache::new(opts.art_cache_dir.clone(), Box::new(move |id, path| drop(art_tx.send((id, path)))));
    let shared = Arc::new(Shared { hub: hub.clone(), art, writes: Mutex::new(Writes::default()) });
    if let Some(t) = hub.read(|s| s.track.clone()) {
        shared.art.request(&t);
    }

    let suffix = sanitize_bus_element(&opts.desktop_entry);
    let name = format!("{BUS_NAME}.{suffix}");
    let make = || {
        (
            Root { identity: opts.app_name.clone(), desktop_entry: opts.desktop_entry.clone() },
            Player { shared: shared.clone() },
        )
    };
    let (root, player) = make();
    let conn = match connect(&name, root, player) {
        Ok(c) => c,
        Err(first) => {
            // Another instance owns the name: the spec's per-instance suffix.
            let (root, player) = make();
            let fallback = format!("{name}.instance{}", std::process::id());
            connect(&fallback, root, player).map_err(|_| first)?
        }
    };

    let client = hub.read(|s| (ClientClock::read(s, Instant::now()), s.status));
    let mut emitter = Emitter { conn: conn.clone(), shared: shared.clone(), last: HashMap::new(), client };
    let pump = pump::spawn("prune-mpris", events, art_rx, move |wake| emitter.handle(wake))?;
    Ok(SessionHandle::new(move || {
        drop(pump);
        drop(conn);
    }))
}

/// Bus name elements: `[A-Za-z0-9_-]`, not starting with a digit.
fn sanitize_bus_element(s: &str) -> String {
    let mut out: String =
        s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

struct Emitter {
    conn: Connection,
    shared: Arc<Shared>,
    /// Last announced values, so unchanged flags are not re-sent.
    last: HashMap<Prop, OwnedValue>,
    /// Where clients think playback is, and the status they last saw.
    client: (ClientClock, PlaybackStatus),
}

impl Emitter {
    fn handle(&mut self, wake: Wake) {
        match wake {
            Wake::Event(ev) => self.event(ev),
            Wake::ArtReady(id, _) => {
                let current = self.shared.hub.read(|s| s.track.as_ref().is_some_and(|t| t.id == id));
                if current {
                    self.emit_props(&[Prop::Metadata]);
                }
            }
        }
    }

    fn event(&mut self, ev: PlayerEvent) {
        {
            let mut w = self.shared.writes.lock();
            match &ev {
                PlayerEvent::VolumeChanged { .. } => w.volume.clear(),
                PlayerEvent::RateChanged(_) => w.rate.clear(),
                PlayerEvent::ShuffleChanged(_) => w.shuffle.clear(),
                PlayerEvent::RepeatChanged(_) => w.repeat.clear(),
                _ => {}
            }
        }
        let r = logic::react(&ev);
        if r.new_track
            && let PlayerEvent::TrackChanged(Some(t)) = &ev
        {
            // A cached file is used at once; otherwise the https URL now and file:// later.
            self.shared.art.request(t);
        }
        if !r.props.is_empty() {
            self.emit_props(&r.props);
        }
        let now = Instant::now();
        let (snap_client, status, drifted) =
            self.shared.hub.read(|s| (ClientClock::read(s, now), s.status, self.client.0.drifted(s, now)));
        // Clients re-read Position on a new track, a status or rate change and a Seeked.
        let reread = r.new_track || status != self.client.1 || matches!(ev, PlayerEvent::RateChanged(_));
        let seeked = r.seeked.or_else(|| (!reread && drifted).then_some(snap_client.position));
        if reread || seeked.is_some() {
            self.client = (snap_client, status);
        }
        if let Some(pos) = seeked {
            let us = logic::secs_to_us(pos);
            if let Err(e) = self.conn.emit_signal(None::<BusName<'_>>, PATH, PLAYER_IFACE, "Seeked", &(us,)) {
                tracing::debug!(target: "prune_session", "Seeked: {e}");
            }
        }
    }

    fn emit_props(&mut self, props: &[Prop]) {
        let mut changed: HashMap<&str, OwnedValue> = HashMap::new();
        for &p in props {
            let v = self.shared.value(p);
            if self.last.get(&p) == Some(&v) {
                continue;
            }
            self.last.insert(p, v.try_clone().expect("plain values have no fds"));
            changed.insert(p.name(), v);
        }
        if changed.is_empty() {
            return;
        }
        let body = (PLAYER_IFACE, changed, Vec::<&str>::new());
        if let Err(e) = self.conn.emit_signal(
            None::<BusName<'_>>,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &body,
        ) {
            tracing::debug!(target: "prune_session", "PropertiesChanged: {e}");
        }
    }
}
