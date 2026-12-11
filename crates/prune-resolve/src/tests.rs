//! The resolver's cache, dedupe, prefetch and backend order, against fake backends.

use crate::stream::from_unix_secs;
use crate::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

struct FakeBackend {
    calls: AtomicUsize,
    ids_seen: parking_lot::Mutex<Vec<Vec<String>>>,
    running: AtomicUsize,
    max_running: AtomicUsize,
    delay: Duration,
    rejected: AtomicUsize,
    /// Seconds until expiry for the URLs it hands out.
    ttl: u64,
}

impl FakeBackend {
    fn new(delay_ms: u64, ttl: u64) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            ids_seen: Default::default(),
            running: AtomicUsize::new(0),
            max_running: AtomicUsize::new(0),
            delay: Duration::from_millis(delay_ms),
            rejected: AtomicUsize::new(0),
            ttl,
        })
    }
}

impl StreamBackend for FakeBackend {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn extract<'a>(&'a self, req: ExtractRequest<'a>) -> BoxFuture<'a, Vec<Result<StreamInfo, ResolveError>>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.ids_seen.lock().push(req.video_ids.iter().map(|s| s.to_string()).collect());
            let n = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_running.fetch_max(n, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            self.running.fetch_sub(1, Ordering::SeqCst);
            let exp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() + self.ttl;
            req.video_ids
                .iter()
                .map(|id| {
                    if id.starts_with("gone") {
                        return Err(ResolveError::Unavailable("Video unavailable".into()));
                    }
                    let format = |itag: u32, codec: Codec, kbps: u32| AudioFormat {
                        itag,
                        format_id: itag.to_string(),
                        url: format!("https://x.googlevideo.com/videoplayback?expire={exp}&itag={itag}&id={id}"),
                        protocol: Protocol::Https,
                        mime: String::new(),
                        codec,
                        bitrate: Some(kbps * 1000),
                        sample_rate: None,
                        channels: None,
                        content_length: None,
                        duration: None,
                        expires_at: from_unix_secs(exp),
                        available_at: None,
                        headers: Vec::new(),
                        loudness_db: None,
                        drc: false,
                        language_preference: -1,
                    };
                    Ok(StreamInfo {
                        video_id: id.clone(),
                        title: Some("t".into()),
                        duration: None,
                        loudness_db: None,
                        formats: vec![format(251, Codec::Opus, 140), format(140, Codec::Aac, 128)],
                        source: "fake".into(),
                    })
                })
                .collect()
        })
    }
    fn url_rejected(&self, _info: &StreamInfo) {
        self.rejected.fetch_add(1, Ordering::SeqCst);
    }
}

fn fake_resolver(b: &Arc<FakeBackend>) -> Resolver {
    let tmp = std::env::temp_dir().join("prune-resolve-unit");
    Resolver::with_backends(ResolverConfig::new(tmp), vec![b.clone() as Arc<dyn StreamBackend>])
}

#[tokio::test]
async fn concurrent_resolves_share_one_job_and_cache() {
    let b = FakeBackend::new(100, 6 * 3600);
    let r = fake_resolver(&b);
    let tasks: Vec<_> = (0..10)
        .map(|_| {
            let r = r.clone();
            tokio::spawn(async move { r.resolve("LUjGtyYEi90").await })
        })
        .collect();
    for t in tasks {
        assert_eq!(t.await.unwrap().unwrap().itag, 251);
    }
    assert_eq!(b.calls.load(Ordering::SeqCst), 1);

    // Cached now.
    let s = r.resolve("LUjGtyYEi90").await.unwrap();
    assert_eq!(b.calls.load(Ordering::SeqCst), 1);

    // A quality change re-picks from the cached formats without extracting again.
    let mut cfg = (*r.config()).clone();
    cfg.prefer = CodecPreference::Aac;
    r.set_config(cfg.clone());
    assert_eq!(r.resolve("LUjGtyYEi90").await.unwrap().itag, 140);
    assert_eq!(b.calls.load(Ordering::SeqCst), 1);

    // A proxy change drops the cache.
    cfg.proxy = Some("http://127.0.0.1:9".into());
    r.set_config(cfg);
    r.resolve("LUjGtyYEi90").await.unwrap();
    assert_eq!(b.calls.load(Ordering::SeqCst), 2);

    // Invalidate forces a new extraction and tells the backend.
    r.invalidate("LUjGtyYEi90");
    assert_eq!(b.rejected.load(Ordering::SeqCst), 1);
    r.resolve("LUjGtyYEi90").await.unwrap();
    assert_eq!(b.calls.load(Ordering::SeqCst), 3);
    assert!(s.url.contains("expire="));

    let st = r.status().await;
    assert_eq!(st.cached, 1);
    assert_eq!(st.in_flight, 0);
    assert_eq!(st.last_source.as_deref(), Some("fake"));
}

