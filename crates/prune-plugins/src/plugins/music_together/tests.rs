//! End-to-end: a fake PeerJS signalling server, two Prune players and a host and a guest
//! session talking over a real WebRTC data channel.

use super::session::{self, Role};
use super::signal::Server;
use super::*;
use crate::plugins::util::testing::{MockHost, cx};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use prune_core::{Command, Hub, PlaybackStatus, PlayerEvent, PositionClock, Track};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

type Clients = Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>;

/// A minimal peerjs-server: `/peerjs/id` and the relaying WebSocket.
async fn fake_peerjs() -> String {
    let clients: Clients = Arc::default();
    let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let app = axum::Router::new()
        .route(
            "/peerjs/id",
            get(move || {
                let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                async move { format!("peer-{n}-0000-4000-8000-000000000000") }
            }),
        )
        .route("/peerjs", get(ws_handler))
        .with_state(clients);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/")
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(q): Query<HashMap<String, String>>,
    State(clients): State<Clients>,
) -> axum::response::Response {
    let id = q.get("id").cloned().unwrap_or_default();
    ws.on_upgrade(move |socket| client(socket, id, clients))
}

async fn client(socket: WebSocket, id: String, clients: Clients) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    clients.lock().insert(id.clone(), tx.clone());
    let _ = tx.send(json!({"type": "OPEN"}).to_string());
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if sink.send(Message::Text(m.into())).await.is_err() {
                break;
            }
        }
    });
    while let Some(Ok(Message::Text(t))) = stream.next().await {
        let Ok(mut v) = serde_json::from_str::<Value>(&t) else { continue };
        if v["type"] == "HEARTBEAT" {
            continue;
        }
        let Some(dst) = v["dst"].as_str().map(str::to_owned) else { continue };
        v["src"] = json!(id);
        let target = clients.lock().get(&dst).cloned();
        match target {
            Some(t) => {
                let _ = t.send(v.to_string());
            }
            None => {
                let _ = tx.send(json!({"type": "EXPIRE", "src": dst}).to_string());
            }
        }
    }
    clients.lock().remove(&id);
    for t in clients.lock().values() {
        let _ = t.send(json!({"type": "LEAVE", "src": id}).to_string());
    }
}

/// Just enough of prune-player to follow commands: queue, index, play/pause, seek.
fn fake_player(hub: Hub) {
    let rx = hub.command_receiver();
    std::thread::spawn(move || {
        while let Ok(c) = rx.recv() {
            let mut events = vec![];
            hub.update(|s| {
                let mut q: Vec<Arc<Track>> = s.queue.as_ref().clone();
                let mut idx = s.queue_index;
                let before = s.track.as_ref().map(|t| t.id.clone());
                match c {
                    Command::PlayTracks { tracks, start, .. } => {
                        q = tracks.into_iter().map(Arc::new).collect();
                        idx = Some(start);
                        s.status = PlaybackStatus::Playing;
                    }
                    Command::Enqueue(t) => q.extend(t.into_iter().map(Arc::new)),
                    Command::RemoveFromQueue(i) if i < q.len() => {
                        q.remove(i);
                        idx = idx.map(|c| if i < c { c - 1 } else { c.min(q.len().saturating_sub(1)) });
                    }
                    Command::MoveInQueue { from, to } if from < q.len() && to < q.len() => {
                        let t = q.remove(from);
                        q.insert(to, t);
                        idx = idx.map(|c| {
                            if c == from {
                                to
                            } else if from < c && to >= c {
                                c - 1
                            } else if from > c && to <= c {
                                c + 1
                            } else {
                                c
                            }
                        });
                    }
                    Command::JumpTo(i) if i < q.len() => {
                        idx = Some(i);
                        s.clock = PositionClock::new(0.0, 1.0);
                    }
                    Command::ClearQueue => {
                        q.clear();
                        idx = None;
                    }
                    Command::Play => s.status = PlaybackStatus::Playing,
                    Command::Pause => s.status = PlaybackStatus::Paused,
                    Command::Seek(t) => {
                        s.clock = PositionClock::new(t, 0.0);
                        events.push(PlayerEvent::Seeked(t));
                    }
                    _ => {}
                }
                s.queue_len = q.len();
                s.track = idx.and_then(|i| q.get(i).cloned());
                s.queue_index = idx;
                s.queue = Arc::new(q);
                s.clock.rate = if s.status == PlaybackStatus::Playing { 1.0 } else { 0.0 };
                events.push(PlayerEvent::QueueChanged);
                events.push(PlayerEvent::StatusChanged(s.status));
                if s.track.as_ref().map(|t| t.id.clone()) != before {
                    events.push(PlayerEvent::TrackChanged(s.track.clone()));
                }
            });
            for e in events {
                hub.publish(e);
            }
        }
    });
}

