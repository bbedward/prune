//! The API server against a real `Hub`: every route, auth and the WebSocket, on a random port.

use super::*;
use crate::plugins::util::testing::{MockHost, cx};
use futures_util::{SinkExt, StreamExt};
use prune_core::{
    AlbumRef, ArtistRef, Command, LikeStatus, PlaybackStatus, PlayerEvent, PositionClock, RepeatMode, Thumbnail, Track,
};
use reqwest::StatusCode;
use serde_json::json;
use tokio_tungstenite::tungstenite::Message as WsMsg;

fn track(id: &str, title: &str, secs: f64) -> Track {
    let mut t = Track::new(id.to_owned(), title.to_owned());
    t.artists = vec![ArtistRef { id: Some("UCartist".into()), name: "Artist".into() }];
    t.album = Some(AlbumRef { id: "MPREb_x".into(), name: "Album".into() });
    t.duration = Some(secs);
    t.thumbnails =
        vec![Thumbnail { url: "https://lh3.googleusercontent.com/abc=w60-h60".into(), width: 60, height: 60 }];
    t.like = LikeStatus::Like;
    t.view_count = Some(1234);
    t
}

fn set_playing(hub: &Hub) {
    let q: Vec<Arc<prune_core::Track>> =
        vec![Arc::new(track("aaaaaaaaaaa", "First", 61.0)), Arc::new(track("bbbbbbbbbbb", "Second", 3725.0))];
    hub.update(|s| {
        s.track = Some(q[0].clone());
        s.status = PlaybackStatus::Playing;
        s.clock = PositionClock::new(12.25, 1.0);
        s.duration = Some(61.0);
        s.volume = 0.39;
        s.repeat = RepeatMode::All;
        s.shuffle = true;
        s.queue_index = Some(0);
        s.queue_len = 2;
        s.queue = Arc::new(q.clone());
    });
}

struct Fixture {
    hub: Hub,
    host: Arc<MockHost>,
    plugin: ApiServer,
    pcx: PluginCx,
    base: String,
    http: reqwest::Client,
    cmds: crossbeam_channel::Receiver<Command>,
}

impl Fixture {
    fn new(auth: &str) -> Self {
        let hub = Hub::new();
        let host = MockHost::new();
        let mut plugin = ApiServer::default();
        let pcx = cx(&hub, host.clone(), "api-server", plugin.settings());
        pcx.settings.set("port", json!(0));
        pcx.settings.set("authStrategy", json!(auth));
        plugin.start(pcx.clone()).unwrap();
        let base = format!("http://{}", plugin.local_addr().unwrap());
        let cmds = hub.command_receiver();
        Self { hub, host, plugin, pcx, base, http: reqwest::Client::new(), cmds }
    }

    fn url(&self, p: &str) -> String {
        format!("{}{p}", self.base)
    }

    fn drain(&self) -> Vec<Command> {
        std::iter::from_fn(|| self.cmds.try_recv().ok()).collect()
    }

