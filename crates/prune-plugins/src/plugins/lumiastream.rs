//! Lumia Stream: posts now-playing to Lumia Stream's local API, as Pear's `lumiastream` does:
//! `POST http://127.0.0.1:39231/api/media` with `{"token": "lsmedia_ytmsI7812", "data": {...}}`
//! on every song-info update (new song, play/pause, seek, once a second while playing).

use super::util::{Shutdown, SongInfo, SongInfoTrigger, event_stream};
use crate::api::{Plugin, PluginCx, PluginMeta};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::watch;

pub const LUMIA_URL: &str = "http://127.0.0.1:39231/api/media";
/// The media token Pear sends (Lumia Stream's YouTube Music integration).
pub const LUMIA_TOKEN: &str = "lsmedia_ytmsI7812";

/// Pear's `LumiaData`. Pear's `secToMilisec` returns `undefined` for 0, so a zero duration or
/// progress is left out, as is an `album` of `undefined`. Pear never updates its
/// `previousStatePaused`, so `eventType` is always `switchSong`.
pub fn payload(info: &SongInfo) -> Value {
    let ms = |s: f64| (s != 0.0).then(|| (s * 1e3).round() as u64);
    let mut data = json!({
        "origin": "youtubemusic",
        "eventType": "switchSong",
        "url": info.url,
        "videoId": info.video_id,
        "playlistId": info.playlist_id,
        "cover": info.image_src,
        "cover_url": info.image_src,
        "album_url": info.image_src,
        "title": info.title,
        "artists": [info.artist],
        "status": if info.is_paused { "stopped" } else { "playing" },
        "isPaused": info.is_paused,
        "views": info.views,
    });
    if let Some(d) = ms(info.song_duration as f64) {
        data["duration"] = json!(d);
    }
    if let Some(p) = ms(info.elapsed_seconds) {
        data["progress"] = json!(p);
    }
    if let Some(a) = &info.album {
        data["album"] = json!(a);
    }
    json!({ "token": LUMIA_TOKEN, "data": data })
}

pub struct LumiaStream {
    url: String,
    stop: Option<Shutdown>,
}

impl Default for LumiaStream {
    fn default() -> Self {
        Self::with_url(LUMIA_URL)
    }
}

impl LumiaStream {
    /// Posts to `url` instead of Lumia's fixed address (tests).
    pub fn with_url(url: &str) -> Self {
        Self { url: url.to_owned(), stop: None }
    }
}

async fn poster(http: reqwest::Client, url: String, mut rx: watch::Receiver<Option<Value>>, stop: Shutdown) {
    let mut warned = false;
    loop {
        tokio::select! {
            changed = rx.changed() => if changed.is_err() { return },
            _ = stop.wait() => return,
        }
        let Some(body) = rx.borrow_and_update().clone() else { continue };
        let res = http
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("Access-Control-Allow-Headers", "*")
            .header("Access-Control-Allow-Origin", "*")
            .timeout(Duration::from_secs(3))
            .body(body.to_string())
            .send()
            .await;
        match res {
            Err(e) if !warned => {
                tracing::info!("lumiastream: can't reach Lumia Stream at {url}: {e}");
                warned = true;
            }
            Ok(_) => warned = false,
            Err(_) => {}
        }
    }
}

impl Plugin for LumiaStream {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "lumiastream",
            name: "Lumia Stream",
            description: "Adds Lumia Stream support.",
            default_enabled: false,
            pear: &["lumiastream"],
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
    use axum::routing::post;
    use parking_lot::Mutex;
    use prune_core::{ArtistRef, Hub, PlaybackStatus, PlayerEvent, PlayerSnapshot, PositionClock, Track};
    use std::sync::Arc;

    fn snapshot(pos: f64) -> PlayerSnapshot {
        let mut t = Track::new("vid", "Song");
        t.artists = vec![ArtistRef { id: None, name: "Band".into() }];
        t.view_count = Some(99);
        PlayerSnapshot {
            track: Some(Arc::new(t)),
            duration: Some(180.0),
            clock: PositionClock::new(pos, 0.0),
            status: PlaybackStatus::Playing,
            ..Default::default()
        }
    }

    #[test]
    fn payload_matches_pear() {
        let p = payload(&SongInfo::from_snapshot(&snapshot(1.5)).unwrap());
        assert_eq!(p["token"], "lsmedia_ytmsI7812");
        let d = &p["data"];
        assert_eq!(d["origin"], "youtubemusic");
        assert_eq!(d["eventType"], "switchSong");
        assert_eq!(d["duration"], 180_000);
        assert_eq!(d["progress"], 1_500);
        assert_eq!(d["videoId"], "vid");
        assert_eq!(d["artists"], json!(["Band"]));
        assert_eq!(d["status"], "playing");
        assert_eq!(d["isPaused"], false);
        assert_eq!(d["views"], 99);
        assert_eq!(d["cover"], Value::Null);
        assert!(d.get("album").is_none());
        // Progress 0 is `undefined` in Pear, so absent.
        let start = payload(&SongInfo::from_snapshot(&snapshot(0.0)).unwrap());
        assert!(start["data"].get("progress").is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn posts_to_lumia() {
        let got: Arc<Mutex<Vec<Value>>> = Arc::default();
        let g = got.clone();
        let app = Router::new().route(
            "/api/media",
            post(move |body: String| {
                let g = g.clone();
                async move {
                    g.lock().push(serde_json::from_str(&body).unwrap());
                    "ok"
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/media", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let hub = Hub::new();
        let mut p = LumiaStream::with_url(&url);
        p.start(cx(&hub, MockHost::new(), "lumiastream", p.settings())).unwrap();
        hub.update(|x| *x = snapshot(3.0));
        tokio::time::sleep(Duration::from_millis(50)).await;
        hub.publish(PlayerEvent::StatusChanged(PlaybackStatus::Playing));
        for _ in 0..100 {
            if !got.lock().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        p.stop();
        let v = got.lock()[0].clone();
        assert_eq!(v["token"], LUMIA_TOKEN);
        assert_eq!(v["data"]["progress"], 3000);
    }
}
