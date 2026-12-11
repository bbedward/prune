//! Cover art cache. Sessions publish the https URL at once; this downloads it once per track
//! into `art_cache_dir` so clients that handle remote art badly (KDE) get a `file://` path.
//! A track id has at most one download in flight, so repeated or delayed updates for the same
//! track never fetch twice (pear-desktop#4734).

use crate::logic;
use parking_lot::Mutex;
use prune_core::{Track, VideoId};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

const MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_FILES: usize = 256;
const EXTENSIONS: [&str; 4] = ["jpg", "png", "webp", "img"];

pub(crate) type Fetch = Box<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;
pub(crate) type OnReady = Box<dyn Fn(VideoId, PathBuf) + Send + Sync>;

pub(crate) struct ArtCache {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    state: Mutex<State>,
    jobs: crossbeam_channel::Sender<(VideoId, String)>,
    fetch: Fetch,
    on_ready: OnReady,
}

#[derive(Default)]
struct State {
    in_flight: HashSet<VideoId>,
    ready: HashMap<VideoId, PathBuf>,
    /// The track whose art we want now; queued jobs for other tracks are dropped.
    wanted: Option<VideoId>,
}

impl ArtCache {
    /// `on_ready` runs on the download thread when a track's art is on disk.
    pub fn new(dir: PathBuf, on_ready: OnReady) -> Self {
        Self::with_fetch(dir, Box::new(http_fetch), on_ready)
    }

    pub fn with_fetch(dir: PathBuf, fetch: Fetch, on_ready: OnReady) -> Self {
        let (jobs, rx) = crossbeam_channel::unbounded::<(VideoId, String)>();
        let inner = Arc::new(Inner { dir, state: Mutex::new(State::default()), jobs, fetch, on_ready });
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("prune-session-art".into())
            .spawn(move || worker(weak, rx))
            .ok();
        Self { inner }
    }

    /// The cached file for `track`, if there is one. Otherwise starts a download (unless one is
    /// already running for this track) and returns None; `on_ready` fires when it lands.
    pub fn request(&self, track: &Track) -> Option<PathBuf> {
        let id = track.id.clone();
        let mut st = self.inner.state.lock();
        st.wanted = Some(id.clone());
        if let Some(p) = st.ready.get(&id).filter(|p| p.exists()) {
            return Some(p.clone());
        }
        if let Some(p) = find_on_disk(&self.inner.dir, &id) {
            remember(&mut st, id, p.clone());
            return Some(p);
        }
        let url = logic::art_url(track)?;
        if st.in_flight.insert(id.clone()) {
            let _ = self.inner.jobs.send((id, url));
        }
        None
    }

    /// The cached file for a track id, without starting a download.
    pub fn path(&self, id: &str) -> Option<PathBuf> {
        self.inner.state.lock().ready.get(id).filter(|p| p.exists()).cloned()
    }
}

fn remember(st: &mut State, id: VideoId, path: PathBuf) {
    if st.ready.len() > 64 {
        st.ready.clear();
    }
    st.ready.insert(id, path);
}

fn worker(inner: Weak<Inner>, rx: crossbeam_channel::Receiver<(VideoId, String)>) {
    while let Ok((id, url)) = rx.recv() {
        let Some(inner) = inner.upgrade() else { break };
        if inner.state.lock().wanted.as_ref() != Some(&id) {
            inner.state.lock().in_flight.remove(&id);
            continue;
        }
        let result = (inner.fetch)(&url).and_then(|bytes| store(&inner.dir, &id, &bytes).map_err(|e| e.to_string()));
        let mut st = inner.state.lock();
        st.in_flight.remove(&id);
        match result {
            Ok(path) => {
                remember(&mut st, id.clone(), path.clone());
                drop(st);
                (inner.on_ready)(id, path);
            }
            Err(e) => tracing::debug!(target: "prune_session", "cover art for {id} failed: {e}"),
        }
    }
}

fn file_stem(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

fn find_on_disk(dir: &Path, id: &str) -> Option<PathBuf> {
    let stem = file_stem(id);
    EXTENSIONS.iter().map(|ext| dir.join(format!("{stem}.{ext}"))).find(|p| p.is_file())
}

fn sniff_extension(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [0x89, b'P', b'N', b'G', ..] => "png",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        _ => "img",
    }
}

