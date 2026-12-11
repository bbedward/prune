//! Amuse: the now-playing server for 6K Labs' Amuse widget, as Pear's `amuse` plugin: an HTTP
//! server on port 9863 with `GET /query` and `GET /api` returning `{player, track}` JSON, and a
//! plain-text `GET /`. CORS is open, as in Pear.
//!
//! Pear listens on every interface. Following pear-desktop#4734's local-by-default change for the
//! API server, Prune listens on this device only (127.0.0.1 and ::1) unless "Allow other devices"
//! is on.

use super::util::{Shutdown, SongInfo};
use crate::api::{Plugin, PluginCx, PluginMeta, SettingSpec};
use axum::Router;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use prune_core::{Hub, PlayerSnapshot};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

pub const AMUSE_PORT: u16 = 9863;
const RUNNING: &str = "Amuse API server is running. GET /query to get song info.";

/// Pear's `formatSongInfo`. Before anything has played Pear formats an empty object, whose
/// undefined fields drop out of the JSON.
pub fn song_json(s: &PlayerSnapshot) -> Value {
    let Some(info) = SongInfo::from_snapshot(s) else {
        return json!({
            "player": { "hasSong": false, "isPaused": false, "seekbarCurrentPosition": 0 },
            "track": { "cover": "", "url": "", "isAdvertisement": false },
        });
    };
    json!({
        "player": {
            "hasSong": !info.artist.is_empty() && !info.title.is_empty(),
            "isPaused": info.is_paused,
            "seekbarCurrentPosition": info.elapsed_seconds,
        },
        "track": {
            "duration": info.song_duration,
            "title": info.title,
            "author": info.artist,
            "cover": info.image_src.unwrap_or_default(),
            "url": info.url,
            "id": info.video_id,
            "isAdvertisement": false,
        },
    })
}

fn router(hub: Hub) -> Router {
    let query = move || {
        let hub = hub.clone();
        async move { ([(header::CONTENT_TYPE, "application/json")], hub.read(song_json).to_string()) }
    };
    Router::new()
        .route("/", get(|| async { RUNNING }))
        .route("/query", get(query.clone()))
        .route("/api", get(query))
        .layer(axum::middleware::map_response(|mut res: Response| async move {
            res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            res
        }))
        .fallback(|| async { (axum::http::StatusCode::NOT_FOUND, "404 Not Found").into_response() })
}

pub struct Amuse {
    port: u16,
    stop: Option<Shutdown>,
    bound: Vec<SocketAddr>,
}

impl Default for Amuse {
    fn default() -> Self {
        Self::with_port(AMUSE_PORT)
    }
}

impl Amuse {
    /// Listens on `port` instead of Amuse's fixed one (tests use 0).
    pub fn with_port(port: u16) -> Self {
        Self { port, stop: None, bound: Vec::new() }
    }

    pub fn local_addrs(&self) -> &[SocketAddr] {
        &self.bound
    }
}

impl Plugin for Amuse {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "amuse",
            name: "Amuse",
            description: "Adds Prune support for the Amuse now playing widget by 6K Labs.",
            default_enabled: false,
            pear: &["amuse"],
        }
    }

    fn settings(&self) -> Vec<SettingSpec> {
        vec![SettingSpec::toggle(
            "listenOnNetwork",
            "Allow other devices",
            "Serve now-playing on every network interface (as Pear did), not just this device.",
            false,
        )]
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        self.stop();
        let addrs: Vec<SocketAddr> = if cx.settings.bool("listenOnNetwork") {
            vec![
                SocketAddr::from((Ipv6Addr::UNSPECIFIED, self.port)),
                SocketAddr::from((Ipv4Addr::UNSPECIFIED, self.port)),
            ]
        } else {
            vec![SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), SocketAddr::from((Ipv6Addr::LOCALHOST, self.port))]
        };
        let mut listeners = Vec::new();
        let mut port = self.port;
        let mut last_err = None;
        for mut a in addrs {
            // With port 0, the second socket takes the port the first one got.
            a.set_port(port);
            match std::net::TcpListener::bind(a) {
                Ok(l) => {
                    port = l.local_addr().map(|x| x.port()).unwrap_or(port);
                    listeners.push(l);
                }
                // `[::]` is often dual-stack, which makes the 0.0.0.0 bind fail; that's fine.
                Err(e) => last_err = Some(format!("Can't listen on {a}: {e}")),
            }
        }
        if listeners.is_empty() {
            return Err(last_err.unwrap_or_else(|| "Can't listen".into()));
        }
        let stop = Shutdown::new();
        self.bound = listeners.iter().filter_map(|l| l.local_addr().ok()).collect();
        for l in listeners {
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
            let app = router(cx.hub.clone());
            let stop = stop.clone();
            cx.rt.spawn(async move {
                match tokio::net::TcpListener::from_std(l) {
                    Ok(l) => {
                        let _ = axum::serve(l, app).with_graceful_shutdown(async move { stop.wait().await }).await;
                    }
                    Err(e) => tracing::warn!("amuse: {e}"),
                }
            });
        }
        self.stop = Some(stop);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            s.trigger();
        }
        self.bound.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::util::testing::{MockHost, cx};
    use prune_core::{ArtistRef, PlaybackStatus, PositionClock, Thumbnail, Track};
    use std::sync::Arc;

    fn playing() -> PlayerSnapshot {
        let mut t = Track::new("vid", "Song");
        t.artists = vec![ArtistRef { id: None, name: "Band".into() }];
        t.thumbnails = vec![Thumbnail { url: "https://i.ytimg.com/c.jpg".into(), width: 400, height: 400 }];
        PlayerSnapshot {
            track: Some(Arc::new(t)),
            duration: Some(215.2),
            clock: PositionClock::new(42.75, 0.0),
            status: PlaybackStatus::Paused,
            ..Default::default()
        }
    }

    #[test]
    fn shape_matches_pear() {
        let v = song_json(&playing());
        assert_eq!(
            v,
            json!({
                "player": { "hasSong": true, "isPaused": true, "seekbarCurrentPosition": 42.75 },
                "track": { "duration": 215, "title": "Song", "author": "Band", "cover": "https://i.ytimg.com/c.jpg",
                           "url": "https://music.youtube.com/watch?v=vid", "id": "vid", "isAdvertisement": false },
            })
        );
        let empty = song_json(&PlayerSnapshot::default());
        assert_eq!(empty["player"]["hasSong"], false);
        assert!(empty["track"].get("title").is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serves_query_and_api() {
        let hub = Hub::new();
        hub.update(|s| *s = playing());
        let mut p = Amuse::with_port(0);
        p.start(cx(&hub, MockHost::new(), "amuse", p.settings())).unwrap();
        let addr = p.local_addrs()[0];
        assert!(addr.ip().is_loopback());
        let http = reqwest::Client::new();
        let root = http.get(format!("http://{addr}/")).send().await.unwrap();
        assert_eq!(root.headers()["access-control-allow-origin"], "*");
        assert_eq!(root.text().await.unwrap(), RUNNING);
        for path in ["/query", "/api"] {
            let v: Value = http.get(format!("http://{addr}{path}")).send().await.unwrap().json().await.unwrap();
            assert_eq!(v["track"]["id"], "vid", "{path}");
            assert_eq!(v["player"]["seekbarCurrentPosition"], 42.75);
        }
        p.stop();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(http.get(format!("http://{addr}/query")).send().await.is_err());
    }
}
