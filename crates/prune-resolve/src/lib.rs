//! prune-resolve: YouTube video id → playable audio stream URL.
//!
//! [`Resolver`] caches URLs until shortly before they expire, shares one extraction among
//! concurrent callers, prefetches upcoming tracks in the background and falls back across
//! extraction strategies. Extraction goes through [`StreamBackend`]; the one shipped is
//! [`YtDlpBackend`], which runs a yt-dlp it installs and keeps updated in `data_dir/bin`.
//!
//! ```no_run
//! # async fn demo() -> Result<(), prune_resolve::ResolveError> {
//! use prune_resolve::{Resolver, ResolverConfig};
//! let resolver = Resolver::new(ResolverConfig::new("/tmp/prune"));
//! resolver.ensure_ytdlp().await?;
//! let s = resolver.resolve("LUjGtyYEi90").await?;
//! // Fetch with the query parameter, not a Range header, and send `s.headers`.
//! let first_chunk = s.range_url(0, 65_535);
//! resolver.prefetch(&["dQw4w9WgXcQ", "kXYiU_JCYtU"]);
//! # let _ = first_chunk; Ok(()) }
//! ```

mod backend;
mod config;
mod resolver;
mod select;
mod stream;
pub mod ytdlp;

pub use backend::{BoxFuture, ExtractRequest, StreamBackend};
pub use config::{CodecPreference, Quality, ResolverConfig};
pub use resolver::{PREFETCH_BATCH, PREFETCH_CONCURRENCY, Resolver};
pub use select::{EXPIRY_MARGIN, is_fresh, nominal_bitrate, parse_expire, select_format, to_resolved, url_param};
pub use stream::{AudioFormat, Codec, JsRuntime, Protocol, ResolveError, ResolvedStream, ResolverStatus, StreamInfo};
pub use ytdlp::{Strategy, YtDlpBackend};

#[cfg(test)]
mod tests;
