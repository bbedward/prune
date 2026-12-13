//! MPRIS end to end over a real session bus: a fake player behind a Hub, the session under
//! test, and a zbus client acting as an MPRIS client. Skipped without `DBUS_SESSION_BUS_ADDRESS`
//! (run it under `dbus-run-session -- cargo test`).
#![cfg(target_os = "linux")]

use prune_core::{ArtistRef, Command, Hub, PlaybackStatus, PlayerEvent, PositionClock, RepeatMode, Thumbnail, Track};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, MessageIterator, fdo::PropertiesProxy};
use zbus::names::InterfaceName;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

/// Serves one JPEG and counts requests.
fn art_server() -> (String, Arc<AtomicUsize>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/cover.jpg", l.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            std::thread::sleep(Duration::from_millis(300)); // a slow CDN
            let body = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F'];
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(&body);
        }
    });
    (url, hits)
}

/// Applies commands like prune-player would and records them.
fn fake_player(hub: Hub, log: crossbeam_channel::Sender<Command>) {
    let rx = hub.command_receiver();
    while let Ok(cmd) = rx.recv() {
        let _ = log.send(cmd.clone());
        let snap = hub.snapshot();
        let pos = snap.clock.now();
        match cmd {
            Command::PlayPause | Command::Play | Command::Pause => {
                let playing = match cmd {
                    Command::Play => true,
                    Command::Pause => false,
                    _ => !snap.is_playing(),
                };
                hub.update(|s| {
                    s.status = if playing { PlaybackStatus::Playing } else { PlaybackStatus::Paused };
                    s.clock = PositionClock::new(pos, if playing { s.rate as f64 } else { 0.0 });
                });
                hub.publish(PlayerEvent::StatusChanged(hub.read(|s| s.status)));
            }
            Command::Seek(t) | Command::SeekBy(t) => {
                let to = if matches!(cmd, Command::SeekBy(_)) { pos + t } else { t };
                hub.update(|s| s.clock = PositionClock::new(to, s.clock.rate));
                hub.publish(PlayerEvent::Seeked(to));
            }
            Command::SetVolume(v) => {
                hub.update(|s| s.volume = v);
                hub.publish(PlayerEvent::VolumeChanged { volume: v, muted: false });
            }
            Command::SetRepeat(m) => {
                hub.update(|s| s.repeat = m);
                hub.publish(PlayerEvent::RepeatChanged(m));
            }
            Command::SetRate(r) => {
                hub.update(|s| s.rate = r);
                hub.publish(PlayerEvent::RateChanged(r));
            }
            _ => {}
        }
    }
}

#[derive(Debug)]
enum Signal {
    Seeked(i64),
    Changed(HashMap<String, OwnedValue>),
}

fn signals(conn: &Connection, name: &str) -> crossbeam_channel::Receiver<Signal> {
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).path(PATH).unwrap().build();
    let iter = MessageIterator::for_match_rule(rule, conn, None).unwrap();
    let _ = name;
    let (tx, rx) = crossbeam_channel::unbounded();
    std::thread::spawn(move || {
        for msg in iter {
            let Ok(msg) = msg else { continue };
            let h = msg.header();
            let member = h.member().map(|m| m.to_string()).unwrap_or_default();
            let sig = match member.as_str() {
                "Seeked" => msg.body().deserialize::<i64>().ok().map(Signal::Seeked),
                "PropertiesChanged" => msg
                    .body()
                    .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                    .ok()
                    .filter(|(iface, _, _)| iface == PLAYER)
                    .map(|(_, c, _)| Signal::Changed(c)),
                _ => None,
            };
            if let Some(s) = sig {
                let _ = tx.send(s);
            }
        }
    });
    rx
}

fn drain(rx: &crossbeam_channel::Receiver<Signal>, wait: Duration) -> Vec<Signal> {
    let end = Instant::now() + wait;
    let mut v = Vec::new();
    while let Ok(s) = rx.recv_deadline(end) {
        v.push(s);
    }
    v
}

