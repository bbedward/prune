//! Stream bytes: a background downloader fills a growable in-memory buffer through googlevideo's
//! `&range=START-END` query parameter (about 1 MiB per request, never a `Range` header, which
//! googlevideo answers with 403), and [`SourceReader`] reads it with `Read + Seek` (and
//! symphonia's `MediaSource`), blocking until the bytes it wants arrive.
//!
//! Reading past what has arrived restarts the download at that offset unless the downloader is
//! about to get there anyway. After the end, the downloader fills any holes it skipped, so a
//! finished stream is complete in memory (and in the disk cache, when there is one).

pub mod cache;
mod fetch;
pub mod ranges;

pub use cache::DiskCache;
pub use ranges::RangeSet;

use crate::StreamSource;
use parking_lot::{Condvar, Mutex};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SourceError {
    /// 401/403/410: the URL expired or was revoked. The downloader waits for [`Source::set_url`].
    #[error("stream URL expired (HTTP {0})")]
    Expired(u16),
    #[error("HTTP {0}")]
    Http(u16),
    #[error("network error: {0}")]
    Network(String),
    #[error("couldn't read {0}")]
    File(String),
}

/// Progress callbacks from the downloader thread.
#[derive(Clone, Debug, PartialEq)]
pub enum SourceStatus {
    /// A chunk failed for good. `Expired` means the downloader is now waiting for a new URL.
    Failed(SourceError),
    /// Every byte has arrived.
    Complete,
}

pub type StatusFn = Arc<dyn Fn(SourceStatus) + Send + Sync>;

#[derive(Clone)]
pub struct SourceOptions {
    pub chunk_size: u64,
    /// Attempts per chunk after the first.
    pub retries: u32,
    pub cache: Option<Arc<DiskCache>>,
    pub agent: ureq::Agent,
    pub on_status: Option<StatusFn>,
}