fn queue_ids(hub: &Hub) -> Vec<String> {
    hub.read(|s| s.queue.iter().map(|t| t.id.to_string()).collect())
}

async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_and_guest_sync_over_webrtc() {
    let url = fake_peerjs().await;
    let server = Server::parse(&url).unwrap();

    let host_hub = Hub::new();
    fake_player(host_hub.clone());
    host_hub.send(Command::PlayTracks {
        tracks: ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"].iter().map(|i| Track::new(*i, *i)).collect(),
        start: 1,
        source: prune_core::QueueSource::None,
    });
    wait_for("host queue", || queue_ids(&host_hub).len() == 3).await;

    let host_cx = cx(&host_hub, MockHost::new(), "music-together", MusicTogether::default().settings());
    host_cx.settings.set("name", json!("Hosty"));
    let (host_ctl, host_rx) = mpsc::unbounded_channel();
    let host_stop = Shutdown::new();
    tokio::spawn(session::run(host_cx.clone(), Role::Host, server.clone(), host_rx, host_stop.clone()));
    wait_for("host session id", || !host_cx.settings.str("session_id").is_empty()).await;
    let host_id = host_cx.settings.str("session_id");

    let guest_hub = Hub::new();
    fake_player(guest_hub.clone());
    let guest_cx = cx(&guest_hub, MockHost::new(), "music-together", MusicTogether::default().settings());
    let (_guest_ctl, guest_rx) = mpsc::unbounded_channel();
    let guest_stop = Shutdown::new();
    tokio::spawn(session::run(
        guest_cx.clone(),
        Role::Guest(host_id.clone()),
        server.clone(),
        guest_rx,
        guest_stop.clone(),
    ));

    // The guest gets the host's queue, index and play state.
    wait_for("guest queue", || queue_ids(&guest_hub) == queue_ids(&host_hub)).await;
    wait_for("guest index", || guest_hub.read(|s| s.queue_index) == Some(1) && guest_hub.read(|s| s.is_playing()))
        .await;
    wait_for("host sees guest", || host_cx.settings.str("status").contains("Guest ")).await;
    assert!(guest_cx.settings.str("status").contains("Hosty"), "{}", guest_cx.settings.str("status"));

    // The host pauses: the guest follows within the 1 s SYNC_PROGRESS.
    host_hub.send(Command::Pause);
    wait_for("guest paused", || !guest_hub.read(|s| s.is_playing())).await;

    // A guest adds a song ("playlist" permission): it lands in the host's queue, then back.
    guest_hub.send(Command::Enqueue(vec![Track::new("ddddddddddd", "d")]));
    wait_for("host got guest's song", || queue_ids(&host_hub).last().map(String::as_str) == Some("ddddddddddd")).await;

    // The host removes one: the guest follows.
    host_hub.send(Command::RemoveFromQueue(0));
    wait_for("guest follows removal", || queue_ids(&guest_hub) == vec!["bbbbbbbbbbb", "ccccccccccc", "ddddddddddd"])
        .await;

    // Host-only: the guest's additions are reverted by the host's SYNC_QUEUE.
    let _ = host_ctl.send(session::Ctl::Permission(Permission::HostOnly));
    wait_for("guest learns permission", || guest_cx.settings.str("status").contains("Only the host")).await;
    guest_hub.send(Command::Enqueue(vec![Track::new("eeeeeeeeeee", "e")]));
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(queue_ids(&host_hub), vec!["bbbbbbbbbbb", "ccccccccccc", "ddddddddddd"]);
    wait_for("guest reverted", || queue_ids(&guest_hub) == queue_ids(&host_hub)).await;

    // The guest leaves; the host notices.
    guest_stop.trigger();
    wait_for("host sees guest leave", || host_cx.settings.str("status").contains("No connected users")).await;
    host_stop.trigger();
}

