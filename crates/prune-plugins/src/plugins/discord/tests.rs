//! The Discord plugin against a fake Discord: a Unix socket in a temp dir speaking the IPC
//! protocol, plus a live smoke test when a real Discord is running.

use super::*;
use crate::plugins::util::testing::{MockHost, cx};
use ipc::{OP_CLOSE, OP_FRAME, OP_HANDSHAKE, read_frame, write_frame};
use prune_core::{ArtistRef, Hub, PlaybackStatus, PositionClock, Track};
use serde_json::json;
use std::sync::Arc;
use tokio::net::{UnixListener, UnixStream};

fn playing_hub() -> Hub {
    let hub = Hub::new();
    let mut t = Track::new("dQw4w9WgXcQ", "Never Gonna Give You Up");
    t.artists = vec![ArtistRef { id: Some("UCuAXFkgsw1L7xaCfnd5JJOw".into()), name: "Rick Astley".into() }];
    t.duration = Some(213.0);
    hub.update(|s| {
        s.track = Some(Arc::new(t));
        s.status = PlaybackStatus::Playing;
        s.clock = PositionClock::new(42.0, 1.0);
    });
    hub
}

async fn accept_handshake(l: &UnixListener) -> UnixStream {
    let (mut s, _) = tokio::time::timeout(Duration::from_secs(15), l.accept()).await.expect("plugin connects").unwrap();
    let (op, v) = read_frame(&mut s).await.unwrap();
    assert_eq!(op, OP_HANDSHAKE);
    assert_eq!(v, json!({ "v": 1, "client_id": CLIENT_ID }));
    write_frame(
        &mut s,
        OP_FRAME,
        &json!({ "cmd": "DISPATCH", "evt": "READY", "data": { "v": 1, "user": { "username": "tester" } } }),
    )
    .await
    .unwrap();
    s
}

async fn next_activity(s: &mut UnixStream) -> Value {
    let (op, v) = tokio::time::timeout(Duration::from_secs(20), read_frame(s)).await.expect("activity frame").unwrap();
    assert_eq!(op, OP_FRAME);
    assert_eq!(v["cmd"], "SET_ACTIVITY");
    assert!(v["nonce"].as_str().is_some_and(|n| !n.is_empty()));
    assert_eq!(v["args"]["pid"], std::process::id());
    // Acknowledge like Discord does.
    // (The plugin may already have hung up after its last update when stopping.)
    let _ = write_frame(
        s,
        OP_FRAME,
        &json!({ "cmd": "SET_ACTIVITY", "evt": null, "nonce": v["nonce"], "data": v["args"]["activity"] }),
    )
    .await;
    v["args"]["activity"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fake_discord_handshake_activity_and_reconnect() {
    let dir = std::env::temp_dir().join(format!("prune-discord-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let sock = dir.join("discord-ipc-0");
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).unwrap();

    let hub = playing_hub();
    let host = MockHost::new();
    let mut plugin = Discord::with_endpoints(ipc::endpoints_in(std::slice::from_ref(&dir)));
    let pcx = cx(&hub, host, "discord", plugin.settings());
    plugin.start(pcx.clone()).unwrap();

    // Handshake, then the current track straight away.
    let mut s = accept_handshake(&listener).await;
    let a = next_activity(&mut s).await;
    assert_eq!(a["type"], 2);
    assert_eq!(a["details"], "Never Gonna Give You Up");
    assert_eq!(a["state"], "Rick Astley");
    assert_eq!(a["buttons"][0]["url"], "https://music.youtube.com/watch?v=dQw4w9WgXcQ");
    let (start, end) = (a["timestamps"]["start"].as_i64().unwrap(), a["timestamps"]["end"].as_i64().unwrap());
    assert!((end - start - 213).abs() <= 1);
    let expected_start = unix_now() - 42.0;
    assert!((start as f64 - expected_start).abs() < 3.0);
    for _ in 0..50 {
        if pcx.settings.str("status") == "Connected as tester" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(pcx.settings.str("status"), "Connected as tester");

    // Pause: an immediate update without timestamps.
    hub.update(|s| {
        s.status = PlaybackStatus::Paused;
        s.clock = PositionClock::new(50.0, 0.0);
    });
    hub.publish(PlayerEvent::StatusChanged(PlaybackStatus::Paused));
    let a = next_activity(&mut s).await;
    assert!(a.get("timestamps").is_none());
    assert_eq!(a["assets"]["large_text"], "\u{23F8}\u{FE0E}");

    // Discord goes away: the plugin reconnects after its backoff and re-sends.
    drop(s);
    let mut s = accept_handshake(&listener).await;
    let a = next_activity(&mut s).await;
    assert_eq!(a["details"], "Never Gonna Give You Up");

    // Settings changes re-send with the new options.
    pcx.settings.set("hideGitHubButton", json!(true));
    pcx.settings.set("playOnYouTubeMusic", json!(false));
    plugin.settings_changed(pcx.clone());
    let a = next_activity(&mut s).await;
    assert!(a.get("buttons").is_none());

    // The "Clear activity" action.
    plugin.action("clearActivity", &pcx);
    assert_eq!(next_activity(&mut s).await, Value::Null);

    // Stopping clears the presence and closes the connection.
    plugin.stop();
    assert_eq!(next_activity(&mut s).await, Value::Null);
    let (op, _) = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut s)).await.unwrap().unwrap();
    assert_eq!(op, OP_CLOSE);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Talks to the real Discord client when one is running; skipped otherwise.
#[tokio::test]
async fn live_discord_smoke() {
    let endpoints: Vec<_> = ipc::default_endpoints().into_iter().filter(|p| p.exists()).collect();
    if endpoints.is_empty() {
        eprintln!("Discord isn't running; skipping the live IPC smoke test");
        return;
    }
    let mut conn = Connection::connect(&endpoints, CLIENT_ID).await.expect("handshake with Discord");
    let hub = playing_hub();
    let info = hub.read(NowPlaying::from_snapshot).unwrap();
    conn.set_activity(Some(activity::build_activity(&info, &Config::default(), unix_now()))).await.unwrap();
    let (op, v) = tokio::time::timeout(Duration::from_secs(5), conn.next_frame()).await.unwrap().unwrap();
    assert_eq!(op, OP_FRAME);
    assert_ne!(v["evt"], "ERROR", "Discord rejected the activity: {v}");
    conn.set_activity(None).await.unwrap();
    conn.close().await;
}

#[test]
fn the_status_says_what_discord_did_with_the_activity() {
    let shown = json!({ "cmd": "SET_ACTIVITY", "evt": null, "data": { "details": "Espresso" } });
    assert_eq!(activity_status("Connected as tester", &shown).unwrap(), "Connected as tester · Showing Espresso");
    let refused = json!({ "cmd": "SET_ACTIVITY", "evt": "ERROR", "data": { "code": 4000, "message": "bad image" } });
    assert_eq!(
        activity_status("Connected as tester", &refused).unwrap(),
        "Connected as tester · Discord refused the activity: bad image"
    );
    let cleared = json!({ "cmd": "SET_ACTIVITY", "evt": null, "data": null });
    assert_eq!(activity_status("Connected as tester", &cleared).unwrap(), "Connected as tester");
    assert_eq!(activity_status("Connected as tester", &json!({ "cmd": "DISPATCH" })), None);
}