    /// Request a token, approving it from the "settings page" once the notification shows up.
    async fn token(&mut self, id: &str) -> String {
        let req = self.http.post(self.url(&format!("/auth/{id}"))).send();
        let req = tokio::spawn(req);
        for _ in 0..200 {
            if !self.host.notes.lock().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(self.pcx.settings.str("pendingClient").contains(id));
        self.plugin.action("approve", &self.pcx);
        let res = req.await.unwrap().unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let v: Value = res.json().await.unwrap();
        v["accessToken"].as_str().unwrap().to_owned()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_flow_and_guard() {
    let mut f = Fixture::new(AUTH_AT_FIRST);
    // Default secret is generated: 64 hex chars (pear-desktop#4734).
    assert_eq!(f.pcx.settings.str("secret").len(), 64);

    let res = f.http.get(f.url("/api/v1/song")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(res.headers()["www-authenticate"].to_str().unwrap().starts_with("Bearer realm="));
    assert_eq!(res.text().await.unwrap(), "Unauthorized");

    let token = f.token("streamdeck").await;
    let (title, body, _) = f.host.notes.lock()[0].clone();
    assert!(title.contains("authorization"));
    assert!(body.contains("127.0.0.1") && body.contains("streamdeck"));
    assert_eq!(f.pcx.settings.value("authorizedClients"), json!(["streamdeck"]));

    let res = f.http.get(f.url("/api/v1/song")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    // A known client gets a new token without asking.
    let n = f.host.notes.lock().len();
    let res = f.http.post(f.url("/auth/streamdeck")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(f.host.notes.lock().len(), n);

    // Denied request → 403 with an empty body.
    let req = tokio::spawn(f.http.post(f.url("/auth/intruder")).send());
    while !f.pcx.settings.str("pendingClient").contains("intruder") {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f.plugin.action("deny", &f.pcx);
    let res = req.await.unwrap().unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(res.text().await.unwrap(), "");

    // A validly signed token for a client the user never allowed is still refused.
    let forged = jwt::sign("intruder", routes::now_secs(), &f.pcx.settings.str("secret"));
    let res = f.http.get(f.url("/api/v1/volume")).bearer_auth(&forged).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = f.http.get(f.url("/api/v1/volume")).bearer_auth("garbage").send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Revoking everyone invalidates the token.
    f.plugin.action("forgetClients", &f.pcx);
    let res = f.http.get(f.url("/api/v1/volume")).bearer_auth(&token).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    f.plugin.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_route() {
    let mut f = Fixture::new(AUTH_AT_FIRST);
    let token = f.token("tests").await;
    let get = |p: &str| f.http.get(f.url(p)).bearer_auth(&token).send();
    let send = |m: reqwest::Method, p: &str, body: Option<Value>| {
        let r = f.http.request(m, f.url(p)).bearer_auth(&token);
        match body {
            Some(b) => r.json(&b).send(),
            None => r.send(),
        }
    };
    use reqwest::Method as M;

    // Nothing playing.
    assert_eq!(get("/api/v1/song").await.unwrap().status(), StatusCode::NO_CONTENT);
    assert_eq!(get("/api/v1/song-info").await.unwrap().status(), StatusCode::NO_CONTENT);
    assert_eq!(get("/api/v1/like-state").await.unwrap().json::<Value>().await.unwrap(), json!({ "state": null }));
    assert_eq!(get("/api/v1/queue/next").await.unwrap().status(), StatusCode::NO_CONTENT);

    set_playing(&f.hub);
    let song: Value = get("/api/v1/song").await.unwrap().json().await.unwrap();
    assert_eq!(song["title"], "First");
    assert_eq!(song["artist"], "Artist");
    assert_eq!(song["album"], "Album");
    assert_eq!(song["videoId"], "aaaaaaaaaaa");
    assert_eq!(song["songDuration"], 61);
    assert_eq!(song["isPaused"], false);
    assert_eq!(song["views"], 1234);
    assert_eq!(song["mediaType"], "AUDIO");
    assert_eq!(song["url"], "https://music.youtube.com/watch?v=aaaaaaaaaaa");
    let elapsed = song["elapsedSeconds"].as_f64().unwrap();
    assert!(elapsed > 12.25 && elapsed < 14.0 && elapsed.fract() != 0.0, "sub-second elapsed: {elapsed}");
    assert!(song.get("image").is_none());
    assert_eq!(get("/api/v1/song-info").await.unwrap().json::<Value>().await.unwrap()["title"], "First");

    assert_eq!(get("/api/v1/like-state").await.unwrap().json::<Value>().await.unwrap(), json!({ "state": "LIKE" }));
    assert_eq!(get("/api/v1/shuffle").await.unwrap().json::<Value>().await.unwrap(), json!({ "state": true }));
    assert_eq!(get("/api/v1/repeat-mode").await.unwrap().json::<Value>().await.unwrap(), json!({ "mode": "ALL" }));
    assert_eq!(
        get("/api/v1/volume").await.unwrap().json::<Value>().await.unwrap(),
        json!({ "state": 39, "isMuted": false })
    );
    assert_eq!(get("/api/v1/fullscreen").await.unwrap().json::<Value>().await.unwrap(), json!({ "state": false }));

    let q: Value = get("/api/v1/queue").await.unwrap().json().await.unwrap();
    let items = q["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let r0 = &items[0]["playlistPanelVideoRenderer"];
    assert_eq!(r0["title"]["runs"][0]["text"], "First");
    assert_eq!(r0["selected"], true);
    assert_eq!(r0["videoId"], "aaaaaaaaaaa");
    assert_eq!(r0["lengthText"]["runs"][0]["text"], "1:01");
    assert_eq!(items[1]["playlistPanelVideoRenderer"]["selected"], false);
    assert_eq!(items[1]["playlistPanelVideoRenderer"]["lengthText"]["runs"][0]["text"], "1:02:05");
    assert_eq!(get("/api/v1/queue-info").await.unwrap().json::<Value>().await.unwrap(), q);
    let next: Value = get("/api/v1/queue/next").await.unwrap().json().await.unwrap();
    assert_eq!(next["title"], "Second");
    assert_eq!(next["videoId"], "bbbbbbbbbbb");
    assert_eq!(next["shortBylineText"]["runs"][0]["text"], "Artist");
    assert!(next["thumbnail"]["thumbnails"].is_array());
    f.drain();

    // Commands.
    let cases: Vec<(M, &str, Option<Value>, Vec<Command>)> = vec![
        (M::POST, "/api/v1/previous", None, vec![Command::Previous]),
        (M::POST, "/api/v1/next", None, vec![Command::Next]),
        (M::POST, "/api/v1/play", None, vec![Command::Play]),
        (M::POST, "/api/v1/pause", None, vec![Command::Pause]),
        (M::POST, "/api/v1/toggle-play", None, vec![Command::PlayPause]),
        (M::POST, "/api/v1/like", None, vec![Command::SetLike(LikeStatus::Like)]),
        (M::POST, "/api/v1/dislike", None, vec![Command::SetLike(LikeStatus::Dislike)]),
        (M::POST, "/api/v1/seek-to", Some(json!({ "seconds": 42.5 })), vec![Command::Seek(42.5)]),
        (M::POST, "/api/v1/go-back", Some(json!({ "seconds": 10 })), vec![Command::SeekBy(-10.0)]),
        (M::POST, "/api/v1/go-forward", Some(json!({ "seconds": 5 })), vec![Command::SeekBy(5.0)]),
        (M::POST, "/api/v1/shuffle", None, vec![Command::ToggleShuffle]),
        (
            M::POST,
            "/api/v1/switch-repeat",
            Some(json!({ "iteration": 2 })),
            vec![Command::CycleRepeat, Command::CycleRepeat],
        ),
        (M::POST, "/api/v1/switch-repeat", Some(json!({ "iteration": 3 })), vec![]),
        (M::POST, "/api/v1/volume", Some(json!({ "volume": 39 })), vec![Command::SetVolume(0.39)]),
        (M::POST, "/api/v1/volume", Some(json!({ "volume": 150 })), vec![Command::SetVolume(1.0)]),
        (M::POST, "/api/v1/fullscreen", Some(json!({ "state": true })), vec![]),
        (M::POST, "/api/v1/toggle-mute", None, vec![Command::ToggleMute]),
        (M::PATCH, "/api/v1/queue/1", Some(json!({ "toIndex": 0 })), vec![Command::MoveInQueue { from: 1, to: 0 }]),
        (M::DELETE, "/api/v1/queue/1", None, vec![Command::RemoveFromQueue(1)]),
        (M::PATCH, "/api/v1/queue", Some(json!({ "index": 1 })), vec![Command::JumpTo(1)]),
        (M::DELETE, "/api/v1/queue", None, vec![Command::ClearQueue]),
    ];
    for (m, p, body, want) in cases {
        let res = send(m.clone(), p, body).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT, "{m} {p}");
        assert_eq!(f.drain(), want, "{m} {p}");
    }

    // Volume round-trips through the player (pear-desktop#4672).
    send(M::POST, "/api/v1/volume", Some(json!({ "volume": 73 }))).await.unwrap();
    let Some(Command::SetVolume(v)) = f.drain().pop() else { panic!("no volume command") };
    f.hub.update(|s| s.volume = v);
    assert_eq!(get("/api/v1/volume").await.unwrap().json::<Value>().await.unwrap()["state"], 73);

    // Queue additions resolve the id through the catalog.
    let res = send(M::POST, "/api/v1/queue", Some(json!({ "videoId": "ccccccccccc" }))).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    match f.drain().as_slice() {
        [Command::Enqueue(t)] => assert_eq!(&*t[0].id, "ccccccccccc"),
        other => panic!("{other:?}"),
    }
    send(
        M::POST,
        "/api/v1/queue",
        Some(json!({ "videoId": "ddddddddddd", "insertPosition": "INSERT_AFTER_CURRENT_VIDEO" })),
    )
    .await
    .unwrap();
    assert!(matches!(f.drain().as_slice(), [Command::PlayNext(t)] if &*t[0].id == "ddddddddddd"));

    // Search passes the host's raw response through.
    *f.host.search_fn.lock() =
        Some(Arc::new(|q: &str| Ok(json!({ "contents": { "tabbedSearchResultsRenderer": { "q": q } } }))));
    let res: Value =
        send(M::POST, "/api/v1/search", Some(json!({ "query": "daft punk" }))).await.unwrap().json().await.unwrap();
    assert_eq!(res["contents"]["tabbedSearchResultsRenderer"]["q"], "daft punk");

    // Validation failures are 400s, as zod's.
    for (m, p, body) in [
        (M::POST, "/api/v1/seek-to", json!({ "seconds": "x" })),
        (M::POST, "/api/v1/volume", json!({})),
        (M::PATCH, "/api/v1/queue", json!({ "index": -1 })),
        (M::POST, "/api/v1/queue", json!({ "videoId": "x", "insertPosition": "SOMEWHERE" })),
    ] {
        let res = send(m.clone(), p, Some(body)).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{m} {p}");
        assert_eq!(res.json::<Value>().await.unwrap()["success"], false);
    }
    let res = send(M::DELETE, "/api/v1/queue/abc", None).await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(f.drain().is_empty());
    f.plugin.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_routes_cors_and_doc() {
    let mut f = Fixture::new(AUTH_NONE);
    // NONE: no token needed, and /auth hands one out without asking.
    let res = f.http.get(f.url("/api/v1/volume")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["access-control-allow-origin"], "*");
    assert_eq!(res.headers()["access-control-allow-private-network"], "true");
    let res = f.http.post(f.url("/auth/anyone")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(f.host.notes.lock().is_empty());

    let res = f
        .http
        .request(reqwest::Method::OPTIONS, f.url("/api/v1/song"))
        .header("Origin", "http://example.com")
        .header("Access-Control-Request-Method", "GET")
        .header("Access-Control-Request-Headers", "authorization")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(res.headers()["access-control-allow-methods"], "GET,HEAD,PUT,POST,DELETE,PATCH");
    assert_eq!(res.headers()["access-control-allow-headers"], "authorization");

    let doc: Value = f.http.get(f.url("/doc")).send().await.unwrap().json().await.unwrap();
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(doc["components"]["securitySchemes"]["bearerAuth"]["scheme"], "bearer");
    let paths = doc["paths"].as_object().unwrap();
    for p in ["/api/v1/song", "/api/v1/queue/{index}", "/auth/{id}", "/api/v1/ws", "/api/v1/search"] {
        assert!(paths.contains_key(p), "{p}");
    }
    assert!(paths["/api/v1/queue"].get("patch").is_some() && paths["/api/v1/queue"].get("delete").is_some());
    assert_eq!(paths["/api/v1/song-info"]["get"]["deprecated"], true);
    let html = f.http.get(f.url("/swagger")).send().await.unwrap().text().await.unwrap();
    assert!(html.contains("SwaggerUIBundle") && html.contains("/doc"));
    let res = f.http.get(f.url("/nope")).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // A settings change that isn't about the listener keeps the server (and port).
    let addr = f.plugin.local_addr();
    f.pcx.settings.set("authStrategy", json!(AUTH_AT_FIRST));
    f.plugin.settings_changed(f.pcx.clone());
    assert_eq!(f.plugin.local_addr(), addr);
    assert_eq!(f.http.get(f.url("/api/v1/volume")).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // Stopping frees the port.
    f.plugin.stop();
    std::net::TcpListener::bind(addr.unwrap()).expect("port released");
}

async fn next_json<S>(ws: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<WsMsg, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("ws message").unwrap().unwrap();
        if let WsMsg::Text(t) = msg {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket() {
    let mut f = Fixture::new(AUTH_AT_FIRST);
    let ws_url = f.base.replace("http://", "ws://") + "/api/v1/ws";

    // No token: accepted, then closed with 1008 "Unauthorized".
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap() {
        Some(Ok(WsMsg::Close(Some(frame)))) => {
            assert_eq!(u16::from(frame.code), 1008);
            assert_eq!(frame.reason.as_str(), "Unauthorized");
        }
        other => panic!("expected close, got {other:?}"),
    }

    let token = f.token("ws-client").await;
    set_playing(&f.hub);
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{ws_url}?token={token}")).await.unwrap();
    let info = next_json(&mut ws).await;
    assert_eq!(info["type"], "PLAYER_INFO");
    assert_eq!(info["isPlaying"], true);
    assert_eq!(info["volume"], 39);
    assert_eq!(info["muted"], false);
    assert_eq!(info["repeat"], "ALL");
    assert_eq!(info["shuffle"], true);
    assert_eq!(info["song"]["title"], "First");
    assert!(info["position"].as_f64().unwrap() > 12.25);

    let second = f.hub.read(|s| s.queue[1].clone());
    f.hub.update(|s| {
        s.track = Some(second.clone());
        s.clock = PositionClock::new(0.0, 1.0);
    });
    f.hub.publish(PlayerEvent::TrackChanged(Some(second)));
    let m = next_json(&mut ws).await;
    assert_eq!(m["type"], "VIDEO_CHANGED");
    assert_eq!(m["song"]["title"], "Second");
    assert_eq!(m["position"], 0);

    f.hub.update(|s| {
        s.status = PlaybackStatus::Paused;
        s.clock = PositionClock::new(3.5, 0.0);
    });
    f.hub.publish(PlayerEvent::StatusChanged(PlaybackStatus::Paused));
    assert_eq!(
        next_json(&mut ws).await,
        json!({ "type": "PLAYER_STATE_CHANGED", "isPlaying": false, "position": 3.5 })
    );

    f.hub.publish(PlayerEvent::Seeked(30.25));
    assert_eq!(next_json(&mut ws).await, json!({ "type": "POSITION_CHANGED", "position": 30.25 }));
    // Ticks inside the same second are folded; the next second sends one.
    f.hub.publish(PlayerEvent::Tick(PositionClock::new(30.5, 0.0)));
    f.hub.publish(PlayerEvent::Tick(PositionClock::new(31.125, 0.0)));
    assert_eq!(next_json(&mut ws).await, json!({ "type": "POSITION_CHANGED", "position": 31.125 }));

    f.hub.publish(PlayerEvent::VolumeChanged { volume: 0.57, muted: true });
    assert_eq!(next_json(&mut ws).await, json!({ "type": "VOLUME_CHANGED", "volume": 57, "muted": true }));
    f.hub.publish(PlayerEvent::RepeatChanged(RepeatMode::One));
    assert_eq!(next_json(&mut ws).await, json!({ "type": "REPEAT_CHANGED", "repeat": "ONE" }));
    f.hub.publish(PlayerEvent::ShuffleChanged(false));
    assert_eq!(next_json(&mut ws).await, json!({ "type": "SHUFFLE_CHANGED", "shuffle": false }));

    // Clients may send anything; Pear ignores it.
    ws.send(WsMsg::Text("hello".into())).await.unwrap();

    // Stopping the plugin tells sockets playback stopped, then closes them.
    f.plugin.stop();
    let m = next_json(&mut ws).await;
    assert_eq!(m["type"], "PLAYER_STATE_CHANGED");
    assert_eq!(m["isPlaying"], false);
}

#[test]
fn pure_shapes() {
    assert_eq!(routes::volume_percent(0.39), 39);
    assert_eq!(routes::volume_percent(1.0), 100);
    for pct in 0..=100 {
        assert_eq!(routes::volume_percent((pct as f64 / 100.0) as f32), pct, "{pct} round-trips");
    }
    assert_eq!(routes::length_text(59.6), "1:00");
    assert_eq!(routes::length_text(3725.0), "1:02:05");
    let mut last = None;
    let s = prune_core::PlayerSnapshot::default();
    assert!(ws::event_message(&PlayerEvent::TrackChanged(None), &s, &mut last).is_none());
    assert!(ws::event_message(&PlayerEvent::QueueChanged, &s, &mut last).is_none());
    assert!(ws::player_info(&s).contains("\"isPlaying\":false"));
    assert!(!ws::player_info(&s).contains("\"song\""));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn https_with_pem_files() {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let host = MockHost::new();
    let dir = host.dir.clone();
    let (cert_path, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
    std::fs::write(&cert_path, cert.cert.pem()).unwrap();
    std::fs::write(&key_path, cert.key_pair.serialize_pem()).unwrap();

    let hub = Hub::new();
    set_playing(&hub);
    let mut plugin = ApiServer::default();
    let pcx = cx(&hub, host, "api-server", plugin.settings());
    pcx.settings.set("port", json!(0));
    pcx.settings.set("authStrategy", json!(AUTH_NONE));
    pcx.settings.set("useHttps", json!(true));
    pcx.settings.set("certPath", json!(cert_path.to_string_lossy()));
    pcx.settings.set("keyPath", json!(key_path.to_string_lossy()));
    plugin.start(pcx.clone()).unwrap();
    assert!(pcx.settings.str("status").starts_with("Listening on https://"));
    let http = reqwest::Client::builder().danger_accept_invalid_certs(true).build().unwrap();
    let v: Value = http
        .get(format!("https://{}/api/v1/song", plugin.local_addr().unwrap()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["title"], "First");

    // A missing key file is reported, not a crash.
    plugin.stop();
    pcx.settings.set("keyPath", json!("/nonexistent/key.pem"));
    assert!(plugin.start(pcx.clone()).is_err());
    assert!(pcx.settings.str("status").contains("private key"));
}
