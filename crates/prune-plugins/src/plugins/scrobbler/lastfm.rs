//! Last.fm's Scrobbling API 2.0: signed calls, the desktop auth flow, now playing and scrobbles.
//! <https://www.last.fm/api/desktopauth>, <https://www.last.fm/api/scrobbling>

use super::{Listen, SubmitError};
use md5::{Digest, Md5};
use serde_json::Value;
use std::time::Duration;

/// Pear's Last.fm API key and secret ("registered by @semvis123", scrobbler/index.ts).
pub const PEAR_API_KEY: &str = "04d76faaac8726e60988e14c105d421a";
pub const PEAR_SECRET: &str = "a5d2a36fdf64819290f6982481eaffa2";
pub const DEFAULT_API_ROOT: &str = "https://ws.audioscrobbler.com/2.0/";
/// Last.fm accepts up to 50 scrobbles per `track.scrobble` call.
pub const MAX_BATCH: usize = 50;

/// `api_sig`: every parameter but `format` and `callback`, sorted by name, concatenated as
/// `namevalue`, then the secret, MD5'd to lowercase hex.
pub fn sign(params: &[(String, String)], secret: &str) -> String {
    let mut sorted: Vec<&(String, String)> = params.iter().filter(|(k, _)| k != "format" && k != "callback").collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Md5::new();
    for (k, v) in sorted {
        h.update(k.as_bytes());
        h.update(v.as_bytes());
    }
    h.update(secret.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn p(k: impl Into<String>, v: impl Into<String>) -> (String, String) {
    (k.into(), v.into())
}

/// Parameters of one track, Pear's `postSongDataToAPI` field set, with `suffix` (`[i]`) for
/// batches.
fn track_params(out: &mut Vec<(String, String)>, l: &Listen, suffix: &str, timestamp: bool) {
    out.push(p(format!("track{suffix}"), l.track.clone()));
    out.push(p(format!("artist{suffix}"), l.artist.clone()));
    if let Some(d) = l.duration {
        out.push(p(format!("duration{suffix}"), d.to_string()));
    }
    if let Some(a) = l.album.as_ref().filter(|a| !a.is_empty()) {
        out.push(p(format!("album{suffix}"), a.clone()));
    }
    if timestamp {
        out.push(p(format!("timestamp{suffix}"), l.timestamp.to_string()));
    }
}

/// The signed form for `track.updateNowPlaying`.
pub fn now_playing_params(key: &str, secret: &str, sk: &str, l: &Listen) -> Vec<(String, String)> {
    let mut v = Vec::new();
    track_params(&mut v, l, "", false);
    finish(v, "track.updateNowPlaying", key, secret, Some(sk))
}

/// The signed form for `track.scrobble`: one track plainly, several as `artist[0]`, `track[0]`…
pub fn scrobble_params(key: &str, secret: &str, sk: &str, listens: &[Listen]) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if let [one] = listens {
        track_params(&mut v, one, "", true);
    } else {
        for (i, l) in listens.iter().enumerate() {
            track_params(&mut v, l, &format!("[{i}]"), true);
        }
    }
    finish(v, "track.scrobble", key, secret, Some(sk))
}

fn finish(
    mut v: Vec<(String, String)>,
    method: &str,
    key: &str,
    secret: &str,
    sk: Option<&str>,
) -> Vec<(String, String)> {
    v.push(p("method", method));
    v.push(p("api_key", key));
    if let Some(sk) = sk {
        v.push(p("sk", sk));
    }
    v.push(p("format", "json"));
    let sig = sign(&v, secret);
    v.push(p("api_sig", sig));
    v
}

/// What a Last.fm error code means for a submission.
pub fn classify(code: i64, message: &str) -> SubmitError {
    match code {
        9 => SubmitError::BadSession,
        // Service offline, temporary error, rate limit exceeded.
        11 | 16 | 29 => SubmitError::Retry(format!("Last.fm error {code}: {message}")),
        _ => SubmitError::Drop(format!("Last.fm error {code}: {message}")),
    }
}

#[derive(Clone)]
pub struct LastFm {
    pub http: reqwest::Client,
    pub root: String,
    pub key: String,
    pub secret: String,
}

impl LastFm {
    async fn call(&self, get: bool, params: Vec<(String, String)>) -> Result<Value, SubmitError> {
        let req = if get { self.http.get(&self.root).query(&params) } else { self.http.post(&self.root).form(&params) };
        let resp = req.timeout(Duration::from_secs(20)).send().await.map_err(|e| SubmitError::Retry(e.to_string()))?;
        let status = resp.status();
        let body: Value = match resp.json().await {
            Ok(v) => v,
            Err(_) if status.is_server_error() || status.as_u16() == 429 => {
                return Err(SubmitError::Retry(format!("HTTP {status}")));
            }
            Err(e) => return Err(SubmitError::Drop(format!("HTTP {status}: {e}"))),
        };
        if let Some(code) = body.get("error").and_then(Value::as_i64) {
            return Err(classify(code, body.get("message").and_then(Value::as_str).unwrap_or("")));
        }
        if status.is_server_error() {
            return Err(SubmitError::Retry(format!("HTTP {status}")));
        }
        Ok(body)
    }

    pub async fn now_playing(&self, sk: &str, l: &Listen) -> Result<(), SubmitError> {
        self.call(false, now_playing_params(&self.key, &self.secret, sk, l)).await.map(drop)
    }

    pub async fn scrobble(&self, sk: &str, listens: &[Listen]) -> Result<(), SubmitError> {
        if listens.is_empty() {
            return Ok(());
        }
        self.call(false, scrobble_params(&self.key, &self.secret, sk, listens)).await.map(drop)
    }

    /// `auth.getToken`: an unauthorized request token, good for 60 minutes.
    pub async fn get_token(&self) -> Result<String, SubmitError> {
        let v = self.call(true, finish(Vec::new(), "auth.getToken", &self.key, &self.secret, None)).await?;
        v.get("token")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SubmitError::Drop("no token in response".into()))
    }

    /// Where the user approves `token`.
    pub fn auth_url(&self, token: &str) -> String {
        format!("https://www.last.fm/api/auth/?api_key={}&token={}", self.key, token)
    }

    /// `auth.getSession`: `(session key, user name)` once the user approved the token.
    pub async fn get_session(&self, token: &str) -> Result<(String, String), AuthError> {
        let params = finish(vec![p("token", token)], "auth.getSession", &self.key, &self.secret, None);
        let req = self.http.get(&self.root).query(&params).timeout(Duration::from_secs(20));
        let resp = req.send().await.map_err(|e| AuthError::Failed(e.to_string()))?;
        let v: Value = resp.json().await.map_err(|e| AuthError::Failed(e.to_string()))?;
        if let Some(code) = v.get("error").and_then(Value::as_i64) {
            let msg = v.get("message").and_then(Value::as_str).unwrap_or("").to_owned();
            // 14: "This token has not been authorized" (yet).
            return Err(if code == 14 {
                AuthError::Pending
            } else {
                AuthError::Failed(format!("Last.fm error {code}: {msg}"))
            });
        }
        let s = v.get("session").ok_or_else(|| AuthError::Failed("no session in response".into()))?;
        let key = s.get("key").and_then(Value::as_str).ok_or_else(|| AuthError::Failed("no session key".into()))?;
        let name = s.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
        Ok((key.to_owned(), name))
    }
}

