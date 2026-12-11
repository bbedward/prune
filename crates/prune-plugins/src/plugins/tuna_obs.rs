//! Tuna OBS: posts now-playing to the Tuna OBS plugin's local web server, as Pear's `tuna-obs`
//! does: `POST http://127.0.0.1:1608/` with `{"data": {...}}` on every song-info update (new
//! song, play/pause, seek, once a second while playing). When Tuna isn't reachable Pear switches
//! to "lite mode" and only sends `OPTIONS` probes until one answers; so does Prune.

use super::util::{Shutdown, SongInfo, SongInfoTrigger, event_stream};
use crate::api::{Plugin, PluginCx, PluginMeta};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::watch;

pub const TUNA_URL: &str = "http://127.0.0.1:1608/";

/// Pear's `Data` payload (times in milliseconds).
pub fn payload(info: &SongInfo) -> Value {
    let ms = |s: f64| (s * 1e3).round() as u64;
    let cover = info.image_src.clone().unwrap_or_default();
    let mut data = json!({
        "duration": ms(info.song_duration as f64),
        "progress": ms(info.elapsed_seconds),
        "cover": cover,
        "cover_url": cover,
        "album_url": cover,
        "title": info.title,
        "alternativeTitle": info.alternative_title,
        "artists": [info.artist],
        "status": if info.is_paused { "stopped" } else { "playing" },
        "url": info.url,
        "tags": info.tags,
    });
    // `album` is undefined (so absent) for videos in Pear.
    if let Some(a) = &info.album {
        data["album"] = json!(a);
    }
    json!({ "data": data })
}

pub struct TunaObs {
    url: String,
    stop: Option<Shutdown>,
}

impl Default for TunaObs {
    fn default() -> Self {
        Self::with_url(TUNA_URL)
    }
}

impl TunaObs {
    /// Posts to `url` instead of Tuna's fixed address (tests).
    pub fn with_url(url: &str) -> Self {
        Self { url: url.to_owned(), stop: None }
    }
}

