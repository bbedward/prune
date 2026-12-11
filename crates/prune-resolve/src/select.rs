//! Picking one format out of the ones a video offers, and reading expiry from googlevideo URLs.

use crate::config::{CodecPreference, Quality};
use crate::stream::{AudioFormat, Codec, Protocol, ResolvedStream, StreamInfo, from_unix_secs};
use std::time::{Duration, SystemTime};

/// Cached URLs are handed out until this long before they expire.
pub const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

/// `High` takes the best format at or under this bitrate.
const HIGH_MAX_BPS: u32 = 192_000;

/// Nominal bitrates (bits/s) for the audio itags, for when the backend doesn't say.
pub fn nominal_bitrate(itag: u32) -> Option<u32> {
    Some(match itag {
        774 => 256_000,
        251 => 160_000,
        250 => 70_000,
        249 => 50_000,
        600 => 35_000,
        141 => 256_000,
        140 => 128_000,
        139 => 48_000,
        599 => 30_000,
        // HLS audio ("Default, low" / "Default, high").
        233 => 48_000,
        234 => 128_000,
        _ => return None,
    })
}

/// Chooses the format to play.
///
/// Only audio-only formats are considered, progressive HTTPS before HLS, originals before DRC
/// (dynamic-range-compressed) variants and the original language track before dubs. Among those
/// the preferred codec wins when it is offered at all; then `quality` picks by bitrate.
pub fn select_format<'a>(
    formats: &'a [AudioFormat],
    quality: &Quality,
    prefer: CodecPreference,
) -> Option<&'a AudioFormat> {
    // Narrow down step by step, never to nothing.
    let mut pool: Vec<&AudioFormat> = formats.iter().collect();
    narrow(&mut pool, |f| f.protocol == Protocol::Https);
    narrow(&mut pool, |f| !f.drc);
    if let Some(best_lang) = pool.iter().map(|f| f.language_preference).max() {
        narrow(&mut pool, |f| f.language_preference == best_lang);
    }
    if pool.is_empty() {
        return None;
    }

    if let Quality::Custom(itags) = quality {
        for itag in itags {
            if let Some(f) = pool.iter().find(|f| f.itag == *itag) {
                return Some(f);
            }
        }
    }

    let wanted = match prefer {
        CodecPreference::Opus => Codec::Opus,
        CodecPreference::Aac => Codec::Aac,
    };
    narrow(&mut pool, |f| f.codec == wanted);
    // Within a codec, prefer the ones we know how to decode over `Other` (HLS with unknown codec).
    narrow(&mut pool, |f| f.codec != Codec::Other("unknown".into()));

    let bps = |f: &&AudioFormat| f.bitrate.or_else(|| nominal_bitrate(f.itag)).unwrap_or(0);
    // Ties (same bitrate) go to the larger file, then the lower itag, so the pick is stable.
    let key = |f: &&AudioFormat| (bps(f), f.content_length.unwrap_or(0), u32::MAX - f.itag);
    match quality {
        Quality::Best | Quality::Custom(_) => pool.into_iter().max_by_key(key),
        Quality::Low => pool.into_iter().min_by_key(key),
        Quality::High => {
            let under: Vec<&AudioFormat> = pool.iter().copied().filter(|f| bps(f) <= HIGH_MAX_BPS).collect();
            if under.is_empty() { pool.into_iter().min_by_key(key) } else { under.into_iter().max_by_key(key) }
        }
    }
}

fn narrow(pool: &mut Vec<&AudioFormat>, keep: impl Fn(&AudioFormat) -> bool) {
    if pool.iter().any(|f| keep(f)) {
        pool.retain(|f| keep(f));
    }
}

/// The `ResolvedStream` for `fmt`, one of `info`'s formats.
pub fn to_resolved(info: &StreamInfo, fmt: &AudioFormat) -> ResolvedStream {
    ResolvedStream {
        video_id: info.video_id.clone(),
        url: fmt.url.clone(),
        itag: fmt.itag,
        mime: fmt.mime.clone(),
        codec: fmt.codec.clone(),
        bitrate: fmt.bitrate.or_else(|| nominal_bitrate(fmt.itag)),
        sample_rate: fmt.sample_rate,
        content_length: fmt.content_length,
        duration: fmt.duration.or(info.duration),
        expires_at: fmt.expires_at,
        headers: fmt.headers.clone(),
        loudness_db: fmt.loudness_db.or(info.loudness_db),
        title: info.title.clone(),
    }
}

/// Whether a URL expiring at `expires_at` can still be handed out at `now`.
pub fn is_fresh(expires_at: SystemTime, now: SystemTime) -> bool {
    expires_at.checked_sub(EXPIRY_MARGIN).is_some_and(|t| t > now)
}

/// A query parameter of `url`, undecoded.
pub fn url_param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or(query);
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == key).then_some(v)
    })
}

/// When a googlevideo URL expires: `?expire=<unix>` on media URLs, `/expire/<unix>/` on manifests.
pub fn parse_expire(url: &str) -> Option<SystemTime> {
    let secs = url_param(url, "expire").or_else(|| {
        let path = url.split('?').next()?;
        let mut parts = path.split('/');
        parts.by_ref().find(|p| *p == "expire")?;
        parts.next()
    })?;
    secs.parse::<u64>().ok().filter(|&s| s > 0).map(from_unix_secs)
}

/// Percent-decodes a query value (`audio%2Fwebm` → `audio/webm`).
pub(crate) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = b
                    .get(i + 1..i + 3)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
