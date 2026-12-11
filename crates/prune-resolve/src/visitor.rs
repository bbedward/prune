//! A reusable anonymous YouTube visitor session, shared by both backends.
//!
//! yt-dlp normally downloads the ~1.5 MB watch page on every call just to learn a `visitorData`
//! token (≈0.8 s). We fetch one from the tiny `sw.js_data` endpoint (≈0.1 s), keep it on disk, and
//! send it with the native backend's player requests, or pass it to yt-dlp with
//! `youtube:visitor_data=…;player_skip=webpage,…`, which cuts a resolve to ≈0.45 s.
//!
//! YouTube buckets visitors: some sessions get URLs that stop at ~1 MiB unless a PO token is sent.
//! The backends probe every URL past that point and rotate the session when it fails.

use crate::stream::{ResolveError, unix_secs};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const FILE: &str = "yt-dlp-visitor.json";
/// Start a new session after this long even if the old one still works.
pub const MAX_AGE: Duration = Duration::from_secs(12 * 3600);
const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Visitor {
    pub data: String,
    pub created: u64,
}

/// The store both backends use, so a session one of them rotates is gone for the other too.
pub(crate) fn shared() -> &'static VisitorStore {
    static STORE: std::sync::OnceLock<VisitorStore> = std::sync::OnceLock::new();
    STORE.get_or_init(VisitorStore::default)
}

#[derive(Default)]
pub struct VisitorStore {
    cur: parking_lot::Mutex<Option<(PathBuf, Visitor)>>,
    fetch: tokio::sync::Mutex<()>,
}

impl VisitorStore {
    /// A visitor token for `data_dir`, fetching a new one if there is none or it is too old.
    pub async fn get(&self, data_dir: &Path, http: &reqwest::Client) -> Result<String, ResolveError> {
        if let Some(v) = self.cached(data_dir) {
            return Ok(v);
        }
        let _g = self.fetch.lock().await;
        if let Some(v) = self.cached(data_dir) {
            return Ok(v);
        }
        let data = fetch_visitor_data(http).await?;
        let v = Visitor { data: data.clone(), created: unix_secs(SystemTime::now()) };
        if let Ok(bytes) = serde_json::to_vec(&v) {
            let _ = std::fs::create_dir_all(data_dir);
            let _ = std::fs::write(data_dir.join(FILE), bytes);
        }
        *self.cur.lock() = Some((data_dir.to_path_buf(), v));
        tracing::debug!("new YouTube visitor session");
        Ok(data)
    }

    fn cached(&self, data_dir: &Path) -> Option<String> {
        let mut cur = self.cur.lock();
        if cur.as_ref().is_none_or(|(d, _)| d != data_dir) {
            *cur = std::fs::read(data_dir.join(FILE))
                .ok()
                .and_then(|b| serde_json::from_slice::<Visitor>(&b).ok())
                .map(|v| (data_dir.to_path_buf(), v));
        }
        let (_, v) = cur.as_ref()?;
        let age = unix_secs(SystemTime::now()).saturating_sub(v.created);
        (age < MAX_AGE.as_secs() && !v.data.is_empty()).then(|| v.data.clone())
    }

    /// Drops `data` if it is still the current session (it got throttled or blocked).
    pub fn rotate(&self, data_dir: &Path, data: &str) {
        let mut cur = self.cur.lock();
        if cur.as_ref().is_some_and(|(d, v)| d == data_dir && v.data == data) {
            *cur = None;
            let _ = std::fs::remove_file(data_dir.join(FILE));
            tracing::info!("rotating YouTube visitor session");
        }
    }
}

async fn fetch_visitor_data(http: &reqwest::Client) -> Result<String, ResolveError> {
    let sw = async {
        let text = http
            .get("https://www.youtube.com/sw.js_data")
            .header("User-Agent", BROWSER_UA)
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        parse_sw_js_data(&text).ok_or_else(|| ResolveError::Network("no visitor data in sw.js_data".into()))
    };
    match sw.await {
        Ok(v) => Ok(v),
        Err(e) => {
            tracing::debug!("sw.js_data failed ({e}); falling back to the home page");
            let html = http
                .get("https://www.youtube.com/")
                .header("User-Agent", BROWSER_UA)
                .timeout(Duration::from_secs(15))
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            parse_page_visitor_data(&html).ok_or_else(|| ResolveError::Network("no visitor data on youtube.com".into()))
        }
    }
}

