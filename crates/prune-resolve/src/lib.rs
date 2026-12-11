//! prune-resolve: YouTube video id → playable audio stream URL.
//!
//! [`Resolver`] caches URLs until shortly before they expire, shares one extraction among
//! concurrent callers, prefetches upcoming tracks in the background and falls back across
//! extraction backends. Extraction goes through [`StreamBackend`]: [`NativeBackend`] asks
//! InnerTube itself, in-process, and with the `ytdlp` feature (on by default) `YtDlpBackend` runs
//! a yt-dlp it installs and keeps updated in `data_dir/bin`, as the fallback.
//!
//! ```no_run
//! # async fn demo() -> Result<(), prune_resolve::ResolveError> {
//! use prune_resolve::{Resolver, ResolverConfig};
//! let resolver = Resolver::new(ResolverConfig::new("/tmp/prune"));
//! let s = resolver.resolve("LUjGtyYEi90").await?;
//! // Fetch with the query parameter, not a Range header, and send `s.headers`.
//! let first_chunk = s.range_url(0, 65_535);
//! resolver.prefetch(&["dQw4w9WgXcQ", "kXYiU_JCYtU"]);
//! # let _ = first_chunk; Ok(()) }
//! ```

mod backend;
mod config;
mod http;
pub mod native;
mod probe;
mod resolver;
mod select;
mod stream;
pub mod visitor;
#[cfg(feature = "ytdlp")]
pub mod ytdlp;

pub use backend::{BoxFuture, ExtractRequest, StreamBackend};
pub use config::{CodecPreference, Quality, ResolverConfig};
pub use http::http_client;
pub use native::NativeBackend;
pub use resolver::{PREFETCH_BATCH, PREFETCH_CONCURRENCY, Resolver};
pub use select::{EXPIRY_MARGIN, is_fresh, nominal_bitrate, parse_expire, select_format, to_resolved, url_param};
pub use stream::{
    AudioFormat, Codec, JsRuntime, Protocol, ResolveError, ResolvedStream, ResolverStatus, StreamInfo, classify_error,
    is_video_id,
};
#[cfg(feature = "ytdlp")]
pub use ytdlp::{Strategy, YtDlpBackend};

#[cfg(test)]
mod tests;
