//! The InnerTube client every call goes through (`youtubei/v1/<endpoint>`), plus the Android
//! app's client for timed lyrics.
//!
//! It acts like the music.youtube.com web app (`WEB_REMIX`): the client version, visitor id and
//! (when signed in) session index come from the page's `ytcfg`, fetched once and refreshed when
//! the cookies change. Authenticated requests carry the cookies and a SAPISIDHASH header.

use crate::auth::{Cookies, ORIGIN, unix_now};
use crate::error::{Error, Result};
use parking_lot::RwLock;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

pub const API_BASE: &str = "https://music.youtube.com/youtubei/v1/";
/// Used until the live page tells us the current one.
pub const FALLBACK_CLIENT_VERSION: &str = "1.20261208.11.00";
pub const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";
/// Accepts the EU cookie consent so the API answers instead of redirecting.
const CONSENT_COOKIE: &str = "SOCS=CAISAiAD";
/// The Android app's client: the only one that returns timed lyrics.
const ANDROID_MUSIC_VERSION: &str = "7.21.50";

/// What the music.youtube.com page tells us about the session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ytcfg {
    pub client_version: String,
    pub visitor_data: Option<String>,
    pub logged_in: bool,
    /// `X-Goog-AuthUser`: which signed-in Google account of the browser this is.
    pub session_index: Option<String>,
    /// `X-Goog-PageId`: set when a brand account / secondary channel is selected.
    pub page_id: Option<String>,
    /// False for the built-in fallback used when the page couldn't be fetched.
    pub from_page: bool,
}

impl Ytcfg {
    pub fn parse(html: &str) -> Ytcfg {
        let page_id = cfg_str(html, "DELEGATED_SESSION_ID").or_else(|| {
            // datasyncId is "<channel>||<user>" for a secondary channel, "<user>||" otherwise.
            let ds = cfg_str(html, "DATASYNC_ID")?;
            let (a, b) = ds.split_once("||")?;
            (!b.is_empty()).then(|| a.to_owned())
        });
        Ytcfg {
            client_version: cfg_str(html, "INNERTUBE_CLIENT_VERSION")
                .unwrap_or_else(|| FALLBACK_CLIENT_VERSION.to_owned()),
            visitor_data: cfg_str(html, "VISITOR_DATA"),
            logged_in: html.contains("\"LOGGED_IN\":true"),
            session_index: cfg_str(html, "SESSION_INDEX"),
            page_id,
            from_page: true,
        }
    }

    fn fallback() -> Ytcfg {
        Ytcfg {
            client_version: FALLBACK_CLIENT_VERSION.to_owned(),
            ..Default::default()
        }
    }
}