/// Interop with Pear's own stack: peerjs 1.5.5 over libwebrtc (`interop/music-together/pear-peer.mjs`,
/// playing Pear's message flow). Needs node and `npm install peerjs@1.5.5 @roamhq/wrtc` in
/// `$PRUNE_PEARJS_DIR`. `PRUNE_MT_SERVER=https://0.peerjs.com/` uses PeerJS's cloud like Pear.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs node + peerjs + @roamhq/wrtc (PRUNE_PEARJS_DIR)"]
async fn interop_with_peerjs_pear_peer() {
    use std::io::BufRead;
    let dir = std::path::PathBuf::from(std::env::var("PRUNE_PEARJS_DIR").expect("PRUNE_PEARJS_DIR"));
    let script = dir.join("pear-peer.mjs");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/interop/music-together/pear-peer.mjs"), &script).unwrap();
    let url = match std::env::var("PRUNE_MT_SERVER") {
        Ok(u) => u,
        Err(_) => fake_peerjs().await,
    };
    let server = Server::parse(&url).unwrap();
    let spawn_node = |args: &[&str]| {
        let mut child = std::process::Command::new("node")
            .arg(&script)
            .args(args)
            .current_dir(&dir)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                eprintln!("[pear] {line}");
                let _ = tx.send(line);
            }
        });
        (child, rx)
    };
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let pump = |rx: std::sync::mpsc::Receiver<String>, seen: Arc<Mutex<Vec<String>>>| {
        std::thread::spawn(move || {
            for l in rx {
                seen.lock().push(l);
            }
        });
    };

    // 1. Prune hosts, Pear joins.
    let host_hub = Hub::new();
    fake_player(host_hub.clone());
    host_hub.send(Command::PlayTracks {
        tracks: ["prune000000", "prune111111"].iter().map(|i| Track::new(*i, *i)).collect(),
        start: 0,
        source: prune_core::QueueSource::None,
    });
    let host_cx = cx(&host_hub, MockHost::new(), "music-together", MusicTogether::default().settings());
    let host_stop = Shutdown::new();
    let (_c, rx) = mpsc::unbounded_channel();
    tokio::spawn(session::run(host_cx.clone(), Role::Host, server.clone(), rx, host_stop.clone()));
    wait_for("host id", || !host_cx.settings.str("session_id").is_empty()).await;
    let (mut pear_guest, lines) = spawn_node(&["guest", &url, &host_cx.settings.str("session_id")]);
    pump(lines, seen.clone());
    wait_for("Pear guest got the queue", || {
        seen.lock().iter().any(|l| l.contains("SYNC_QUEUE") && l.contains("prune111111"))
    })
    .await;
    wait_for("Pear guest got progress", || {
        seen.lock().iter().any(|l| l.contains("SYNC_PROGRESS") && l.contains("\"state\":1"))
    })
    .await;
    wait_for("Pear guest's song reached Prune", || queue_ids(&host_hub).contains(&"pearguest00".to_owned())).await;
    wait_for("host lists the Pear user", || host_cx.settings.str("status").contains("Pear User")).await;
    let _ = pear_guest.kill();
    host_stop.trigger();

    // 2. Pear hosts, Prune joins.
    let (mut pear_host, lines) = spawn_node(&["host", &url]);
    let id = lines.recv_timeout(Duration::from_secs(30)).unwrap().strip_prefix("ID ").unwrap().to_owned();
    pump(lines, seen.clone());
    let guest_hub = Hub::new();
    fake_player(guest_hub.clone());
    let guest_cx = cx(&guest_hub, MockHost::new(), "music-together", MusicTogether::default().settings());
    let guest_stop = Shutdown::new();
    let (_c, rx) = mpsc::unbounded_channel();
    tokio::spawn(session::run(guest_cx.clone(), Role::Guest(id), server.clone(), rx, guest_stop.clone()));
    wait_for("Prune guest has Pear's queue", || queue_ids(&guest_hub) == vec!["pear0000000", "pear1111111"]).await;
    wait_for("Prune guest follows Pear's index/seek", || {
        guest_hub.read(|s| s.queue_index == Some(1) && s.clock.now() > 25.0)
    })
    .await;
    guest_hub.send(Command::Enqueue(vec![Track::new("pruneguest0", "x")]));
    wait_for("Pear host got Prune's ADD_SONGS", || {
        seen.lock().iter().any(|l| l.contains("ADD_SONGS") && l.contains("pruneguest0"))
    })
    .await;
    assert!(seen.lock().iter().any(|l| l.contains("IDENTIFY")));
    guest_stop.trigger();
    let _ = pear_host.kill();
}