impl SourceOptions {
    pub fn new(user_agent: &str) -> Self {
        let mut agent = ureq::AgentBuilder::new()
            .user_agent(user_agent)
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(15));
        match ureq::native_tls::TlsConnector::new() {
            Ok(tls) => agent = agent.tls_connector(Arc::new(tls)),
            Err(e) => tracing::error!("no TLS available, https streams will fail: {e}"),
        }
        Self {
            chunk_size: 1 << 20,
            retries: 3,
            cache: None,
            agent: agent.build(),
            on_status: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceProgress {
    pub total: Option<u64>,
    pub downloaded: u64,
    pub ranges: Vec<(u64, u64)>,
    pub complete: bool,
    /// A reader is blocked waiting for bytes.
    pub waiting: bool,
}

pub(crate) struct State {
    pub(crate) data: Vec<u8>,
    pub(crate) ranges: RangeSet,
    pub(crate) total: Option<u64>,
    /// Where the downloader is writing, while a request is in flight.
    pub(crate) dl_pos: Option<u64>,
    pub(crate) restart: Option<u64>,
    pub(crate) error: Option<SourceError>,
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) url_version: u64,
    pub(crate) closed: bool,
    pub(crate) interrupt: bool,
    pub(crate) complete: bool,
    pub(crate) waiting: bool,
}

impl State {
    /// Copies `bytes` to `at`, growing the buffer (holes stay zero until they arrive).
    pub(crate) fn write(&mut self, at: u64, bytes: &[u8]) {
        let end = at as usize + bytes.len();
        if self.data.len() < end {
            self.data.resize(end, 0);
        }
        self.data[at as usize..end].copy_from_slice(bytes);
        self.ranges.insert(at, end as u64);
    }
}

pub(crate) struct Shared {
    pub(crate) state: Mutex<State>,
    pub(crate) cond: Condvar,
}

/// A stream being downloaded (or a local file / cache hit already in memory).
pub struct Source {
    shared: Arc<Shared>,
}

impl Source {
    /// Starts fetching `src` on a background thread (or reads the file / cache entry at once).
    pub fn open(src: &StreamSource, opts: SourceOptions) -> Source {
        let total = src
            .content_length
            .or_else(|| query_param(&src.url, "clen")?.parse().ok());
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                data: Vec::with_capacity(total.unwrap_or(0).min(256 << 20) as usize),
                ranges: RangeSet::new(),
                total,
                dl_pos: None,
                restart: None,
                error: None,
                url: src.url.clone(),
                headers: src.headers.clone(),
                url_version: 0,
                closed: false,
                interrupt: false,
                complete: false,
                waiting: false,
            }),
            cond: Condvar::new(),
        });
        let source = Source {
            shared: shared.clone(),
        };

        if let Some(path) = local_path(&src.url) {
            match std::fs::read(&path) {
                Ok(bytes) => source.fill(bytes),
                Err(e) => source.fail(SourceError::File(format!("{path}: {e}")), &opts),
            }
            return source;
        }
        if let (Some(cache), Some(key)) = (&opts.cache, &src.cache_key)
            && let Some(bytes) = cache.get(key)
            && total.is_none_or(|t| t == bytes.len() as u64)
        {
            source.fill(bytes);
            return source;
        }
        let key = src.cache_key.clone();
        let spawned = std::thread::Builder::new()
            .name("prune-audio-fetch".into())
            .spawn(move || fetch::run(shared, opts, key));
        if let Err(e) = spawned {
            let mut st = source.shared.state.lock();
            st.error = Some(SourceError::Network(format!(
                "couldn't spawn downloader: {e}"
            )));
        }
        source
    }

    fn fill(&self, bytes: Vec<u8>) {
        let mut st = self.shared.state.lock();
        let len = bytes.len() as u64;
        st.data = bytes;
        st.ranges.insert(0, len);
        st.total = Some(len);
        st.complete = true;
    }

    fn fail(&self, err: SourceError, opts: &SourceOptions) {
        self.shared.state.lock().error = Some(err.clone());
        if let Some(f) = &opts.on_status {
            f(SourceStatus::Failed(err));
        }
    }

    pub fn reader(&self) -> SourceReader {
        SourceReader {
            shared: self.shared.clone(),
            pos: 0,
            seekable: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn progress(&self) -> SourceProgress {
        let st = self.shared.state.lock();
        SourceProgress {
            total: st.total,
            downloaded: st.ranges.covered_bytes(),
            ranges: st.ranges.as_slice().to_vec(),
            complete: st.complete,
            waiting: st.waiting,
        }
    }

    /// Swaps in a freshly resolved URL for the same stream. A downloader waiting after an
    /// `Expired` error carries on from where it stopped.
    pub fn set_url(&self, url: String, headers: Vec<(String, String)>) {
        let mut st = self.shared.state.lock();
        st.url = url;
        st.headers = headers;
        st.url_version += 1;
        if matches!(st.error, Some(SourceError::Expired(_))) {
            st.error = None;
        }
        self.shared.cond.notify_all();
    }

    /// Makes a read that is blocked waiting for bytes return an error now (used to seek).
    pub fn interrupt(&self) {
        let mut st = self.shared.state.lock();
        if st.waiting {
            st.interrupt = true;
            self.shared.cond.notify_all();
        }
    }

    pub fn close(&self) {
        self.shared.state.lock().closed = true;
        self.shared.cond.notify_all();
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.close();
    }
}

/// `Read + Seek` over a [`Source`], blocking until the requested bytes arrive.
pub struct SourceReader {
    shared: Arc<Shared>,
    pos: u64,
    seekable: Arc<AtomicBool>,
}

impl Clone for SourceReader {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            pos: 0,
            seekable: Arc::new(AtomicBool::new(true)),
        }
    }
}

/// Error message of reads cut short by [`Source::interrupt`].
pub const INTERRUPTED: &str = "prune-audio: read interrupted";

