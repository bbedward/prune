//! Request-level tests against a local fake of Last.fm and ListenBrainz (no live posts).

use super::*;
use crate::plugins::util::testing::{MockHost, cx};
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use prune_core::{AlbumRef, ArtistRef, Hub};

#[derive(Clone, Debug)]
struct Req {
    method: Method,
    path: String,
    query: Vec<(String, String)>,
    form: Vec<(String, String)>,
    auth: Option<String>,
    body: String,
}

impl Req {
    fn param(&self, k: &str) -> Option<&str> {
        self.query.iter().chain(self.form.iter()).find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }
}

type Responder = Arc<dyn Fn(&Req) -> (u16, String) + Send + Sync>;

struct Fake {
    port: u16,
    reqs: Arc<Mutex<Vec<Req>>>,
}

impl Fake {
    async fn start(responder: impl Fn(&Req) -> (u16, String) + Send + Sync + 'static) -> Self {
        let reqs: Arc<Mutex<Vec<Req>>> = Arc::default();
        let responder: Responder = Arc::new(responder);
        let r2 = reqs.clone();
        let app = axum::Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
            let (reqs, responder) = (r2.clone(), responder.clone());
            async move {
                let parse = |s: &str| url_pairs(s);
                let body = String::from_utf8_lossy(&body).into_owned();
                let form = if headers
                    .get("content-type")
                    .is_some_and(|v| v.to_str().unwrap_or("").starts_with("application/x-www-form-urlencoded"))
                {
                    parse(&body)
                } else {
                    Vec::new()
                };
                let req = Req {
                    method,
                    path: uri.path().to_owned(),
                    query: parse(uri.query().unwrap_or("")),
                    form,
                    auth: headers.get("authorization").map(|v| v.to_str().unwrap_or("").to_owned()),
                    body,
                };
                let (code, text) = responder(&req);
                reqs.lock().push(req);
                (StatusCode::from_u16(code).unwrap(), [("content-type", "application/json")], text)
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { port, reqs }
    }

    fn lastfm_root(&self) -> String {
        format!("http://127.0.0.1:{}/2.0/", self.port)
    }

    fn lb_root(&self) -> String {
        format!("http://127.0.0.1:{}/1/", self.port)
    }

    fn reqs(&self) -> Vec<Req> {
        self.reqs.lock().clone()
    }

    async fn wait_for(&self, n: usize) -> Vec<Req> {
        for _ in 0..200 {
            if self.reqs.lock().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.reqs()
    }
}

/// application/x-www-form-urlencoded → pairs.
fn url_pairs(s: &str) -> Vec<(String, String)> {
    fn dec(s: &str) -> String {
        let b = s.replace('+', " ").into_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%'
                && i + 2 < b.len()
                && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').map_or((dec(p), String::new()), |(k, v)| (dec(k), dec(v))))
        .collect()
}

fn track() -> Track {
    let mut t = Track::new("dQw4w9WgXcQ", "Never Gonna Give You Up");
    t.artists = vec![ArtistRef { id: None, name: "Rick Astley".into() }, ArtistRef { id: None, name: "Other".into() }];
    t.album = Some(AlbumRef { id: "a".into(), name: "Whenever You Need Somebody".into() });
    t.duration = Some(213.4);
    t
}

fn setup(fake: &Fake) -> (PluginCx, Ctx, Arc<MockHost>) {
    let host = MockHost::new();
    let c = cx(&Hub::new(), host.clone(), "scrobbler", Scrobbler::default().settings());
    let s = &c.settings;
    s.set(LFM_ENABLED, true.into());
    s.set(LFM_ROOT, fake.lastfm_root().into());
    s.set(LFM_KEY, "KEY".into());
    s.set(LFM_SECRET, "SECRET".into());
    s.set(LFM_SESSION, "SK".into());
    s.set(LB_ENABLED, true.into());
    s.set(LB_ROOT, fake.lb_root().into());
    s.set(LB_TOKEN, "LBTOKEN".into());
    let ctx = Ctx {
        settings: c.settings.clone(),
        host: c.host.clone(),
        http: c.http.clone(),
        queue: Arc::new(Mutex::new(Queue::load(&host.data_dir()))),
        kick: Arc::new(Notify::new()),
    };
    (c, ctx, host)
}

#[test]
fn listen_from_track() {
    let l = Listen::new(&track(), None, 42, true);
    assert_eq!(l.artist, "Rick Astley");
    assert_eq!(l.duration, Some(213));
    assert_eq!(l.url, "https://music.youtube.com/watch?v=dQw4w9WgXcQ");
    assert_eq!(Listen::new(&track(), Some(100.0), 42, false).artist, "Rick Astley, Other");
}

#[test]
fn defaults_match_pear() {
    let p = Scrobbler::default();
    let specs = p.settings();
    let def = |k: &str| specs.iter().find(|s| s.key == k).unwrap().default.clone();
    assert_eq!(def(OTHER_MEDIA), true);
    assert_eq!(def(ALT_TITLES), true);
    assert_eq!(def(ALT_ARTIST), true);
    assert_eq!(def(LFM_ENABLED), false);
    assert_eq!(def(LB_ENABLED), false);
    assert_eq!(def(LFM_KEY), "04d76faaac8726e60988e14c105d421a");
    assert_eq!(def(LFM_SECRET), "a5d2a36fdf64819290f6982481eaffa2");
    assert_eq!(def(LFM_ROOT), "https://ws.audioscrobbler.com/2.0/");
    assert_eq!(def(LB_ROOT), "https://api.listenbrainz.org/1/");
}

#[tokio::test]
async fn now_playing_and_scrobble_requests() {
    let fake = Fake::start(|r| {
        if r.path.starts_with("/2.0") {
            (200, r#"{"scrobbles":{}}"#.into())
        } else {
            (200, r#"{"status":"ok"}"#.into())
        }
    })
    .await;
    let (_c, ctx, _h) = setup(&fake);
    let l = Listen::new(&track(), None, 1_700_000_000, true);
    ctx.now_playing(l.clone()).await;
    ctx.scrobble(l).await;
    let reqs = fake.reqs();
    assert_eq!(reqs.len(), 4);

    let np = &reqs[0];
    assert_eq!((np.method.clone(), np.path.as_str()), (Method::POST, "/2.0/"));
    assert_eq!(np.param("method"), Some("track.updateNowPlaying"));
    assert_eq!(np.param("artist"), Some("Rick Astley"));
    assert_eq!(np.param("track"), Some("Never Gonna Give You Up"));
    assert_eq!(np.param("album"), Some("Whenever You Need Somebody"));
    assert_eq!(np.param("duration"), Some("213"));
    assert_eq!(np.param("sk"), Some("SK"));
    assert_eq!(np.param("api_key"), Some("KEY"));
    assert_eq!(np.param("format"), Some("json"));
    let unsigned: Vec<_> = np.form.iter().filter(|(k, _)| k != "api_sig").cloned().collect();
    assert_eq!(np.param("api_sig"), Some(lastfm::sign(&unsigned, "SECRET").as_str()));

    let lb = &reqs[1];
    assert_eq!(lb.path, "/1/submit-listens");
    assert_eq!(lb.auth.as_deref(), Some("Token LBTOKEN"));
    let body: Value = serde_json::from_str(&lb.body).unwrap();
    assert_eq!(body["listen_type"], "playing_now");

    assert_eq!(reqs[2].param("method"), Some("track.scrobble"));
    assert_eq!(reqs[2].param("timestamp"), Some("1700000000"));
    let body: Value = serde_json::from_str(&reqs[3].body).unwrap();
    assert_eq!(body["listen_type"], "single");
    assert_eq!(body["payload"][0]["listened_at"], 1_700_000_000);
    assert!(ctx.queue.lock().pending.is_empty());
}

#[tokio::test]
async fn failures_queue_then_flush_in_batches() {
    let online = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let o2 = online.clone();
    let fake = Fake::start(move |_| {
        if o2.load(std::sync::atomic::Ordering::SeqCst) {
            (200, "{}".into())
        } else {
            (200, r#"{"error":16,"message":"temporarily unavailable"}"#.into())
        }
    })
    .await;
    let (_c, ctx, host) = setup(&fake);
    // ListenBrainz isn't reachable at all.
    ctx.settings.set(LB_ROOT, "http://127.0.0.1:1/1/".into());
    let now = unix_now();
    for i in 0..3 {
        ctx.scrobble(Listen::new(&track(), None, now - 100 + i, true)).await;
    }
    {
        let q = ctx.queue.lock();
        assert_eq!(q.pending.lastfm.len(), 3);
        assert_eq!(q.pending.listenbrainz.len(), 3);
    }
    let saved = Queue::load(&host.data_dir());
    assert_eq!(saved.pending.lastfm.len(), 3, "persisted under the data dir");

    assert!(!ctx.flush().await);
    online.store(true, std::sync::atomic::Ordering::SeqCst);
    ctx.settings.set(LB_ROOT, fake.lb_root().into());
    let before = fake.reqs().len();
    assert!(ctx.flush().await);
    let reqs = fake.reqs();
    let new = &reqs[before..];
    assert_eq!(new.len(), 2, "one batch per service");
    assert_eq!(new[0].param("method"), Some("track.scrobble"));
    assert_eq!(new[0].param("timestamp[2]"), Some((now - 98).to_string().as_str()));
    let body: Value = serde_json::from_str(&new[1].body).unwrap();
    assert_eq!(body["listen_type"], "import");
    assert_eq!(body["payload"].as_array().unwrap().len(), 3);
    assert!(ctx.queue.lock().pending.is_empty());
}

#[tokio::test]
async fn bad_session_clears_key_and_keeps_scrobble() {
    let fake = Fake::start(|r| {
        if r.path.starts_with("/2.0") {
            (403, r#"{"error":9,"message":"Invalid session key"}"#.into())
        } else {
            (200, "{}".into())
        }
    })
    .await;
    let (_c, ctx, host) = setup(&fake);
    ctx.scrobble(Listen::new(&track(), None, unix_now(), true)).await;
    assert_eq!(ctx.settings.str(LFM_SESSION), "");
    assert_eq!(ctx.queue.lock().pending.lastfm.len(), 1);
    assert!(ctx.settings.str(LFM_STATUS).contains("expired"));
    assert_eq!(host.toasts.lock().len(), 1);
}

#[tokio::test]
async fn desktop_auth_flow() {
    let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let p2 = polls.clone();
    let fake = Fake::start(move |r| match r.param("method") {
        Some("auth.getToken") => (200, r#"{"token":"TOK"}"#.into()),
        Some("auth.getSession") => {
            if p2.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
                (403, r#"{"error":14,"message":"Unauthorized Token"}"#.into())
            } else {
                (200, r#"{"session":{"name":"rick","key":"NEWSK","subscriber":0}}"#.into())
            }
        }
        _ => (400, "{}".into()),
    })
    .await;
    let (c, _ctx, _h) = setup(&fake);
    c.settings.set(LFM_SESSION, "".into());
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let o2 = opened.clone();
    let r = connect_lastfm(
        lastfm_client(&c.settings, &c.http),
        c.settings.clone(),
        c.host.clone(),
        Shutdown::new(),
        move |u| {
            o2.lock().push(u.to_owned());
            Ok(())
        },
        Duration::from_millis(10),
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(r, Ok("rick".into()));
    assert_eq!(opened.lock().as_slice(), ["https://www.last.fm/api/auth/?api_key=KEY&token=TOK"]);
    assert_eq!(c.settings.str(LFM_SESSION), "NEWSK");
    assert_eq!(c.settings.str(LFM_STATUS), "Connected as rick");

    let reqs = fake.reqs();
    assert_eq!(reqs[0].method, Method::GET);
    assert_eq!(reqs[0].param("method"), Some("auth.getToken"));
    let unsigned: Vec<_> = reqs[0].query.iter().filter(|(k, _)| k != "api_sig").cloned().collect();
    assert_eq!(reqs[0].param("api_sig"), Some(lastfm::sign(&unsigned, "SECRET").as_str()));
    assert_eq!(reqs.last().unwrap().param("token"), Some("TOK"));
    assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 3);
}

#[tokio::test]
async fn auth_can_be_cancelled() {
    let fake = Fake::start(|r| match r.param("method") {
        Some("auth.getToken") => (200, r#"{"token":"TOK"}"#.into()),
        _ => (403, r#"{"error":14,"message":"Unauthorized Token"}"#.into()),
    })
    .await;
    let (c, _ctx, _h) = setup(&fake);
    let stop = Shutdown::new();
    let s2 = stop.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        s2.trigger();
    });
    let r = connect_lastfm(
        lastfm_client(&c.settings, &c.http),
        c.settings.clone(),
        c.host.clone(),
        stop,
        |_| Ok(()),
        Duration::from_millis(10),
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(r, Err("cancelled".into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_sends_now_playing_on_track_start() {
    let fake = Fake::start(|_| (200, "{}".into())).await;
    let (c, _ctx, _h) = setup(&fake);
    let hub = c.hub.clone();
    let mut p = Scrobbler::default();
    p.start(c.clone()).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let t = Arc::new(track());
    hub.update(|s| {
        s.track = Some(t.clone());
        s.status = PlaybackStatus::Playing;
        s.clock = prune_core::PositionClock::new(0.0, 1.0);
    });
    hub.publish(PlayerEvent::TrackChanged(Some(t)));
    hub.publish(PlayerEvent::StatusChanged(PlaybackStatus::Playing));
    let reqs = fake.wait_for(2).await;
    p.stop();
    assert_eq!(reqs.len(), 2, "one now-playing per service: {reqs:?}");
    assert!(reqs.iter().any(|r| r.param("method") == Some("track.updateNowPlaying")));
    assert!(reqs.iter().any(|r| r.path == "/1/submit-listens"));
}
