//! Sources, the built-in providers and their HTTP plumbing. Ported from `providers.go`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::de::DeserializeOwned;

use crate::error::Error;
use crate::lrc::MAX_SOURCE_BYTES;
use crate::types::{Attribution, Lyrics, Provider, Request};

pub(crate) const DEFAULT_USER_AGENT: &str = "prune-lyrics (+https://github.com/bbedward/prune)";

/// Looks up one track. Empty [`Lyrics`] is a miss and gets cached, an error does not.
pub type Fetcher = Arc<dyn Fn(Request) -> BoxFuture<'static, Result<Lyrics, Error>> + Send + Sync>;

/// One provider. The built-in providers are Sources too.
#[derive(Clone)]
pub struct Source {
    pub attribution: Attribution,
    /// Kept for API parity with the Go engine; ranking compares the lyrics themselves.
    pub word_sync: bool,
    pub fetch: Fetcher,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("attribution", &self.attribution)
            .field("word_sync", &self.word_sync)
            .finish_non_exhaustive()
    }
}

/// Supplies [`Source`]s for provider ids that are not built in. Runs on every lookup.
pub type Resolve = Arc<dyn Fn(&Provider) -> Option<Source> + Send + Sync>;

#[derive(Clone, Default)]
pub struct Options {
    /// Where the cache and the choices made with [`crate::Client::choose`] live. `None` = no disk
    /// cache and no choices. Prune passes `prune_core::cache_dir().join("lyrics")`.
    pub cache_dir: Option<PathBuf>,
    /// `""` = `prune-lyrics (+https://github.com/bbedward/prune)`.
    pub user_agent: String,
    /// Stops cached line-synced lyrics from being re-requested for word sync.
    pub disable_upgrade: bool,
    /// Supplies Sources for providers that are not built in. Built-ins win a clash.
    pub resolve: Option<Resolve>,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("cache_dir", &self.cache_dir)
            .field("user_agent", &self.user_agent)
            .field("disable_upgrade", &self.disable_upgrade)
            .field("resolve", &self.resolve.is_some())
            .finish()
    }
}

/// The HTTP side every built-in provider shares.
pub(crate) struct Http {
    client: reqwest::Client,
    pub(crate) user_agent: String,
    /// Tests send every request to a local server instead of the provider's host.
    #[cfg(test)]
    pub(crate) origin: parking_lot::Mutex<Option<String>>,
}

/// Go's url.QueryEscape.
fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Go's url.Values.Encode: keys sorted, then '+' (spaces) sent as %20, because KuGou's search
/// finds nothing for "a - b" when the spaces are sent as '+'.
pub(crate) fn encode_query(query: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = query.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted
        .iter()
        .map(|(k, v)| format!("{}={}", query_escape(k), query_escape(v)))
        .collect::<Vec<_>>()
        .join("&")
        .replace('+', "%20")
}

pub(crate) fn q(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Betterlyrics answers 401 for a track its server has not cached yet, which another client can
/// change at any time. Only a transient status is worth reporting as an error.
pub(crate) fn classify_status(code: u16) -> Error {
    match code {
        401 => Error::Uncached,
        404 | 403 | 410 => Error::NotFound,
        _ => Error::Status(code),
    }
}

fn same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme() == b.scheme() && a.host_str() == b.host_str() && a.port() == b.port()
}

fn http_error(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        return Error::Timeout(e.to_string());
    }
    let mut message = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(inner) = source {
        message = format!("{message}: {inner}");
        source = inner.source();
    }
    Error::Http(message)
}

