//! The extraction backend seam: [`NativeBackend`](crate::NativeBackend) (InnerTube, in-process)
//! and, with the `ytdlp` feature, `YtDlpBackend` (a yt-dlp sidecar). The resolver tries them in
//! order.

use crate::config::ResolverConfig;
use crate::stream::{ResolveError, StreamInfo};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub struct ExtractRequest<'a> {
    /// Valid 11-character video ids, no duplicates.
    pub video_ids: &'a [Arc<str>],
    pub config: &'a ResolverConfig,
    /// Prefetch rather than something the user is waiting for.
    pub background: bool,
}

/// Turns video ids into every audio format each video offers. The resolver picks one
/// ([`select_format`](crate::select_format)), caches, dedupes and prefetches.
pub trait StreamBackend: Send + Sync + 'static {
    /// Short name for logs and status (`native`, `yt-dlp`).
    fn name(&self) -> &'static str;

    /// Whether the resolver should try this backend under `config`.
    fn enabled(&self, _config: &ResolverConfig) -> bool {
        true
    }

    /// Whether this backend signs in with `config.cookies_file`. The resolver tries the backends
    /// that do first, for Premium formats and age-restricted tracks.
    fn signs_in(&self, _config: &ResolverConfig) -> bool {
        false
    }

    /// One result per id, in the same order. Backends should batch where they can and return
    /// only URLs they believe play to the end. A permanent error
    /// ([`ResolveError::is_permanent`]) stops the resolver from trying the next backend.
    fn extract<'a>(&'a self, req: ExtractRequest<'a>) -> BoxFuture<'a, Vec<Result<StreamInfo, ResolveError>>>;

    /// A URL from `info` was rejected mid-play (HTTP 403). The backend can drop session state
    /// (visitor data, tokens) that produced it.
    fn url_rejected(&self, _info: &StreamInfo) {}

    /// Called when the configuration changes.
    fn config_changed(&self, _config: &ResolverConfig) {}

    /// The yt-dlp backend, which the resolver also uses to install yt-dlp and export cookies.
    #[cfg(feature = "ytdlp")]
    fn ytdlp(&self) -> Option<&crate::YtDlpBackend> {
        None
    }
}