impl SourceReader {
    /// Controls what `MediaSource::is_seekable` reports. Probing fragmented MP4 as unseekable
    /// stops symphonia from walking every atom in the file (one request per fragment) before
    /// playback can start; seeking later still works.
    pub fn seekable_flag(&self) -> Arc<AtomicBool> {
        self.seekable.clone()
    }

    pub fn byte_len(&self) -> Option<u64> {
        self.shared.state.lock().total
    }
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut st = self.shared.state.lock();
        loop {
            if st.closed {
                return Err(io::Error::other("source closed"));
            }
            if st.total.is_some_and(|t| self.pos >= t) {
                return Ok(0);
            }
            if let Some(end) = st.ranges.covered_end(self.pos) {
                let end = st.total.map_or(end, |t| end.min(t));
                let n = buf.len().min((end - self.pos) as usize);
                let at = self.pos as usize;
                buf[..n].copy_from_slice(&st.data[at..at + n]);
                self.pos += n as u64;
                st.waiting = false;
                return Ok(n);
            }
            if st.interrupt {
                st.interrupt = false;
                st.waiting = false;
                return Err(io::Error::other(INTERRUPTED));
            }
            if let Some(err) = &st.error
                && !matches!(err, SourceError::Expired(_))
            {
                return Err(io::Error::other(err.clone()));
            }
            if st.complete {
                // Everything that exists has arrived; reading past the end.
                return Ok(0);
            }
            // Ask for a restart here unless the in-flight request is about to reach us.
            let near = st
                .dl_pos
                .is_some_and(|d| self.pos >= d && self.pos - d < 512 * 1024);
            if !near && st.restart != Some(self.pos) {
                st.restart = Some(self.pos);
                self.shared.cond.notify_all();
            }
            st.waiting = true;
            self.shared
                .cond
                .wait_for(&mut st, Duration::from_millis(250));
        }
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new = match pos {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => {
                let total = self.byte_len().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "stream length unknown")
                })?;
                total.checked_add_signed(d)
            }
        };
        self.pos =
            new.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        Ok(self.pos)
    }
}

impl symphonia::core::io::MediaSource for SourceReader {
    fn is_seekable(&self) -> bool {
        self.seekable.load(Ordering::Relaxed)
    }

    fn byte_len(&self) -> Option<u64> {
        SourceReader::byte_len(self)
    }
}

fn local_path(url: &str) -> Option<String> {
    if let Some(rest) = url.strip_prefix("file://") {
        return Some(percent_decode(rest));
    }
    (!url.contains("://")).then(|| url.to_owned())
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn query_param<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let query = url.split_once('?')?.1.split('#').next()?;
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then_some(v)
    })
}

/// `url` with `range=start-end_inclusive` set in its query (replacing any existing `range=`).
pub fn with_range(url: &str, start: u64, end_inclusive: u64) -> String {
    let (base, frag) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let range = format!("range={start}-{end_inclusive}");
    let mut out = match base.split_once('?') {
        Some((path, query)) => {
            let kept: Vec<&str> = query
                .split('&')
                .filter(|kv| !kv.starts_with("range=") && !kv.is_empty())
                .collect();
            if kept.is_empty() {
                format!("{path}?{range}")
            } else {
                format!("{path}?{}&{range}", kept.join("&"))
            }
        }
        None => format!("{base}?{range}"),
    };
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_param() {
        assert_eq!(with_range("http://a/b", 0, 9), "http://a/b?range=0-9");
        assert_eq!(
            with_range("http://a/b?x=1&range=5-6", 10, 19),
            "http://a/b?x=1&range=10-19"
        );
        assert_eq!(
            query_param("http://a/v?itag=251&clen=1234&x", "clen"),
            Some("1234")
        );
        assert_eq!(
            local_path("file:///tmp/a%20b.webm").as_deref(),
            Some("/tmp/a b.webm")
        );
        assert_eq!(local_path("https://x/y"), None);
    }
}