impl Http {
    pub(crate) fn new(user_agent: &str) -> Self {
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            let previous = attempt.previous();
            let refuse =
                previous.len() >= 5 || previous.first().is_none_or(|origin| !same_origin(origin, attempt.url()));
            if refuse { attempt.error("refusing lyrics redirect") } else { attempt.follow() }
        });
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .pool_idle_timeout(Duration::from_secs(90))
            .redirect(policy)
            .build()
            .unwrap_or_default();
        Http {
            client,
            user_agent: if user_agent.is_empty() { DEFAULT_USER_AGENT.to_string() } else { user_agent.to_string() },
            #[cfg(test)]
            origin: parking_lot::Mutex::new(None),
        }
    }

    fn url(&self, endpoint: &str) -> String {
        #[cfg(test)]
        if let Some(origin) = self.origin.lock().as_ref()
            && let Some(rest) = endpoint.split_once("://").map(|(_, rest)| rest)
        {
            let path = rest.find('/').map_or("", |i| &rest[i..]);
            return format!("{origin}{path}");
        }
        endpoint.to_string()
    }

    /// GET `endpoint?query` with a timeout covering the whole exchange.
    pub(crate) async fn get(
        &self,
        endpoint: &str,
        query: &[(String, String)],
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        let url = format!("{}?{}", self.url(endpoint), encode_query(query));
        let request = self.client.get(url);
        self.send(request, timeout).await
    }

    pub(crate) async fn post_json(
        &self,
        endpoint: &str,
        body: Vec<u8>,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        let mut request = self.client.post(self.url(endpoint)).header("Content-Type", "application/json").body(body);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.send(request, timeout).await
    }

    async fn send(&self, request: reqwest::RequestBuilder, timeout: Duration) -> Result<Vec<u8>, Error> {
        let request = request.header("User-Agent", &self.user_agent).header("Accept", "application/json");
        let exchange = async {
            let mut response = request.send().await.map_err(http_error)?;
            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                return Err(classify_status(status));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(http_error)? {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_SOURCE_BYTES {
                    return Err(Error::TooLarge);
                }
            }
            Ok(body)
        };
        match tokio::time::timeout(timeout, exchange).await {
            Ok(result) => result,
            Err(_) => Err(Error::Timeout("context deadline exceeded".into())),
        }
    }

    pub(crate) async fn get_json<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        query: &[(String, String)],
        timeout: Duration,
    ) -> Result<T, Error> {
        let body = self.get(endpoint, query, timeout).await?;
        decode_json(&body)
    }
}

pub(crate) fn decode_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|e| Error::InvalidResponse(e.to_string()))
}

/// Treats JSON null as the field's zero value, as Go's encoding/json does.
pub(crate) fn nullable<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

use serde::Deserialize;

fn fetcher<F, Fut>(http: &Arc<Http>, f: F) -> Fetcher
where
    F: Fn(Arc<Http>, Request) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Lyrics, Error>> + Send + 'static,
{
    let http = http.clone();
    Arc::new(move |req| Box::pin(f(http.clone(), req)))
}

