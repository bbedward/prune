//! Downloading a googlevideo URL: chunks requested with the `&range=a-b` query parameter (a
//! `Range` header gets 403), each retried a few times.

use std::time::Duration;

/// Bytes per request.
pub const CHUNK: u64 = 10 * 1024 * 1024;
const ATTEMPTS: u32 = 4;

/// `url` with `range=start-end` (inclusive) appended.
pub fn range_url(url: &str, start: u64, end: u64) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}range={start}-{end}")
}

/// The `clen=` (content length) query parameter googlevideo URLs carry.
pub fn content_length(url: &str) -> Option<u64> {
    let q = url.split_once('?')?.1;
    q.split('&').find_map(|kv| kv.strip_prefix("clen=")).and_then(|v| v.parse().ok())
}

/// The whole file. `progress(done, total)` after every chunk.
pub async fn fetch_all(
    http: &reqwest::Client,
    url: &str,
    headers: &[(String, String)],
    chunk: u64,
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<Vec<u8>, String> {
    let total = content_length(url);
    let mut out: Vec<u8> = Vec::with_capacity(total.unwrap_or(0).min(512 << 20) as usize);
    loop {
        let start = out.len() as u64;
        if total.is_some_and(|t| start >= t) {
            break;
        }
        let end = match total {
            Some(t) => (start + chunk).min(t) - 1,
            None => start + chunk - 1,
        };
        let bytes = fetch_chunk(http, &range_url(url, start, end), headers).await?;
        let got = bytes.len() as u64;
        out.extend_from_slice(&bytes);
        progress(out.len() as u64, total);
        if got == 0 {
            if total.is_some_and(|t| (out.len() as u64) < t) {
                return Err(format!("the server sent {} of {} bytes", out.len(), total.unwrap_or(0)));
            }
            break;
        }
        if total.is_none() && got < end - start + 1 {
            break;
        }
    }
    Ok(out)
}

async fn fetch_chunk(http: &reqwest::Client, url: &str, headers: &[(String, String)]) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(400 * 2u64.pow(attempt - 1))).await;
        }
        let mut req = http.get(url);
        for (k, v) in headers {
            if !k.eq_ignore_ascii_case("range") {
                req = req.header(k.as_str(), v.as_str());
            }
        }
        match req.send().await {
            Ok(r) if r.status().is_success() => match r.bytes().await {
                Ok(b) => return Ok(b.to_vec()),
                Err(e) => last = e.to_string(),
            },
            Ok(r) => {
                last = format!("HTTP {}", r.status());
                // Expired or forbidden URLs don't get better by asking again.
                if r.status().is_client_error() && r.status().as_u16() != 429 {
                    break;
                }
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("download failed: {last}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(range_url("https://x/videoplayback?a=1", 0, 9), "https://x/videoplayback?a=1&range=0-9");
        assert_eq!(range_url("http://x/f", 10, 19), "http://x/f?range=10-19");
        assert_eq!(content_length("https://x/videoplayback?itag=251&clen=3456789&dur=1"), Some(3_456_789));
        assert_eq!(content_length("https://x/videoplayback?itag=251"), None);
    }
}