#[tokio::test]
async fn near_expiry_is_not_served_from_cache() {
    // URLs expiring in 30 s are inside the 60 s margin: every resolve extracts again.
    let b = FakeBackend::new(1, 30);
    let r = fake_resolver(&b);
    r.resolve("LUjGtyYEi90").await.unwrap();
    r.resolve("LUjGtyYEi90").await.unwrap();
    assert_eq!(b.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn errors_are_shared_and_not_cached() {
    let b = FakeBackend::new(50, 6 * 3600);
    let r = fake_resolver(&b);
    let (a, c) = tokio::join!(r.resolve("gone1234567"), r.resolve("gone1234567"));
    assert!(matches!(a, Err(ResolveError::Unavailable(_))));
    assert!(matches!(c, Err(ResolveError::Unavailable(_))));
    assert_eq!(b.calls.load(Ordering::SeqCst), 1);
    assert!(r.resolve("gone1234567").await.is_err());
    assert_eq!(b.calls.load(Ordering::SeqCst), 2);
    assert!(r.status().await.last_error.unwrap().contains("gone1234567"));
    assert!(matches!(r.resolve("not an id").await, Err(ResolveError::InvalidId(_))));
}

#[tokio::test]
async fn prefetch_batches_with_two_at_once_and_resolve_joins() {
    let b = FakeBackend::new(150, 6 * 3600);
    let r = fake_resolver(&b);
    let ids: Vec<String> = (0..12).map(|i| format!("prefetch{i:03}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    r.prefetch(&refs);
    // Prefetching the same ids again is a no-op.
    tokio::time::sleep(Duration::from_millis(20)).await;
    r.prefetch(&refs);
    // A foreground resolve of a prefetched id joins its job (or hits the cache).
    let s = r.resolve("prefetch000").await.unwrap();
    assert_eq!(&*s.video_id, "prefetch000");
    for _ in 0..100 {
        if r.status().await.cached == 12 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(r.status().await.cached, 12);
    assert_eq!(b.calls.load(Ordering::SeqCst), 3, "12 ids in batches of {PREFETCH_BATCH}");
    assert!(b.max_running.load(Ordering::SeqCst) <= PREFETCH_CONCURRENCY);
    assert!(b.ids_seen.lock().iter().all(|batch| batch.len() <= PREFETCH_BATCH));
}

#[tokio::test]
async fn foreground_does_not_wait_for_queued_prefetch() {
    let b = FakeBackend::new(300, 6 * 3600);
    let r = fake_resolver(&b);
    let ids: Vec<String> = (0..12).map(|i| format!("queued{i:05}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    r.prefetch(&refs); // 3 batches, 2 run at once, the third queues.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let t = std::time::Instant::now();
    // In the queued third batch: resolved on its own right away rather than after ~600 ms.
    r.resolve("queued00010").await.unwrap();
    assert!(t.elapsed() < Duration::from_millis(500), "took {:?}", t.elapsed());
}

/// Fails every id (retryably) and logs its name, to see the order backends are tried in.
struct OrderBackend {
    name: &'static str,
    signs_in: bool,
    /// Turned off by `ResolverConfig::native`, like the native backend.
    native: bool,
    log: Arc<parking_lot::Mutex<Vec<&'static str>>>,
}

impl StreamBackend for OrderBackend {
    fn name(&self) -> &'static str {
        self.name
    }
    fn enabled(&self, config: &ResolverConfig) -> bool {
        !self.native || config.native
    }
    fn signs_in(&self, config: &ResolverConfig) -> bool {
        self.signs_in && config.cookies_file.is_some()
    }
    fn extract<'a>(&'a self, req: ExtractRequest<'a>) -> BoxFuture<'a, Vec<Result<StreamInfo, ResolveError>>> {
        self.log.lock().push(self.name);
        Box::pin(async move { req.video_ids.iter().map(|_| Err(ResolveError::Blocked("no".into()))).collect() })
    }
}

#[tokio::test]
async fn backend_order() {
    let log = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let backend = |name, native, signs_in| {
        Arc::new(OrderBackend { name, signs_in, native, log: log.clone() }) as Arc<dyn StreamBackend>
    };
    let mut cfg = ResolverConfig::new(std::env::temp_dir().join("prune-resolve-unit"));
    let r = Resolver::with_backends(cfg.clone(), vec![backend("native", true, false), backend("yt-dlp", false, true)]);
    let tried = async |id: &str| {
        assert!(matches!(r.resolve(id).await, Err(ResolveError::Blocked(_))));
        std::mem::take(&mut *log.lock())
    };
    assert_eq!(tried("order000001").await, ["native", "yt-dlp"]);

    // Signed in: the backend that takes the cookies goes first.
    cfg.cookies_file = Some("/nonexistent/cookies.txt".into());
    r.set_config(cfg.clone());
    assert_eq!(tried("order000002").await, ["yt-dlp", "native"]);

    // Native turned off.
    cfg.cookies_file = None;
    cfg.native = false;
    r.set_config(cfg);
    assert_eq!(tried("order000003").await, ["yt-dlp"]);
}