#[derive(Debug, PartialEq)]
pub enum AuthError {
    Pending,
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listen(track: &str, artist: &str, album: Option<&str>, duration: Option<u64>, ts: u64) -> Listen {
        Listen {
            track: track.into(),
            artist: artist.into(),
            album: album.map(Into::into),
            duration,
            timestamp: ts,
            url: String::new(),
        }
    }

    fn get<'a>(v: &'a [(String, String)], k: &str) -> Option<&'a str> {
        v.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn signature_matches_spec() {
        // https://www.last.fm/api/authspec §8: api_key…method…token… + secret, md5.
        // Reference values computed with `md5 -s "api_keyxxxmethodauth.getSessiontokenyyysecret"`.
        let params = vec![
            p("token", "yyy"),
            p("method", "auth.getSession"),
            p("api_key", "xxx"),
            p("format", "json"),
            p("callback", "cb"),
        ];
        assert_eq!(sign(&params, "secret"), "16f6531c029f18b4bef6b36971bbdf4c");
        assert_eq!(sign(&[], ""), "d41d8cd98f00b204e9800998ecf8427e");
    }

    #[test]
    fn scrobble_single_shape_and_signature() {
        let v = scrobble_params("K", "S", "SK", &[listen("Believe", "Cher", None, None, 1_700_000_000)]);
        assert_eq!(get(&v, "method"), Some("track.scrobble"));
        assert_eq!(get(&v, "artist"), Some("Cher"));
        assert_eq!(get(&v, "track"), Some("Believe"));
        assert_eq!(get(&v, "timestamp"), Some("1700000000"));
        assert_eq!(get(&v, "sk"), Some("SK"));
        assert_eq!(get(&v, "format"), Some("json"));
        assert_eq!(get(&v, "album"), None);
        // Sorted by name: api_key, artist, method, sk, timestamp, track; format left out.
        let expected = {
            let mut h = Md5::new();
            h.update(b"api_keyKartistChermethodtrack.scrobbleskSKtimestamp1700000000trackBelieveS");
            h.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        assert_eq!(get(&v, "api_sig"), Some(expected.as_str()));
    }

    #[test]
    fn scrobble_batch_uses_indexed_params() {
        let v = scrobble_params(
            "K",
            "S",
            "SK",
            &[
                listen("Believe", "Cher", None, None, 1_700_000_000),
                listen("T", "B", Some("C"), Some(200), 1_700_000_100),
            ],
        );
        assert_eq!(get(&v, "artist[0]"), Some("Cher"));
        assert_eq!(get(&v, "timestamp[0]"), Some("1700000000"));
        assert_eq!(get(&v, "album[1]"), Some("C"));
        assert_eq!(get(&v, "duration[1]"), Some("200"));
        assert_eq!(get(&v, "artist"), None);
        let sig = get(&v, "api_sig").unwrap().to_owned();
        let without: Vec<_> = v.into_iter().filter(|(k, _)| k != "api_sig").collect();
        assert_eq!(sign(&without, "S"), sig);
    }

    #[test]
    fn now_playing_shape() {
        let v = now_playing_params("K", "S", "SK", &listen("T", "A", Some("Al"), Some(201), 5));
        assert_eq!(get(&v, "method"), Some("track.updateNowPlaying"));
        assert_eq!(get(&v, "duration"), Some("201"));
        assert_eq!(get(&v, "album"), Some("Al"));
        assert_eq!(get(&v, "timestamp"), None);
    }

    #[test]
    fn error_classes() {
        assert_eq!(classify(9, ""), SubmitError::BadSession);
        assert!(matches!(classify(11, ""), SubmitError::Retry(_)));
        assert!(matches!(classify(16, ""), SubmitError::Retry(_)));
        assert!(matches!(classify(29, ""), SubmitError::Retry(_)));
        assert!(matches!(classify(6, ""), SubmitError::Drop(_)));
    }
}