fn cfg_str(html: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let start = html.find(&pat)? + pat.len();
    let end = html[start..].find('"')? + start;
    let v = &html[start..end];
    (!v.is_empty()).then(|| v.to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    /// Send cookies when signed in (personalized reads).
    IfSignedIn,
    /// Fail with [`Error::NotSignedIn`] without cookies (writes, account).
    Required,
    /// Never send cookies.
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientKind {
    WebRemix,
    AndroidMusic,
}

pub struct InnerTube {
    http: reqwest::Client,
    hl: String,
    gl: String,
    cookies: RwLock<Option<Arc<Cookies>>>,
    cfg: Mutex<Option<Ytcfg>>,
}

impl InnerTube {
    pub fn new(http: reqwest::Client, hl: &str, gl: &str, cookies: Option<Cookies>) -> Self {
        Self {
            http,
            hl: hl.to_owned(),
            gl: gl.to_owned(),
            cookies: RwLock::new(cookies.map(Arc::new)),
            cfg: Mutex::new(None),
        }
    }

    pub fn cookies(&self) -> Option<Arc<Cookies>> {
        self.cookies.read().clone()
    }

    /// Swaps the cookies and forgets the page config so the next request re-reads it.
    pub async fn set_cookies(&self, cookies: Option<Cookies>) {
        *self.cookies.write() = cookies.map(Arc::new);
        *self.cfg.lock().await = None;
    }

    /// The page config, fetched on first use. A failed fetch falls back to defaults (and is
    /// retried next time) rather than failing the request.
    pub async fn ytcfg(&self) -> Ytcfg {
        let mut guard = self.cfg.lock().await;
        if let Some(c) = &*guard {
            return c.clone();
        }
        match self.fetch_ytcfg().await {
            Ok(c) => {
                *guard = Some(c.clone());
                c
            }
            Err(e) => {
                tracing::warn!("ytm: could not read music.youtube.com config: {e}");
                Ytcfg::fallback()
            }
        }
    }

    /// Re-reads the page config now (after a cookie change), failing on network errors.
    pub async fn reload_ytcfg(&self) -> Result<Ytcfg> {
        let mut guard = self.cfg.lock().await;
        let c = self.fetch_ytcfg().await?;
        *guard = Some(c.clone());
        Ok(c)
    }

    async fn fetch_ytcfg(&self) -> Result<Ytcfg> {
        let cookie = match self.cookies() {
            Some(c) => format!("{}; {CONSENT_COOKIE}", c.header()),
            None => CONSENT_COOKIE.to_owned(),
        };
        let resp = self
            .http
            .get(format!("{ORIGIN}/"))
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .header(reqwest::header::COOKIE, cookie)
            .header(
                reqwest::header::ACCEPT_LANGUAGE,
                format!("{},en;q=0.8", self.hl),
            )
            .send()
            .await?;
        let status = resp.status();
        let html = resp.text().await?;
        if !status.is_success() {
            return Err(Error::Http {
                status: status.as_u16(),
                message: "music.youtube.com page".into(),
            });
        }
        Ok(Ytcfg::parse(&html))
    }

    /// Builds (without sending) an InnerTube POST. Split out so request shape can be tested.
    pub fn build(
        &self,
        cfg: &Ytcfg,
        client: ClientKind,
        endpoint: &str,
        body: Value,
        cookies: Option<&Cookies>,
        now: u64,
    ) -> Result<reqwest::Request> {
        let url = format!("{API_BASE}{endpoint}?prettyPrint=false");
        let mut body = match body {
            Value::Object(m) => m,
            Value::Null => serde_json::Map::new(),
            _ => return Err(Error::Parse("request body must be an object".into())),
        };
        let mut req = self
            .http
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        match client {
            ClientKind::WebRemix => {
                let mut c = json!({
                    "clientName": "WEB_REMIX",
                    "clientVersion": cfg.client_version,
                    "hl": self.hl,
                    "gl": self.gl,
                    "platform": "DESKTOP",
                    "userAgent": USER_AGENT,
                    "originalUrl": format!("{ORIGIN}/"),
                });
                if let Some(v) = &cfg.visitor_data {
                    c["visitorData"] = json!(v);
                    req = req.header("X-Goog-Visitor-Id", v);
                }
                let mut user = json!({ "lockedSafetyMode": false });
                if cookies.is_some()
                    && let Some(p) = &cfg.page_id
                {
                    user["onBehalfOfUser"] = json!(p);
                }
                body.insert(
                    "context".into(),
                    json!({ "client": c, "user": user, "request": { "useSsl": true } }),
                );
                req = req
                    .header(reqwest::header::USER_AGENT, USER_AGENT)
                    .header(reqwest::header::ORIGIN, ORIGIN)
                    .header("X-Origin", ORIGIN)
                    .header(reqwest::header::REFERER, format!("{ORIGIN}/"))
                    .header("X-Youtube-Client-Name", "67")
                    .header("X-Youtube-Client-Version", &cfg.client_version);
                match cookies {
                    Some(ck) => {
                        let auth = ck.authorization(now, ORIGIN).ok_or(Error::NotSignedIn)?;
                        req = req
                            .header(
                                reqwest::header::COOKIE,
                                format!("{}; {CONSENT_COOKIE}", ck.header()),
                            )
                            .header(reqwest::header::AUTHORIZATION, auth)
                            .header(
                                "X-Goog-AuthUser",
                                cfg.session_index.as_deref().unwrap_or("0"),
                            );
                        if let Some(p) = &cfg.page_id {
                            req = req.header("X-Goog-PageId", p);
                        }
                    }
                    None => req = req.header(reqwest::header::COOKIE, CONSENT_COOKIE),
                }
            }
            ClientKind::AndroidMusic => {
                body.insert(
                    "context".into(),
                    json!({ "client": {
                        "clientName": "ANDROID_MUSIC",
                        "clientVersion": ANDROID_MUSIC_VERSION,
                        "androidSdkVersion": 34,
                        "osName": "Android",
                        "osVersion": "14",
                        "hl": self.hl,
                        "gl": self.gl,
                    }}),
                );
                req = req
                    .header(
                        reqwest::header::USER_AGENT,
                        format!("com.google.android.apps.youtube.music/{ANDROID_MUSIC_VERSION} (Linux; U; Android 14) gzip"),
                    )
                    .header("X-Youtube-Client-Name", "21")
                    .header("X-Youtube-Client-Version", ANDROID_MUSIC_VERSION);
            }
        }
        Ok(req.json(&Value::Object(body)).build()?)
    }

    /// POSTs to `youtubei/v1/<endpoint>` and returns the JSON.
    pub async fn post(
        &self,
        client: ClientKind,
        endpoint: &str,
        body: Value,
        auth: Auth,
    ) -> Result<Value> {
        let cookies = match auth {
            Auth::Never => None,
            Auth::IfSignedIn => self.cookies(),
            Auth::Required => Some(self.cookies().ok_or(Error::NotSignedIn)?),
        };
        let cookies = if client == ClientKind::AndroidMusic {
            None
        } else {
            cookies
        };
        let cfg = self.ytcfg().await;
        let req = self.build(&cfg, client, endpoint, body, cookies.as_deref(), unix_now())?;
        let resp = self.http.execute(req).await?;
        let status = resp.status();
        let text = resp.text().await?;
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let message = value["error"]["message"].as_str().unwrap_or("").to_owned();
            return Err(match status.as_u16() {
                401 => Error::NotSignedIn,
                404 => Error::NotFound(if message.is_empty() {
                    endpoint.to_owned()
                } else {
                    message
                }),
                s => Error::Http { status: s, message },
            });
        }
        if value.is_null() {
            return Err(Error::Parse(format!("{endpoint}: response is not JSON")));
        }
        self.learn_visitor(&value).await;
        Ok(value)
    }

    /// Without a page config the first response's visitor id is kept, since continuations only
    /// work with the visitor id that started them.
    async fn learn_visitor(&self, v: &Value) {
        let Some(vd) = v["responseContext"]["visitorData"].as_str() else {
            return;
        };
        let mut guard = self.cfg.lock().await;
        match &mut *guard {
            Some(c) => {
                if c.visitor_data.is_none() {
                    c.visitor_data = Some(vd.to_owned());
                }
            }
            None => {
                *guard = Some(Ytcfg {
                    visitor_data: Some(vd.to_owned()),
                    ..Ytcfg::fallback()
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it() -> InnerTube {
        InnerTube::new(reqwest::Client::new(), "en", "US", None)
    }

    fn header<'a>(r: &'a reqwest::Request, k: &str) -> Option<&'a str> {
        r.headers().get(k).map(|v| v.to_str().unwrap())
    }

    fn body(r: &reqwest::Request) -> Value {
        serde_json::from_slice(r.body().unwrap().as_bytes().unwrap()).unwrap()
    }

    #[test]
    fn ytcfg_parse() {
        let html = include_str!("../tests/fixtures/ytcfg_signed_in.html");
        let c = Ytcfg::parse(html);
        assert_eq!(c.client_version, "1.20261208.11.00");
        assert_eq!(c.visitor_data.as_deref(), Some("CgtWSVNJVE9SKgE%3D"));
        assert!(c.logged_in);
        assert_eq!(c.session_index.as_deref(), Some("1"));
        assert_eq!(c.page_id.as_deref(), Some("112233445566778899000"));
        let anon = Ytcfg::parse(r#"{"LOGGED_IN":false,"INNERTUBE_CLIENT_VERSION":"1.2"}"#);
        assert!(!anon.logged_in);
        assert_eq!(anon.page_id, None);
    }

    #[test]
    fn anonymous_request_shape() {
        let cfg = Ytcfg {
            client_version: "1.20261208.11.00".into(),
            visitor_data: Some("VD".into()),
            ..Default::default()
        };
        let r = it()
            .build(
                &cfg,
                ClientKind::WebRemix,
                "browse",
                json!({"browseId": "FEmusic_home"}),
                None,
                1,
            )
            .unwrap();
        assert_eq!(
            r.url().as_str(),
            "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false"
        );
        assert_eq!(header(&r, "x-youtube-client-name"), Some("67"));
        assert_eq!(header(&r, "x-goog-visitor-id"), Some("VD"));
        assert_eq!(header(&r, "cookie"), Some(CONSENT_COOKIE));
        assert!(header(&r, "authorization").is_none());
        let b = body(&r);
        assert_eq!(b["browseId"], "FEmusic_home");
        assert_eq!(b["context"]["client"]["clientName"], "WEB_REMIX");
        assert_eq!(b["context"]["client"]["clientVersion"], "1.20261208.11.00");
        assert_eq!(b["context"]["client"]["visitorData"], "VD");
        assert_eq!(b["context"]["client"]["hl"], "en");
    }

    #[test]
    fn authenticated_request_shape() {
        let ck = Cookies::from_header("SID=s; SAPISID=abc; __Secure-3PAPISID=abc3").unwrap();
        let cfg = Ytcfg {
            client_version: "1.2".into(),
            logged_in: true,
            session_index: Some("2".into()),
            page_id: Some("PAGE".into()),
            ..Default::default()
        };
        let r = it()
            .build(
                &cfg,
                ClientKind::WebRemix,
                "like/like",
                json!({"target": {"videoId": "x"}}),
                Some(&ck),
                1_700_000_000,
            )
            .unwrap();
        assert_eq!(header(&r, "origin"), Some(ORIGIN));
        assert_eq!(header(&r, "x-origin"), Some(ORIGIN));
        assert_eq!(header(&r, "x-goog-authuser"), Some("2"));
        assert_eq!(header(&r, "x-goog-pageid"), Some("PAGE"));
        assert_eq!(
            header(&r, "cookie"),
            Some("SID=s; SAPISID=abc; __Secure-3PAPISID=abc3; SOCS=CAISAiAD")
        );
        let auth = header(&r, "authorization").unwrap();
        assert_eq!(auth, ck.authorization(1_700_000_000, ORIGIN).unwrap());
        assert!(
            auth.starts_with("SAPISIDHASH 1700000000_")
                && auth.contains(" SAPISID3PHASH 1700000000_")
        );
        let b = body(&r);
        assert_eq!(b["target"]["videoId"], "x");
        assert_eq!(b["context"]["user"]["onBehalfOfUser"], "PAGE");
    }

    #[test]
    fn default_auth_user_is_zero() {
        let ck = Cookies::from_header("SAPISID=abc").unwrap();
        let r = it()
            .build(
                &Ytcfg::fallback(),
                ClientKind::WebRemix,
                "account/account_menu",
                json!({}),
                Some(&ck),
                5,
            )
            .unwrap();
        assert_eq!(header(&r, "x-goog-authuser"), Some("0"));
        assert!(header(&r, "x-goog-pageid").is_none());
    }

    #[test]
    fn android_request_shape() {
        let r = it()
            .build(
                &Ytcfg::fallback(),
                ClientKind::AndroidMusic,
                "browse",
                json!({"browseId": "MPLYt_x"}),
                None,
                1,
            )
            .unwrap();
        let b = body(&r);
        assert_eq!(b["context"]["client"]["clientName"], "ANDROID_MUSIC");
        assert!(
            header(&r, "user-agent")
                .unwrap()
                .starts_with("com.google.android.apps.youtube.music/")
        );
    }

    #[tokio::test]
    async fn required_auth_without_cookies_fails_fast() {
        let e = it()
            .post(ClientKind::WebRemix, "like/like", json!({}), Auth::Required)
            .await
            .unwrap_err();
        assert!(matches!(e, Error::NotSignedIn));
    }
}