fn store(dir: &Path, id: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.{}", file_stem(id), sniff_extension(bytes)));
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &path)?;
    prune_dir(dir);
    Ok(path)
}

/// Keeps the newest `MAX_FILES` images.
fn prune_dir(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= MAX_FILES {
        return;
    }
    files.sort_by_key(|(t, _)| *t);
    for (_, p) in &files[..files.len() - MAX_FILES] {
        let _ = std::fs::remove_file(p);
    }
}

fn http_fetch(url: &str) -> Result<Vec<u8>, String> {
    static CLIENT: std::sync::OnceLock<Option<reqwest::blocking::Client>> = std::sync::OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(20))
                .user_agent(concat!("Prune/", env!("CARGO_PKG_VERSION")))
                .build()
                .ok()
        })
        .as_ref()
        .ok_or("no HTTP client")?;
    let resp = client.get(url).send().and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
    if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
        return Err("image too large".into());
    }
    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("image too large".into());
    }
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use prune_core::Thumbnail;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn track(id: &str) -> Track {
        let mut t = Track::new(id, "t");
        t.thumbnails =
            vec![Thumbnail { url: format!("https://lh3.googleusercontent.com/{id}=w60-h60"), width: 60, height: 60 }];
        t
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("prune-session-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn one_download_per_track() {
        let dir = tempdir("once");
        let calls = Arc::new(AtomicUsize::new(0));
        let (gate_tx, gate_rx) = crossbeam_channel::bounded::<()>(0);
        let (ready_tx, ready_rx) = crossbeam_channel::unbounded();
        let c = calls.clone();
        let cache = ArtCache::with_fetch(
            dir.clone(),
            Box::new(move |_url| {
                c.fetch_add(1, Ordering::SeqCst);
                gate_rx.recv().ok();
                Ok(vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3])
            }),
            Box::new(move |id, path| ready_tx.send((id, path)).unwrap()),
        );
        let t = track("abcdefghijk");
        // A burst of delayed updates for the same track while the download is in flight.
        for _ in 0..5 {
            assert_eq!(cache.request(&t), None);
        }
        gate_tx.send(()).unwrap();
        let (id, path) = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(&*id, "abcdefghijk");
        assert_eq!(path.extension().unwrap(), "jpg");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Later requests are served from the cache.
        assert_eq!(cache.request(&t), Some(path.clone()));
        assert_eq!(cache.path("abcdefghijk"), Some(path));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skipped_tracks_are_not_downloaded() {
        let dir = tempdir("skip");
        let urls = Arc::new(Mutex::new(Vec::new()));
        let (gate_tx, gate_rx) = crossbeam_channel::bounded::<()>(0);
        let (ready_tx, ready_rx) = crossbeam_channel::unbounded();
        let u = urls.clone();
        let cache = ArtCache::with_fetch(
            dir.clone(),
            Box::new(move |url| {
                u.lock().push(url.to_owned());
                gate_rx.recv().ok();
                Ok(b"\x89PNG....".to_vec())
            }),
            Box::new(move |id, _| ready_tx.send(id).unwrap()),
        );
        cache.request(&track("first______"));
        // Wait until the first download is running, then skip through two more tracks.
        while urls.lock().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        cache.request(&track("second_____"));
        cache.request(&track("third______"));
        gate_tx.send(()).unwrap();
        gate_tx.send(()).unwrap();
        let mut got = vec![ready_rx.recv_timeout(Duration::from_secs(5)).unwrap()];
        got.push(ready_rx.recv_timeout(Duration::from_secs(5)).unwrap());
        assert_eq!(got.iter().map(|s| &**s).collect::<Vec<_>>(), ["first______", "third______"]);
        assert_eq!(urls.lock().len(), 2, "the skipped track's art is never fetched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sniffs_image_types() {
        assert_eq!(sniff_extension(&[0xFF, 0xD8, 0xFF, 0xDB]), "jpg");
        assert_eq!(sniff_extension(b"\x89PNG\r\n"), "png");
        assert_eq!(sniff_extension(b"RIFF\0\0\0\0WEBPVP8 "), "webp");
        assert_eq!(sniff_extension(b"??"), "img");
    }
}
