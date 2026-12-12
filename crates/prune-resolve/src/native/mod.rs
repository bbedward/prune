//! The native backend: asks InnerTube's `/youtubei/v1/player` for the audio formats itself,
//! in-process, as the yt-dlp clients that need no player JS and no PO token ([`player::CLIENTS`]:
//! `visionos`, then `ios_producer`). A request each with a cached visitor session and no ad wait;
//! it runs where yt-dlp can't (iOS, Android).
//!
//! Formats that need the player JS (a `signatureCipher`, an `n` challenge) are left out. When
//! YouTube asks for a sign-in (its bot check, which data-centre IPs get, or an age gate) and the
//! user is signed in, the clients are asked again with their cookies. Only then is it
//! [`ResolveError::Blocked`]; elsewhere the resolver falls back to yt-dlp.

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
use player::{CLIENTS, Client, PLAYER_URL, parse_player_response, player_body, player_headers};
use prune_ytm::auth::{Cookies, unix_now};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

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

    /// [`extract_one`](Self::extract_one) as `client` alone, signed in with `cfg.cookies_file` or
    /// not: to see which clients work.
    pub async fn extract_as(
        &self,
        client: &'static Client,
        video_id: &str,
        cfg: &ResolverConfig,
        signed_in: bool,
    ) -> Result<StreamInfo, ResolveError> {
        let cookies = match signed_in {
            true => Some(
                cfg.cookies_file
                    .as_deref()
                    .and_then(load_cookies)
                    .ok_or_else(|| ResolveError::LoginRequired("no signed-in cookies in the cookies file".into()))?,
            ),
            false => None,
        };
        let http = self.http(&cfg.proxy);
        attempt(self.visitor, &http, cfg, video_id, client, cookies.as_ref()).await.map(|(info, _)| info)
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

/// The signed-in session in `cfg.cookies_file`: a Netscape `cookies.txt`, or a `Cookie:` header
/// (what prune-ytm keeps in `ytm-cookies.txt`).
fn load_cookies(path: &Path) -> Option<Cookies> {
    let text = std::fs::read_to_string(path).ok()?;
    let cookies = match text.contains('\t') {
        true => Cookies::from_netscape(&text),
        false => Cookies::from_header(text.trim()),
    };
    cookies.map_err(|e| tracing::warn!("{}: {e}", path.display())).ok()
}

/// Asks each client in turn until one gives a URL that plays to the end: anonymously, then signed
/// in when YouTube asked for a sign-in and there are `cookies`. An error about the video itself
/// stops it; a bot check is the error only once every attempt has failed.
async fn first_working<T, F, Fut>(cookies: bool, mut attempt: F) -> Result<T, ResolveError>
where
    F: FnMut(&'static Client, bool) -> Fut,
    Fut: Future<Output = Result<T, ResolveError>>,
{
    let mut blocked = None;
    let mut last = ResolveError::NoAudioFormat;
    for signed_in in [false, true] {
        let wants_sign_in = blocked.is_some() || matches!(last, ResolveError::LoginRequired(_));
        if signed_in && !(cookies && wants_sign_in) {
            break;
        }
        for client in CLIENTS {
            match attempt(client, signed_in).await {
                Ok(v) => return Ok(v),
                Err(e @ ResolveError::Blocked(_)) => blocked = Some(e),
                // Every client gets the same age gate; signed in might get past it.
                Err(e @ ResolveError::LoginRequired(_)) => {
                    last = e;
                    break;
                }
                Err(e) if e.is_permanent() => return Err(e),
                Err(e) => last = e,
            }
        }
    }
    Err(blocked.unwrap_or(last))
}

/// The clients in turn ([`first_working`]). Returns the visitor session the result came from.
async fn resolve(
    store: &'static VisitorStore,
    http: reqwest::Client,
    cfg: Arc<ResolverConfig>,
    id: Arc<str>,
) -> (Result<StreamInfo, ResolveError>, Option<String>) {
    let cookies = cfg.cookies_file.as_deref().and_then(load_cookies);
    let result = first_working(cookies.is_some(), |client, signed_in| {
        let cookies = cookies.as_ref().filter(|_| signed_in);
        attempt(store, &http, &cfg, &id, client, cookies)
    })
    .await;
    match result {
        Ok((info, visitor)) => (Ok(info), Some(visitor)),
        Err(e) => (Err(e), None),
    }
}

/// One client: the player request, then the last-byte probe. A 403 drops the visitor session and
/// tries once more with a fresh one; a bot check drops it too, for the next client.
async fn attempt(
    store: &'static VisitorStore,
    http: &reqwest::Client,
    cfg: &ResolverConfig,
    id: &str,
    client: &'static Client,
    cookies: Option<&Cookies>,
) -> Result<(StreamInfo, String), ResolveError> {
    let label = format!("{}{}", client.source, if cookies.is_some() { " (signed in)" } else { "" });
    let mut retried = false;
    loop {
        let visitor = store.get(&cfg.data_dir, http).await?;
        let t = Instant::now();
        let result = match fetch_player(http, client, id, &visitor, cookies).await {
            Ok(info) => probe_info(http, &info, cfg).await.map(|()| info),
            Err(e) => Err(e),
        };
        tracing::debug!("{id}: {label} took {:?}", t.elapsed());
        match result {
            Ok(info) => return Ok((info, visitor)),
            Err(e @ (ResolveError::Rejected(_) | ResolveError::Blocked(_))) => {
                tracing::info!("{id}: {label}: {e}");
                store.rotate(&cfg.data_dir, &visitor);
                if retried || matches!(e, ResolveError::Blocked(_)) {
                    return Err(e);
                }
                retried = true;
            }
            Err(e) => {
                tracing::debug!("{id}: {label}: {e}");
                return Err(e);
            }
        }
    }
}

async fn fetch_player(
    http: &reqwest::Client,
    client: &Client,
    id: &str,
    visitor: &str,
    cookies: Option<&Cookies>,
) -> Result<StreamInfo, ResolveError> {
    let mut req = http.post(PLAYER_URL).timeout(PLAYER_TIMEOUT).json(&player_body(client, id));
    for (k, v) in player_headers(client, visitor, cookies, unix_now()) {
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
    parse_player_response(&v, id, client, SystemTime::now())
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
