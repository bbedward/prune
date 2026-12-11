//! Browser cookie export, wired to prune-resolve's yt-dlp when it's available.

use futures_util::future::BoxFuture;
use std::sync::OnceLock;

pub type Exporter = fn(&'static str) -> BoxFuture<'static, Result<String, String>>;

static EXPORTER: OnceLock<Exporter> = OnceLock::new();

pub fn set_exporter(f: Exporter) {
    let _ = EXPORTER.set(f);
}

pub fn exporter() -> Option<Exporter> {
    EXPORTER.get().copied()
}
