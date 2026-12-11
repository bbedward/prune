//! The native backend: asks InnerTube's `/youtubei/v1/player` for the audio formats itself, as
//! yt-dlp's `visionos` client, in-process. One request with a cached visitor session, no player
//! JS and no ad wait; it runs where yt-dlp can't (iOS, Android).
//!
//! Formats that need the player JS (a `signatureCipher`, an `n` challenge) are left out; when
//! none are left the resolver falls back to yt-dlp.

pub mod player;
#[cfg(test)]
mod tests;

use crate::backend::{BoxFuture, ExtractRequest, StreamBackend};
use crate::config::ResolverConfig;
use crate::http::http_client;
use crate::probe::probe_info;
use crate::stream::{ResolveError, StreamInfo};
use crate::visitor::{self, VisitorStore};
use parking_lot::Mutex;
use player::{PLAYER_URL, parse_player_response, player_body, player_headers};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// `StreamInfo::source` of what this backend extracts.
pub const SOURCE: &str = "native/visionos";
const PLAYER_TIMEOUT: Duration = Duration::from_secs(15);

pub struct NativeBackend {
    visitor: &'static VisitorStore,
    http: Mutex<(Option<String>, reqwest::Client)>,
    /// The data dir and visitor token behind each stream, for `url_rejected`.
    visitors_used: Mutex<HashMap<Arc<str>, (PathBuf, String)>>,
}

impl NativeBackend {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            visitor: visitor::shared(),
            http: Mutex::new((None, http_client(None))),
            visitors_used: Mutex::new(HashMap::new()),
        })
    }

    fn http(&self, proxy: &Option<String>) -> reqwest::Client {
        let mut g = self.http.lock();
        if g.0 != *proxy {
            *g = (proxy.clone(), http_client(proxy.as_deref()));
        }
        g.1.clone()
    }

    /// Every audio format of `video_id` whose URL plays to the end.
    pub async fn extract_one(&self, video_id: &str, cfg: &ResolverConfig) -> Result<StreamInfo, ResolveError> {
        let id: Arc<str> = Arc::from(video_id);
        let (result, visitor) = resolve(self.visitor, self.http(&cfg.proxy), Arc::new(cfg.clone()), id.clone()).await;
        self.remember(&id, cfg, visitor);
        result
    }

    fn remember(&self, id: &Arc<str>, cfg: &ResolverConfig, visitor: Option<String>) {
        let Some(v) = visitor else { return };
        let mut used = self.visitors_used.lock();
        if used.len() > 2000 {
            used.clear();
        }
        used.insert(id.clone(), (cfg.data_dir.clone(), v));
    }
}

/// The player request, then the last-byte probe. A 403 or a bot check drops the visitor session
/// and tries once more with a fresh one. Returns the session the result came from.
async fn resolve(
    store: &'static VisitorStore,
    http: reqwest::Client,
    cfg: Arc<ResolverConfig>,
    id: Arc<str>,
) -> (Result<StreamInfo, ResolveError>, Option<String>) {
    let mut last = ResolveError::NoAudioFormat;
    for attempt in 0..2 {
        let visitor = match store.get(&cfg.data_dir, &http).await {
            Ok(v) => v,
            Err(e) => return (Err(e), None),
        };
        let t = Instant::now();
        let result = match fetch_player(&http, &id, &visitor).await {
            Ok(info) => probe_info(&http, &info, &cfg).await.map(|()| info),
            Err(e) => Err(e),
        };
        tracing::debug!("native player for {id} took {:?}", t.elapsed());
        match result {
            Ok(info) => return (Ok(info), Some(visitor)),
            Err(e @ (ResolveError::Rejected(_) | ResolveError::Blocked(_))) => {
                let next = if attempt == 0 { "retrying with a new session" } else { "giving up" };
                tracing::info!("{id}: native: {e}; {next}");
                store.rotate(&cfg.data_dir, &visitor);
                last = e;
            }
            Err(e) => return (Err(e), None),
        }
    }
    (Err(last), None)
}

async fn fetch_player(http: &reqwest::Client, id: &str, visitor: &str) -> Result<StreamInfo, ResolveError> {
    let mut req = http.post(PLAYER_URL).timeout(PLAYER_TIMEOUT).json(&player_body(id));
    for (k, v) in player_headers(visitor) {
        req = req.header(k, v);
    }
    let resp = req.send().await.map_err(|e| match e.is_timeout() {
        true => ResolveError::Timeout(PLAYER_TIMEOUT),
        false => e.into(),
    })?;
    let status = resp.status();
    let body = resp.bytes().await?;
    if !status.is_success() {
        let msg: String = String::from_utf8_lossy(&body).chars().take(300).collect();
        let msg = format!("player request answered {status}: {msg}");
        return Err(match status.as_u16() {
            429 => ResolveError::Blocked(msg),
            _ => ResolveError::Extractor(msg),
        });
    }
    let v: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| ResolveError::Extractor(format!("bad player JSON: {e}")))?;
    parse_player_response(&v, id, SOURCE, SystemTime::now())
}

impl StreamBackend for NativeBackend {
    fn name(&self) -> &'static str {
        "native"
    }

    fn enabled(&self, config: &ResolverConfig) -> bool {
        config.native
    }

    fn extract<'a>(&'a self, req: ExtractRequest<'a>) -> BoxFuture<'a, Vec<Result<StreamInfo, ResolveError>>> {
        Box::pin(async move {
            let cfg = Arc::new(req.config.clone());
            let http = self.http(&cfg.proxy);
            let tasks: Vec<_> = req
                .video_ids
                .iter()
                .map(|id| tokio::spawn(resolve(self.visitor, http.clone(), cfg.clone(), id.clone())))
                .collect();
            let mut out = Vec::with_capacity(tasks.len());
            for (id, task) in req.video_ids.iter().zip(tasks) {
                let (result, visitor) = task
                    .await
                    .unwrap_or_else(|e| (Err(ResolveError::Extractor(format!("native task failed: {e}"))), None));
                self.remember(id, &cfg, visitor);
                out.push(result);
            }
            out
        })
    }

    fn url_rejected(&self, info: &StreamInfo) {
        let used = self.visitors_used.lock().remove(&info.video_id);
        if let Some((dir, v)) = used {
            self.visitor.rotate(&dir, &v);
        }
    }
}
