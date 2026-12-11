//! prune-ytm: the YouTube Music API client.
//!
//! One small InnerTube client ([`innertube`]) talks to music.youtube.com the way its web app
//! does (`WEB_REMIX`), and our own parsers ([`parse`]) turn the responses into `prune_core`
//! models: home, search, albums, artists, playlists, radio and "up next", lyrics (timed through
//! the Android app's client), explore, the library, likes and playlist edits, and cookie auth.
//!
//! [`Ytm`] is a cheap `Clone` handle; all calls are async (tokio).

mod api;
pub mod auth;
mod error;
pub mod innertube;
pub mod parse;

pub use api::explore::{Explore, Mood};
pub use api::search::{SearchKind, SearchResults};
pub use error::{Error, Result};

use auth::{CookieStore, Cookies};
use innertube::InnerTube;
use prune_core::Shelf;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Language and region for results (YTM's `hl` / `gl`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct YtmOptions {
    /// `hl`, e.g. "en", "de", "pt-BR".
    pub lang: String,
    /// `gl`, an ISO 3166 country code, e.g. "US".
    pub country: String,
}

impl Default for YtmOptions {
    fn default() -> Self {
        Self {
            lang: "en".into(),
            country: "US".into(),
        }
    }
}

/// The signed-in account, from `account/account_menu`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    /// `@handle`, when the account has a channel.
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
}

/// A page of shelves (home, mood pages) and the token for more.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}

/// A page of items and the token for more.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub continuation: Option<String>,
}

impl<T> Default for Page<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            continuation: None,
        }
    }
}

#[derive(Clone)]
pub struct Ytm {
    inner: Arc<Inner>,
}

struct Inner {
    it: InnerTube,
    store: CookieStore,
    data_dir: PathBuf,
    /// Serializes sign-in/out.
    auth_lock: tokio::sync::Mutex<()>,
}

impl Ytm {
    /// A client keeping its cookies under `data_dir`, in English / US.
    pub fn new(data_dir: &Path) -> Ytm {
        Self::with_options(data_dir, YtmOptions::default())
    }

    pub fn with_options(data_dir: &Path, opts: YtmOptions) -> Ytm {
        let store = CookieStore::new(data_dir);
        let cookies = store.load();
        let http = reqwest::Client::builder()
            .gzip(true)
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("reqwest client");
        let it = InnerTube::new(http, &opts.lang, &opts.country.to_uppercase(), cookies);
        Ytm {
            inner: Arc::new(Inner {
                it,
                store,
                data_dir: data_dir.to_owned(),
                auth_lock: tokio::sync::Mutex::new(()),
            }),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }

    pub(crate) fn it(&self) -> &InnerTube {
        &self.inner.it
    }

    pub(crate) fn cookies(&self) -> Option<Arc<Cookies>> {
        self.inner.it.cookies()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_outside_a_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let y = Ytm::with_options(
            dir.path(),
            YtmOptions {
                lang: "de".into(),
                country: "de".into(),
            },
        );
        assert!(y.cookies().is_none());
        let _ = y.clone();
    }

    #[test]
    fn loads_saved_cookies() {
        let dir = tempfile::tempdir().unwrap();
        CookieStore::new(dir.path())
            .save(&Cookies::from_header("SAPISID=a; SID=b").unwrap())
            .unwrap();
        let y = Ytm::new(dir.path());
        assert_eq!(y.cookies().unwrap().get("SID"), Some("b"));
    }
}