#[test]
fn mpris_end_to_end() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        eprintln!("no session bus; skipping");
        return;
    }
    let (art_url, art_hits) = art_server();
    let mut t = Track::new("Weird-Fish_", "Weird Fishes / Arpeggi");
    t.artists = vec![ArtistRef { id: None, name: "Radiohead".into() }];
    t.duration = Some(318.0);
    t.thumbnails = vec![Thumbnail { url: art_url.clone(), width: 544, height: 544 }];
    let t = Arc::new(t);

    let hub = Hub::new();
    hub.update(|s| {
        s.status = PlaybackStatus::Playing;
        s.track = Some(t.clone());
        s.clock = PositionClock::new(42.5, 1.0);
        s.volume = 1.0;
        s.rate = 1.0;
        s.can_next = true;
    });
    let (log_tx, log) = crossbeam_channel::unbounded();
    let h = hub.clone();
    std::thread::spawn(move || fake_player(h, log_tx));

    let entry = format!("prunetest{}", std::process::id());
    let cache = std::env::temp_dir().join(format!("{entry}-art"));
    let _ = std::fs::remove_dir_all(&cache);
    let opts = prune_session::SessionOptions {
        desktop_entry: entry.clone(),
        art_cache_dir: cache.clone(),
        ..Default::default()
    };
    let session = prune_session::start(hub.clone(), opts).expect("start");
    assert!(session.is_active());
    let name = format!("org.mpris.MediaPlayer2.{entry}");

    let conn = Connection::session().unwrap();
    let sig = signals(&conn, &name);
    let props =
        PropertiesProxy::builder(&conn).destination(name.as_str()).unwrap().path(PATH).unwrap().build().unwrap();
    let player = InterfaceName::from_static_str(PLAYER).unwrap();
    let get = |p: &str| -> OwnedValue { props.get(player.clone(), p).unwrap() };
    let get_i64 = |p: &str| -> i64 { i64::try_from(get(p)).unwrap() };
    let get_f64 = |p: &str| -> f64 { f64::try_from(get(p)).unwrap() };
    let get_str = |p: &str| -> String { String::try_from(get(p)).unwrap() };
    let call = |m: &str| {
        conn.call_method(Some(name.as_str()), PATH, Some(PLAYER), m, &()).unwrap();
    };
    let metadata = || -> HashMap<String, OwnedValue> { HashMap::try_from(get("Metadata")).unwrap() };

    // Root interface.
    let root = InterfaceName::from_static_str("org.mpris.MediaPlayer2").unwrap();
    assert_eq!(String::try_from(props.get(root.clone(), "Identity").unwrap()).unwrap(), "Prune");
    assert_eq!(String::try_from(props.get(root, "DesktopEntry").unwrap()).unwrap(), entry);

    // TrackChanged publishes metadata at once, with the https art URL.
    hub.publish(PlayerEvent::TrackChanged(Some(t.clone())));
    let first = drain(&sig, Duration::from_millis(150));
    let meta = first.iter().find_map(|s| match s {
        Signal::Changed(c) => c.get("Metadata").cloned(),
        _ => None,
    });
    let meta: HashMap<String, OwnedValue> = HashMap::try_from(meta.expect("Metadata in PropertiesChanged")).unwrap();
    assert_eq!(String::try_from(meta["mpris:artUrl"].try_clone().unwrap()).unwrap(), art_url);
    assert_eq!(String::try_from(meta["xesam:title"].try_clone().unwrap()).unwrap(), "Weird Fishes / Arpeggi");
    assert_eq!(Vec::<String>::try_from(meta["xesam:artist"].try_clone().unwrap()).unwrap(), vec!["Radiohead"]);
    assert_eq!(i64::try_from(meta["mpris:length"].try_clone().unwrap()).unwrap(), 318_000_000);
    let trackid = ObjectPath::try_from(meta["mpris:trackid"].try_clone().unwrap()).unwrap().to_string();
    assert_eq!(trackid, "/org/prune/track/Weird_2dFish_5f");

    // Delayed duplicate updates while the art download is in flight: still one download.
    hub.publish(PlayerEvent::TrackChanged(Some(t.clone())));
    hub.publish(PlayerEvent::TrackChanged(Some(t.clone())));
    let later = drain(&sig, Duration::from_millis(1200));
    let art_now = String::try_from(metadata()["mpris:artUrl"].try_clone().unwrap()).unwrap();
    assert!(art_now.starts_with("file://"), "art switched to the cached file: {art_now}");
    assert!(
        later.iter().any(|s| matches!(s, Signal::Changed(c) if c.contains_key("Metadata"))),
        "file:// art announced"
    );
    assert_eq!(art_hits.load(Ordering::SeqCst), 1, "one download per track");

    // Position is computed at Get time from the clock.
    let p1 = get_i64("Position");
    std::thread::sleep(Duration::from_millis(500));
    let p2 = get_i64("Position");
    let moved = p2 - p1;
    assert!((450_000..650_000).contains(&moved), "extrapolated {moved} µs over 500 ms");
    assert_eq!(get_str("PlaybackStatus"), "Playing");

    // Play/pause: status changes, Position freezes, and no Seeked.
    drain(&sig, Duration::from_millis(50));
    call("PlayPause");
    let got = drain(&sig, Duration::from_millis(400));
    assert!(got.iter().any(|s| matches!(s, Signal::Changed(c) if c.contains_key("PlaybackStatus"))));
    assert!(!got.iter().any(|s| matches!(s, Signal::Seeked(_))), "no Seeked on pause: {got:?}");
    assert_eq!(get_str("PlaybackStatus"), "Paused");
    let f1 = get_i64("Position");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(get_i64("Position"), f1, "frozen while paused");
    call("PlayPause");
    let got = drain(&sig, Duration::from_millis(400));
    assert!(!got.iter().any(|s| matches!(s, Signal::Seeked(_))), "no Seeked on play: {got:?}");

    // SetPosition keeps fractions; a stale track id is ignored.
    while log.try_recv().is_ok() {}
    let tid = ObjectPath::try_from(trackid.as_str()).unwrap();
    conn.call_method(Some(name.as_str()), PATH, Some(PLAYER), "SetPosition", &(tid, 100_250_000i64)).unwrap();
    let stale = ObjectPath::try_from("/org/prune/track/other").unwrap();
    conn.call_method(Some(name.as_str()), PATH, Some(PLAYER), "SetPosition", &(stale, 5_000_000i64)).unwrap();
    let got = drain(&sig, Duration::from_millis(300));
    assert_eq!(log.try_recv().ok(), Some(Command::Seek(100.25)));
    assert_eq!(log.try_recv().ok(), None, "stale SetPosition ignored");
    let seeked: Vec<i64> = got.iter().filter_map(|s| if let Signal::Seeked(p) = s { Some(*p) } else { None }).collect();
    assert_eq!(seeked, vec![100_250_000]);
    assert!((get_i64("Position") - 100_250_000).abs() < 400_000);

    // Seek(offset) is relative and fractional.
    conn.call_method(Some(name.as_str()), PATH, Some(PLAYER), "Seek", &(2_500_000i64,)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(log.try_recv().ok(), Some(Command::SeekBy(2.5)));

    // A track that starts late: Playing while it loads, the clock still. Clients count from the
    // start, so once the audio starts they hear a Seeked to where it really is.
    hub.update(|s| s.clock = PositionClock::new(0.0, 0.0));
    hub.publish(PlayerEvent::TrackChanged(Some(t.clone())));
    std::thread::sleep(Duration::from_millis(600));
    drain(&sig, Duration::from_millis(50));
    hub.update(|s| s.clock = PositionClock::new(0.0, 1.0));
    hub.publish(PlayerEvent::StatusChanged(PlaybackStatus::Playing));
    let got = drain(&sig, Duration::from_millis(300));
    let seeked: Vec<i64> = got.iter().filter_map(|s| if let Signal::Seeked(p) = s { Some(*p) } else { None }).collect();
    assert!(matches!(seeked[..], [p] if p < 100_000), "one Seeked to the start: {got:?}");
    // In step from there: nothing more.
    std::thread::sleep(Duration::from_millis(300));
    hub.publish(PlayerEvent::Tick(hub.read(|s| s.clock)));
    let got = drain(&sig, Duration::from_millis(200));
    assert!(!got.iter().any(|s| matches!(s, Signal::Seeked(_))), "no Seeked while in step: {got:?}");

    // Volume round-trips exactly (pear-desktop#4672), right away and after the player confirms.
    props.set(player.clone(), "Volume", Value::from(0.39f64)).unwrap();
    assert_eq!(get_f64("Volume"), 0.39);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(hub.read(|s| s.volume), 0.39f32);
    assert_eq!(get_f64("Volume"), 0.39);

    // Writable LoopStatus and Rate.
    props.set(player.clone(), "LoopStatus", Value::from("Track")).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(hub.read(|s| s.repeat), RepeatMode::One);
    assert_eq!(get_str("LoopStatus"), "Track");
    props.set(player.clone(), "Rate", Value::from(1.5f64)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(get_f64("Rate"), 1.5);

    // OpenUri plays a YouTube link.
    while log.try_recv().is_ok() {}
    conn.call_method(
        Some(name.as_str()),
        PATH,
        Some(PLAYER),
        "OpenUri",
        &("https://music.youtube.com/watch?v=dQw4w9WgXcQ",),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    match log.try_recv() {
        Ok(Command::PlayTracks { tracks, start: 0, .. }) => assert_eq!(&*tracks[0].id, "dQw4w9WgXcQ"),
        other => panic!("OpenUri sent {other:?}"),
    }
    assert!(conn.call_method(Some(name.as_str()), PATH, Some(PLAYER), "OpenUri", &("https://example.com/",)).is_err());

    assert!(bool::try_from(get("CanSeek")).unwrap());
    assert!(bool::try_from(get("CanGoNext")).unwrap());
    assert_eq!(get_f64("MaximumRate"), prune_session::MAX_RATE);

    // Dropping the handle releases the bus name.
    drop(session);
    std::thread::sleep(Duration::from_millis(200));
    let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).unwrap();
    let owned = dbus.name_has_owner(name.as_str().try_into().unwrap()).unwrap();
    assert!(!owned, "bus name released on drop");
    let _ = std::fs::remove_dir_all(&cache);
}
