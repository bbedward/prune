//! The app's side of the plugin API.

use crate::inbox::{Inbox, Msg};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use parking_lot::{Mutex, RwLock};
use prune_player::{PlayerOptions, VolumeCurve};
use prune_plugins::{AudioHost, Host, PlayerHost};
use std::path::PathBuf;
use std::sync::Arc;

pub struct AppHost {
    pub rt: tokio::runtime::Handle,
    pub http: reqwest::Client,
    pub audio: Option<Arc<dyn AudioHost>>,
    pub player: Arc<PlayerOpts>,
    pub api: Arc<dyn crate::api::Api>,
    pub resolver: Option<prune_resolve::Resolver>,
    pub ytm: Option<prune_ytm::Ytm>,
    /// Set once the window's inbox exists.
    pub inbox: Mutex<Option<Inbox>>,
}

pub struct PlayerOpts {
    pub opts: Arc<RwLock<PlayerOptions>>,
    pub settings: prune_core::Settings,
}

impl PlayerOpts {
    fn change(&self, f: impl FnOnce(&mut PlayerOptions)) {
        let mut o = self.opts.write();
        f(&mut o);
        self.settings.set("player.options", &*o);
    }
}

impl PlayerHost for PlayerOpts {
    fn set_skip_disliked(&self, on: bool) {
        self.change(|o| o.skip_disliked = on);
    }
    fn set_start_paused(&self, on: bool) {
        self.change(|o| o.start_paused = on);
    }
    fn set_volume_exponent(&self, exponent: Option<f32>) {
        self.change(|o| o.volume_curve = exponent.map_or(VolumeCurve::Linear, VolumeCurve::Exponential));
    }
    fn set_volume_step(&self, step: f32) {
        self.change(|o| o.volume_step = step);
    }
    fn set_seek_step(&self, seconds: f64) {
        self.change(|o| o.seek_step = seconds);
    }
    fn set_autoplay_radio(&self, on: bool) {
        self.change(|o| o.autoplay_radio = on);
    }
}

impl Host for AppHost {
    fn notify(&self, title: &str, body: &str, image_url: Option<&str>) {
        let (title, body, url, http) =
            (title.to_owned(), body.to_owned(), image_url.map(str::to_owned), self.http.clone());
        self.rt.spawn(async move {
            let mut n = rune_notify::Notification::new(format!("prune-{}", title.len() + body.len()), title)
                .body(body)
                .group("now-playing");
            if let Some(url) = url
                && let Ok(r) = http.get(&url).send().await
                && let Ok(b) = r.bytes().await
            {
                n = n.image(rune_notify::NotificationImage::jpeg(b.to_vec()));
            }
            rune_notify::remove_group("now-playing");
            rune_notify::post(&n);
        });
    }

    fn toast(&self, message: &str) {
        if let Some(i) = self.inbox.lock().as_ref() {
            i.send(Msg::Toast(message.to_owned()));
        }
    }

    fn data_dir(&self) -> PathBuf {
        prune_core::data_dir()
    }

    fn cache_dir(&self) -> PathBuf {
        prune_core::cache_dir()
    }

    fn app_version(&self) -> &str {
        crate::VERSION
    }

    fn audio(&self) -> Option<Arc<dyn AudioHost>> {
        self.audio.clone()
    }

    fn player(&self) -> Option<Arc<dyn PlayerHost>> {
        Some(self.player.clone())
    }

    fn resolve_stream(
        &self,
        video_id: &str,
    ) -> BoxFuture<'static, Result<(String, Vec<(String, String)>, String), String>> {
        let r = self.resolver.clone();
        let id = video_id.to_owned();
        async move {
            let r = r.ok_or("no resolver in demo mode")?;
            let s = r.resolve(&id).await.map_err(|e| e.to_string())?;
            let codec = match s.codec {
                prune_resolve::Codec::Opus => "opus".to_owned(),
                prune_resolve::Codec::Aac => "aac".to_owned(),
                prune_resolve::Codec::Other(o) => o,
            };
            Ok((s.url, s.headers, codec))
        }
        .boxed()
    }

    fn track(&self, video_id: &str) -> BoxFuture<'static, Result<prune_core::Track, String>> {
        let y = self.ytm.clone();
        let id = video_id.to_owned();
        async move { y.ok_or("offline")?.track(&id).await.map_err(|e| e.to_string()) }.boxed()
    }

    fn search(&self, query: &str) -> BoxFuture<'static, Result<serde_json::Value, String>> {
        let api = self.api.clone();
        let q = query.to_owned();
        async move {
            let r = api.search(q).await?;
            Ok(serde_json::json!({
                "top": r.top,
                "shelves": r.shelves,
            }))
        }
        .boxed()
    }

    fn refresh(&self) {
        if let Some(i) = self.inbox.lock().as_ref() {
            i.send(Msg::Refresh);
        }
    }
}