fn post_request(http: &reqwest::Client, url: &str, lite: bool, body: Option<&Value>) -> reqwest::RequestBuilder {
    let req = http
        .request(if lite { reqwest::Method::OPTIONS } else { reqwest::Method::POST }, url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("Access-Control-Allow-Headers", "*")
        .header("Access-Control-Allow-Origin", "*")
        .timeout(Duration::from_secs(3));
    match body {
        Some(b) if !lite => req.body(b.to_string()),
        _ => req,
    }
}

async fn poster(http: reqwest::Client, url: String, mut rx: watch::Receiver<Option<Value>>, stop: Shutdown) {
    let mut lite = false;
    loop {
        tokio::select! {
            changed = rx.changed() => if changed.is_err() { return },
            _ = stop.wait() => return,
        }
        let Some(body) = rx.borrow_and_update().clone() else { continue };
        let ok = post_request(&http, &url, lite, Some(&body)).send().await.is_ok();
        match (lite, ok) {
            (true, true) => {
                tracing::debug!("tuna-obs: {url} is reachable again, leaving lite mode");
                lite = false;
                let _ = post_request(&http, &url, false, Some(&body)).send().await;
            }
            (false, false) => lite = true,
            _ => {}
        }
    }
}

impl Plugin for TunaObs {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "tuna-obs",
            name: "Tuna OBS",
            description: "Integration with OBS's plugin Tuna.",
            default_enabled: false,
            pear: &["tuna-obs"],
        }
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        self.stop();
        let stop = Shutdown::new();
        let (tx, rx) = watch::channel(None);
        let mut events = event_stream(&cx.hub, &stop);
        cx.rt.spawn(poster(cx.http.clone(), self.url.clone(), rx, stop.clone()));
        let hub = cx.hub.clone();
        cx.rt.spawn(async move {
            let mut trigger = SongInfoTrigger::default();
            while let Some(ev) = events.recv().await {
                if !trigger.fire(&ev) {
                    continue;
                }
                let Some(info) = hub.read(SongInfo::from_snapshot) else { continue };
                if info.title.is_empty() && info.artist.is_empty() {
                    continue;
                }
                let _ = tx.send(Some(payload(&info)));
            }
        });
        self.stop = Some(stop);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            s.trigger();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::util::testing::{MockHost, cx};
    use axum::Router;
    use axum::routing::any;
    use parking_lot::Mutex;
    use prune_core::{
        AlbumRef, ArtistRef, Hub, PlaybackStatus, PlayerEvent, PlayerSnapshot, PositionClock, Thumbnail, Track,
    };
    use std::sync::Arc;

    fn snapshot(paused: bool) -> PlayerSnapshot {
        let mut t = Track::new("vid", "Song");
        t.artists = vec![ArtistRef { id: None, name: "Band".into() }];
        t.album = Some(AlbumRef { id: "a".into(), name: "LP".into() });
        t.thumbnails = vec![Thumbnail { url: "https://i.ytimg.com/x.jpg".into(), width: 500, height: 500 }];
        PlayerSnapshot {
            track: Some(Arc::new(t)),
            duration: Some(201.0),
            clock: PositionClock::new(12.3456, 0.0),
            status: if paused { PlaybackStatus::Paused } else { PlaybackStatus::Playing },
            ..Default::default()
        }
    }

    #[test]
    fn payload_matches_pear() {
        let info = SongInfo::from_snapshot(&snapshot(false)).unwrap();
        let p = payload(&info);
        let d = &p["data"];
        assert_eq!(d["duration"], 201_000);
        assert_eq!(d["progress"], 12_346);
        assert_eq!(d["status"], "playing");
        assert_eq!(d["artists"], json!(["Band"]));
        assert_eq!(d["album"], "LP");
        assert_eq!(d["cover"], "https://i.ytimg.com/x.jpg");
        assert_eq!(d["cover_url"], d["cover"]);
        assert_eq!(d["album_url"], d["cover"]);
        assert_eq!(d["url"], "https://music.youtube.com/watch?v=vid");
        assert_eq!(d["tags"], json!([]));
        assert_eq!(d["alternativeTitle"], "");
        let paused = payload(&SongInfo::from_snapshot(&snapshot(true)).unwrap());
        assert_eq!(paused["data"]["status"], "stopped");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn posts_to_tuna() {
        let got: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let g = got.clone();
        let app = Router::new().route(
            "/",
            any(move |m: axum::http::Method, body: String| {
                let g = g.clone();
                async move {
                    g.lock().push((m.to_string(), body));
                    "ok"
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let hub = Hub::new();
        let mut p = TunaObs::with_url(&url);
        p.start(cx(&hub, MockHost::new(), "tuna-obs", p.settings())).unwrap();
        let s = snapshot(false);
        hub.update(|x| *x = s.clone());
        tokio::time::sleep(Duration::from_millis(50)).await;
        hub.publish(PlayerEvent::TrackChanged(s.track.clone()));
        for _ in 0..100 {
            if !got.lock().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        p.stop();
        let (method, body) = got.lock()[0].clone();
        assert_eq!(method, "POST");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["data"]["title"], "Song");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lite_mode_probes_with_options() {
        // Tuna isn't running: the first POST fails and the poster switches to lite mode.
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let url = format!("http://{addr}/");
        let (tx, rx) = watch::channel(None);
        let stop = Shutdown::new();
        let h = tokio::spawn(poster(reqwest::Client::new(), url.clone(), rx, stop.clone()));
        tx.send(Some(json!({ "data": { "n": 1 } }))).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;

        // Tuna starts: the next update is an OPTIONS probe, then the real POST.
        let got: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let g = got.clone();
        let app = Router::new().route(
            "/",
            any(move |m: axum::http::Method, body: String| {
                let g = g.clone();
                async move {
                    g.lock().push((m.to_string(), body));
                    "ok"
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        tx.send(Some(json!({ "data": { "n": 2 } }))).unwrap();
        for _ in 0..100 {
            if got.lock().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stop.trigger();
        h.await.unwrap();
        let got = got.lock().clone();
        assert_eq!(got[0], ("OPTIONS".to_owned(), String::new()));
        assert_eq!(got[1].0, "POST");
        assert!(got[1].1.contains("\"n\":2"));
    }
}
