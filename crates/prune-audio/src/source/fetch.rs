//! The downloader thread: `&range=` chunk requests with retries, restarts and hole filling.

use super::{Shared, SourceError, SourceOptions, SourceStatus, with_range};
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

/// A reader further than this past the in-flight request restarts the download at its offset.
pub(crate) const NEAR: u64 = 512 * 1024;

enum Outcome {
    /// The chunk arrived (`eof`: the server ran out of bytes early, so the length is now known).
    Done,
    /// A reader wants bytes elsewhere; drop this request.
    Restart,
    Closed,
    Failed(SourceError, bool /* retryable */),
}

pub(crate) fn run(shared: Arc<Shared>, opts: SourceOptions, cache_key: Option<String>) {
    let status = |s: SourceStatus| {
        if let Some(f) = &opts.on_status {
            f(s);
        }
    };
    let mut cursor = 0u64;
    let mut attempt = 0u32;
    loop {
        // Pick the next missing chunk.
        let (start, end, url, headers, version) = {
            let mut st = shared.state.lock();
            if st.closed {
                return;
            }
            if let Some(r) = st.restart.take() {
                cursor = r;
                attempt = 0;
            }
            let mut start = st.ranges.next_missing(cursor);
            if let Some(total) = st.total {
                if start >= total {
                    start = st.ranges.next_missing(0);
                }
                if start >= total {
                    st.complete = true;
                    st.dl_pos = None;
                    shared.cond.notify_all();
                    break;
                }
            }
            let mut end = start + opts.chunk_size;
            if let Some(total) = st.total {
                end = end.min(total);
            }
            if let Some(next) = st.ranges.next_start_after(start) {
                end = end.min(next);
            }
            st.dl_pos = Some(start);
            (
                start,
                end,
                st.url.clone(),
                st.headers.clone(),
                st.url_version,
            )
        };

        match fetch_chunk(&shared, &opts, &url, &headers, start, end) {
            Outcome::Done => {
                attempt = 0;
                let st = shared.state.lock();
                cursor = st.dl_pos.unwrap_or(end);
            }
            Outcome::Restart => {}
            Outcome::Closed => return,
            Outcome::Failed(err, retryable) => {
                attempt += 1;
                let mut st = shared.state.lock();
                cursor = st.dl_pos.unwrap_or(start);
                if retryable && attempt <= opts.retries {
                    drop(st);
                    std::thread::sleep(Duration::from_millis(300 * u64::from(attempt)));
                    continue;
                }
                attempt = 0;
                let expired = matches!(err, SourceError::Expired(_));
                st.error = Some(err.clone());
                st.dl_pos = None;
                shared.cond.notify_all();
                drop(st);
                tracing::warn!("stream download failed at byte {cursor}: {err}");
                status(SourceStatus::Failed(err));
                if !expired {
                    return;
                }
                // Wait for a fresh URL (Source::set_url) or the end.
                let mut st = shared.state.lock();
                while !st.closed && st.url_version == version {
                    shared.cond.wait_for(&mut st, Duration::from_secs(1));
                }
            }
        }
    }

    status(SourceStatus::Complete);
    if let (Some(cache), Some(key)) = (&opts.cache, cache_key) {
        let st = shared.state.lock();
        let data = st.data.clone();
        drop(st);
        cache.put(&key, &data);
    }
}

fn fetch_chunk(
    shared: &Shared,
    opts: &SourceOptions,
    url: &str,
    headers: &[(String, String)],
    start: u64,
    end: u64,
) -> Outcome {
    tracing::debug!("fetching bytes {start}..{end}");
    let mut req = opts.agent.get(&with_range(url, start, end - 1));
    for (k, v) in headers {
        if !k.eq_ignore_ascii_case("range") {
            req = req.set(k, v);
        }
    }
    let resp = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => {
            tracing::debug!("bytes {start}..{end}: HTTP {code}");
            let err = match code {
                401 | 403 | 410 => SourceError::Expired(code),
                416 => {
                    // Asked past the end of a stream of unknown length: it ends at `start`.
                    let mut st = shared.state.lock();
                    if st.total.is_none() {
                        st.total = Some(start);
                        st.dl_pos = None;
                        shared.cond.notify_all();
                        return Outcome::Done;
                    }
                    SourceError::Http(code)
                }
                _ => SourceError::Http(code),
            };
            // 5xx and 429 are worth retrying; googlevideo also throws the odd transient 403.
            let retryable = code >= 500 || code == 429 || code == 403;
            return Outcome::Failed(err, retryable);
        }
        Err(e) => return Outcome::Failed(SourceError::Network(e.to_string()), true),
    };

    let requested = end - start;
    let body_len: Option<u64> = resp.header("content-length").and_then(|v| v.parse().ok());
    // A server that ignores `range=` sends the whole file from byte 0.
    let ignored_range = resp.status() == 200 && body_len.is_some_and(|l| l > requested);
    let mut at = if ignored_range { 0 } else { start };
    let limit = if ignored_range {
        body_len.unwrap_or(u64::MAX)
    } else {
        start + requested
    };
    if ignored_range {
        let mut st = shared.state.lock();
        st.total = body_len;
        st.dl_pos = Some(0);
    }

    let mut reader = resp.into_reader();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let want = buf.len().min((limit - at) as usize);
        if want == 0 {
            break;
        }
        let n = match reader.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                shared.state.lock().dl_pos = Some(at);
                return Outcome::Failed(SourceError::Network(e.to_string()), true);
            }
        };
        let mut st = shared.state.lock();
        st.write(at, &buf[..n]);
        at += n as u64;
        st.dl_pos = Some(at);
        shared.cond.notify_all();
        if st.closed {
            return Outcome::Closed;
        }
        if !ignored_range && let Some(r) = st.restart {
            // Keep going if the reader wants bytes this request is about to deliver.
            if r < at || r >= at + NEAR {
                st.dl_pos = None;
                return Outcome::Restart;
            }
            st.restart = None;
        }
    }

    let mut st = shared.state.lock();
    if at < limit {
        match st.total {
            // The stream ended early: now we know its length.
            None => st.total = Some(at),
            Some(t) if at < t => {
                st.dl_pos = Some(at);
                return Outcome::Failed(SourceError::Network("response ended early".into()), true);
            }
            Some(_) => {}
        }
    }
    st.dl_pos = Some(at);
    shared.cond.notify_all();
    Outcome::Done
}
