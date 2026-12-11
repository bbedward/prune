//! Live tests of the default resolver (native backend, yt-dlp fallback) against YouTube. Run with:
//!
//! ```sh
//! cargo test -p prune-resolve --test live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! yt-dlp is installed into `$PRUNE_RESOLVE_LIVE_DIR` (default: `$TMPDIR/prune-resolve-live`) on
//! first run and reused after that.

use prune_resolve::{CodecPreference, Quality, ResolvedStream, Resolver, ResolverConfig};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const ID: &str = "LUjGtyYEi90";

fn data_dir() -> PathBuf {
    std::env::var_os("PRUNE_RESOLVE_LIVE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("prune-resolve-live"))
}

/// GETs `url` with the stream's headers; returns (status, body length).
async fn fetch(s: &ResolvedStream, url: &str) -> (u16, usize) {
    let http = reqwest::Client::new();
    let mut req = http.get(url).timeout(Duration::from_secs(20));
    for (k, v) in &s.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let resp = req.send().await.expect("request");
    let status = resp.status().as_u16();
    let body = resp.bytes().await.map(|b| b.len()).unwrap_or(0);
    (status, body)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "network: resolves a real video with yt-dlp"]
async fn resolve_and_fetch_first_64k() {
    let r = Resolver::new(ResolverConfig::new(data_dir()));

    let t = Instant::now();
    let exe = r.ensure_ytdlp().await.expect("yt-dlp installs");
    eprintln!("ensure_ytdlp: {:?} -> {}", t.elapsed(), exe.display());

    let t = Instant::now();
    let s = r.resolve(ID).await.expect("resolves");
    let cold = t.elapsed();
    eprintln!(
        "resolve (cold): {cold:?}  itag={} codec={:?} mime={} bitrate={:?} rate={:?} len={:?} dur={:?} loudness={:?} title={:?}",
        s.itag, s.codec, s.mime, s.bitrate, s.sample_rate, s.content_length, s.duration, s.loudness_db, s.title
    );
    let st = r.status().await;
    eprintln!("status: {st:#?}");
    assert_eq!(&*s.video_id, ID);
    assert_eq!(s.itag, 251, "default Best + Opus on an anonymous session");
    assert!(s.expires_at > std::time::SystemTime::now() + Duration::from_secs(3600));

    let (status, len) = fetch(&s, &s.range_url(0, 65_535)).await;
    eprintln!("GET &range=0-65535 -> HTTP {status}, {len} bytes");
    assert!(status == 200 || status == 206, "HTTP {status}");
    assert_eq!(len, 65_536);

    // Past the ~1 MiB point where PO-token-less sessions get cut off.
    let total = s.content_length.expect("content length");
    let (status, len) = fetch(&s, &s.range_url(total - 65_536, total - 1)).await;
    eprintln!("GET last 64 KiB -> HTTP {status}, {len} bytes");
    assert!(status == 200 || status == 206, "tail HTTP {status}");

    // Cached.
    let t = Instant::now();
    let again = r.resolve(ID).await.unwrap();
    eprintln!("resolve (cached): {:?}", t.elapsed());
    assert_eq!(again.url, s.url);
    assert!(t.elapsed() < Duration::from_millis(50));

    // Codec preference re-picks from the cache.
    let mut cfg = (*r.config()).clone();
    cfg.prefer = CodecPreference::Aac;
    cfg.quality = Quality::High;
    r.set_config(cfg);
    let aac = r.resolve(ID).await.unwrap();
    assert_eq!(aac.itag, 140);
    eprintln!("AAC: {} {:?}", aac.mime, aac.bitrate);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "network: resolves real videos with yt-dlp"]
async fn concurrent_and_prefetch() {
    let dir = data_dir();
    let r = Resolver::new(ResolverConfig::new(&dir));
    r.ensure_ytdlp().await.expect("yt-dlp installs");

    // Ten callers, one extraction.
    let id = "dQw4w9WgXcQ";
    r.invalidate(id);
    let t = Instant::now();
    let tasks: Vec<_> = (0..10)
        .map(|_| {
            let r = r.clone();
            tokio::spawn(async move { r.resolve(id).await })
        })
        .collect();
    let mut urls = Vec::new();
    for t in tasks {
        urls.push(t.await.unwrap().expect("resolves").url);
    }
    eprintln!("10 concurrent resolves of one id: {:?}", t.elapsed());
    assert!(urls.windows(2).all(|w| w[0] == w[1]), "all callers share one result");

    // Prefetch a batch, then resolve from cache.
    let ids = ["kXYiU_JCYtU", "fJ9rUzIMcZQ", "hTWKbfoikeg", "9bZkp7q19f0"];
    let t = Instant::now();
    let before = r.status().await.cached;
    r.prefetch(&ids);
    // Not `in_flight == 0`: the prefetch registers its ids from a spawned task.
    while r.status().await.cached < before + ids.len() {
        assert!(t.elapsed() < Duration::from_secs(60), "prefetch took too long");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    eprintln!("prefetch of {} ids: {:?}", ids.len(), t.elapsed());
    for id in ids {
        let t = Instant::now();
        let s = r.resolve(id).await.expect("prefetched id resolves");
        assert!(t.elapsed() < Duration::from_millis(50), "{id} was not cached ({:?})", t.elapsed());
        let (status, _) = fetch(&s, &s.range_url(0, 65_535)).await;
        assert!(status == 200 || status == 206);
    }

    // Errors come back as errors, not hangs.
    let e = r.resolve("xxxxxxxxxxx").await.unwrap_err();
    eprintln!("unavailable id: {e}");
    assert!(e.is_permanent(), "{e:?}");
}