/// A new built-in is a fetch function plus a row here. LRCLIB has word sync too rarely.
pub(crate) fn builtins(http: &Arc<Http>) -> HashMap<Provider, Source> {
    let attribution = |name: &str, url: &str, text: &str| Attribution {
        name: name.into(),
        url: url.into(),
        text: text.into(),
        ..Default::default()
    };
    HashMap::from([
        (
            Provider::BETTER_LYRICS,
            Source {
                attribution: attribution("Better Lyrics", "https://betterlyrics.org", ""),
                word_sync: true,
                fetch: fetcher(http, |http, req| async move { crate::betterlyrics::fetch(&http, &req).await }),
            },
        ),
        (
            Provider::UNISON,
            Source {
                attribution: attribution("Unison", crate::unison::UNISON_SITE, "Lyrics from Unison"),
                word_sync: true,
                fetch: fetcher(http, |http, req| async move { crate::unison::fetch(&http, &req).await }),
            },
        ),
        (
            Provider::LYRICS_PLUS,
            Source {
                attribution: attribution("LyricsPlus", "https://github.com/ibratabian17/lyricsplus", ""),
                word_sync: true,
                fetch: fetcher(http, |http, req| async move { crate::lyricsplus::fetch(&http, &req).await }),
            },
        ),
        (
            Provider::KUGOU,
            Source {
                attribution: attribution("KuGou", "https://www.kugou.com", ""),
                word_sync: true,
                fetch: fetcher(http, |http, req| async move { crate::kugou::fetch(&http, &req).await }),
            },
        ),
        (
            Provider::LRCLIB,
            Source {
                attribution: attribution("LRCLIB", "https://lrclib.net", ""),
                word_sync: false,
                fetch: fetcher(http, |http, req| async move { crate::lrclib::fetch(&http, &req).await }),
            },
        ),
        (
            Provider::YOUTUBE_MUSIC,
            Source {
                attribution: attribution("YouTube Music", "https://music.youtube.com", ""),
                word_sync: false,
                fetch: fetcher(http, |http, req| async move { crate::youtubemusic::fetch(&http, &req).await }),
            },
        ),
    ])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    pub(crate) struct Reply {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Reply {
        pub(crate) fn ok(body: impl Into<Vec<u8>>) -> Self {
            Reply { status: 200, headers: Vec::new(), body: body.into() }
        }
    }

    pub(crate) struct Seen {
        pub path: String,
        pub query: String,
        pub user_agent: String,
    }

    /// A tiny HTTP/1.1 server answering each request with `handler`. Returns its origin.
    pub(crate) async fn serve(handler: Arc<dyn Fn(&Seen) -> Reply + Send + Sync>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut data = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !data.windows(4).any(|w| w == b"\r\n\r\n") {
                        let Ok(n) = socket.read(&mut buf).await else { return };
                        if n == 0 {
                            return;
                        }
                        data.extend_from_slice(&buf[..n]);
                    }
                    let head = String::from_utf8_lossy(&data).into_owned();
                    let target = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let (path, query) =
                        target.split_once('?').map_or((target.clone(), String::new()), |(p, q)| (p.into(), q.into()));
                    let user_agent = head
                        .lines()
                        .find_map(|l| l.strip_prefix("user-agent: ").or_else(|| l.strip_prefix("User-Agent: ")))
                        .unwrap_or("")
                        .to_string();
                    let reply = handler(&Seen { path, query, user_agent });
                    let mut response = format!(
                        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        reply.status,
                        reply.body.len()
                    );
                    for (k, v) in &reply.headers {
                        response += &format!("{k}: {v}\r\n");
                    }
                    response += "\r\n";
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.write_all(&reply.body).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        origin
    }

    fn query_value(query: &str, key: &str) -> String {
        query.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}="))).unwrap_or("").to_string()
    }

    #[tokio::test]
    async fn get() {
        let elsewhere = serve(Arc::new(|_| Reply::ok("{}"))).await;
        let target = elsewhere.clone();
        let server = serve(Arc::new(move |seen| match query_value(&seen.query, "case").as_str() {
            "agent" => Reply::ok(seen.user_agent.clone()),
            "query" => Reply::ok(seen.query.clone()),
            "large" => Reply::ok(vec![b'x'; MAX_SOURCE_BYTES + 1]),
            "redirect" => Reply { status: 302, headers: vec![("Location".into(), target.clone())], body: Vec::new() },
            "unavailable" => Reply { status: 503, headers: Vec::new(), body: Vec::new() },
            _ => Reply::ok(""),
        }))
        .await;
        let http = Http::new("test-agent");
        let get = |case: &str| {
            let query = q(&[("case", case)]);
            let server = server.clone();
            let http = &http;
            async move { http.get(&server, &query, Duration::from_secs(1)).await }
        };
        assert_eq!(get("agent").await.unwrap(), b"test-agent");
        let body = http.get(&server, &q(&[("case", "query"), ("q", "a - b")]), Duration::from_secs(1)).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("q=a%20-%20b"), "query = {}", String::from_utf8_lossy(&body));
        assert_eq!(get("large").await.unwrap_err(), Error::TooLarge);
        assert!(get("redirect").await.is_err(), "followed a redirect to another host");
        assert_eq!(get("unavailable").await.unwrap_err(), Error::Status(503));
    }

    #[test]
    fn miss_statuses_are_not_errors() {
        for (status, want_miss) in [(404, true), (401, true), (403, true), (429, false), (500, false)] {
            assert_eq!(classify_status(status).is_not_found(), want_miss, "status {status}");
        }
    }
}