/// `sw.js_data` is `)]}'` + JSON; the token is the first string that looks like one
/// (base64url protobuf starting `Cg`), currently at `[0][2][0][0][13]`.
pub fn parse_sw_js_data(text: &str) -> Option<String> {
    let json = text.trim_start().trim_start_matches(")]}'").trim_start();
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if let Some(s) = v.pointer("/0/2/0/0/13").and_then(|s| s.as_str()).filter(|s| looks_like_visitor(s)) {
        return Some(s.to_owned());
    }
    fn walk(v: &serde_json::Value) -> Option<String> {
        match v {
            serde_json::Value::String(s) if looks_like_visitor(s) => Some(s.clone()),
            serde_json::Value::Array(a) => a.iter().find_map(walk),
            serde_json::Value::Object(o) => o.values().find_map(walk),
            _ => None,
        }
    }
    walk(&v)
}

/// `"VISITOR_DATA":"…"` in a youtube.com page.
pub fn parse_page_visitor_data(html: &str) -> Option<String> {
    let key = "\"VISITOR_DATA\":\"";
    let start = html.find(key)? + key.len();
    let end = html[start..].find('"')? + start;
    let s = &html[start..end];
    looks_like_visitor(s).then(|| s.to_owned())
}

fn looks_like_visitor(s: &str) -> bool {
    s.len() >= 20 && s.starts_with("Cg") && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_%=".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sw_js_data() {
        let text = ")]}'\n[[\"yt.sw.adr\",null,[[[\"en\",\"US\",null,\"1.2.3.4\",null,null,null,null,null,null,null,\"\",\"\",\"CgtuTERhbWhxeElkWSizjPHYBjIKCgJVUxIEGgAgbEgB%3D%3D\",null]]]]]";
        assert_eq!(parse_sw_js_data(text).as_deref(), Some("CgtuTERhbWhxeElkWSizjPHYBjIKCgJVUxIEGgAgbEgB%3D%3D"));
        // Moved somewhere else: still found.
        let moved = ")]}'\n[{\"x\":[1,\"CgtuTERhbWhxeElkWSizjPHYBjIK\"]}]";
        assert_eq!(parse_sw_js_data(moved).as_deref(), Some("CgtuTERhbWhxeElkWSizjPHYBjIK"));
        assert_eq!(parse_sw_js_data("garbage"), None);
    }

    #[test]
    fn page() {
        let html = r#"<script>ytcfg.set({"VISITOR_DATA":"CgtlMHB6cHZ3MVJ5VSj3i_HYBjIKCg","X":1})</script>"#;
        assert_eq!(parse_page_visitor_data(html).as_deref(), Some("CgtlMHB6cHZ3MVJ5VSj3i_HYBjIKCg"));
    }

    #[test]
    fn store_rotates() {
        let tmp = tempfile::tempdir().unwrap();
        let v = Visitor { data: "CgtlMHB6cHZ3MVJ5VSj3i_HYBjIKCg".into(), created: unix_secs(SystemTime::now()) };
        std::fs::write(tmp.path().join(FILE), serde_json::to_vec(&v).unwrap()).unwrap();
        let store = VisitorStore::default();
        assert_eq!(store.cached(tmp.path()).as_deref(), Some(v.data.as_str()));
        store.rotate(tmp.path(), "someone else");
        assert!(store.cached(tmp.path()).is_some());
        store.rotate(tmp.path(), &v.data);
        assert!(store.cached(tmp.path()).is_none());
        assert!(!tmp.path().join(FILE).exists());
        // Too old.
        let old = Visitor { created: 1, ..v };
        std::fs::write(tmp.path().join(FILE), serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(VisitorStore::default().cached(tmp.path()).is_none());
    }
}
