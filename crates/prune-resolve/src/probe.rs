//! Checking that a URL plays to the end before handing it out.
//!
//! Some visitor sessions get URLs that serve the first ~1 MiB and answer 403 after that (YouTube's
//! "no PO token" treatment). Fetching the last byte (`&range=len-1-len-1`, ~25 ms) catches them.

use crate::config::ResolverConfig;
use crate::select::select_format;
use crate::stream::{Protocol, ResolveError, StreamInfo, range_url};
use std::time::{Duration, SystemTime};

/// URLs from capped sessions stop working after ~1 MiB; shorter files can't tell.
const PROBE_MIN_LEN: u64 = 1_200_000;

/// The URL we'd play from `info` (its last byte) and its headers, if it's long enough to tell a
/// capped session.
pub(crate) fn probe_target(info: &StreamInfo, cfg: &ResolverConfig) -> Option<(String, Vec<(String, String)>)> {
    let f = select_format(&info.formats, &cfg.quality, cfg.prefer)?;
    let len = f.content_length?;
    // Can't probe before the URL is live (ad-gated TV URLs); those come from full sessions anyway.
    if f.protocol != Protocol::Https || len < PROBE_MIN_LEN || f.available_at.is_some_and(|t| t > SystemTime::now()) {
        return None;
    }
    Some((range_url(&f.url, len - 1, len - 1), f.headers.clone()))
}

/// Fetches the last byte. Capped sessions answer 403. Network trouble passes: the player will
/// find out soon enough, and we don't want a flaky probe to throw away good URLs.
pub(crate) async fn probe(http: &reqwest::Client, url: &str, headers: &[(String, String)]) -> Result<(), ResolveError> {
    let mut req = http.get(url).timeout(Duration::from_secs(8));
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    match req.send().await {
        Ok(r) if r.status().is_success() => Ok(()),
        Ok(r) if r.status().as_u16() == 403 || r.status().as_u16() == 401 => {
            Err(ResolveError::Rejected(r.status().as_u16()))
        }
        Ok(r) => {
            tracing::debug!("probe answered {}", r.status());
            Ok(())
        }
        Err(e) => {
            tracing::debug!("probe failed: {e}");
            Ok(())
        }
    }
}

/// Probes the URL `info` would play, if there is one worth probing.
pub(crate) async fn probe_info(
    http: &reqwest::Client,
    info: &StreamInfo,
    cfg: &ResolverConfig,
) -> Result<(), ResolveError> {
    match probe_target(info, cfg) {
        Some((url, headers)) => probe(http, &url, &headers).await,
        None => Ok(()),
    }
}
