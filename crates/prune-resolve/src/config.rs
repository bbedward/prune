//! Resolver configuration.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Which audio format to pick among the ones YouTube offers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Quality {
    /// Highest bitrate of the preferred codec (774 Opus 256k / 141 AAC 256k with Premium, else 251 / 140).
    #[default]
    Best,
    /// The regular tier, at most ~192 kbps: 251 (Opus ~130-160k) or 140 (AAC 128k).
    High,
    /// Lowest bitrate of the preferred codec: 249 (Opus ~50k) or 139 (AAC 48k).
    Low,
    /// These itags in order of preference; the first one offered wins. Falls back to `Best`.
    Custom(Vec<u32>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CodecPreference {
    /// Opus in WebM (itags 774, 251, 250, 249).
    #[default]
    Opus,
    /// AAC in MP4 (itags 141, 140, 139).
    Aac,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolverConfig {
    /// Prune's data directory: the visitor session lives here, and yt-dlp is installed in `data_dir/bin`.
    pub data_dir: PathBuf,
    /// A signed-in session (Premium formats, age-restricted tracks): a Netscape `cookies.txt`, or
    /// for the native backend also a `Cookie:` header. It's read when needed; it needn't exist.
    pub cookies_file: Option<PathBuf>,
    pub quality: Quality,
    pub prefer: CodecPreference,
    /// `http://`, `https://` or `socks5://` proxy for yt-dlp and the resolver's own requests.
    pub proxy: Option<String>,
    /// JS runtime for yt-dlp: a name (`deno`, `bun`, `node`, `quickjs`), `name:/path/to/exe`, a
    /// path, or `none`. When unset: deno > bun > node > quickjs, searched in `data_dir/bin`, on
    /// `PATH` and in the usual install dirs.
    pub js_runtime: Option<String>,
    /// Try the native backend (InnerTube in-process) before yt-dlp. Signed-in sessions still go
    /// to yt-dlp first, for Premium formats; the native backend signs in only when YouTube asks.
    #[serde(default = "yes")]
    pub native: bool,
}

fn yes() -> bool {
    true
}

impl ResolverConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            cookies_file: None,
            quality: Quality::Best,
            prefer: CodecPreference::Opus,
            proxy: None,
            js_runtime: None,
            native: true,
        }
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.data_dir.join("bin")
    }

    /// Cookies, proxy and data dir change which URLs we get; quality and codec only change the pick.
    pub(crate) fn same_session(&self, other: &ResolverConfig) -> bool {
        self.data_dir == other.data_dir && self.cookies_file == other.cookies_file && self.proxy == other.proxy
    }
}

impl Default for ResolverConfig {
    fn default() -> Self {
        Self::new(prune_core::data_dir())
    }
}
