//! Live tests of the native backend against YouTube. Run with:
//!
//! ```sh
//! cargo test -p prune-resolve --test native_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Each run starts from an empty data dir, so the first resolve also fetches a visitor session.

use prune_resolve::{
    CodecPreference, NativeBackend, Quality, ResolvedStream, Resolver, ResolverConfig, StreamBackend, select_format,
    to_resolved,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

const IDS: [&str; 2] = ["LUjGtyYEi90", "7fv84nPfTH0"];

/// GETs `url` with the stream's headers; returns (status, body length).
async fn fetch(s: &ResolvedStream, url: &str) -> (u16, usize) {
    // Not `reqwest::Client::new()`: its native roots are empty on Android and iOS.
    let http = prune_resolve::http_client(None);
    let mut req = http.get(url).timeout(Duration::from_secs(20));
    for (k, v) in &s.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let resp = req.send().await.expect("request");
    let status = resp.status().as_u16();
    let body = resp.bytes().await.map(|b| b.len()).unwrap_or(0);
    (status, body)
}

async fn check_plays(s: &ResolvedStream) {
    let (status, len) = fetch(s, &s.range_url(0, 65_535)).await;
    assert_eq!((status, len), (200, 65_536), "{}: first 64 KiB", s.video_id);
    let total = s.content_length.expect("content length");
    let (status, len) = fetch(s, &s.range_url(total - 65_536, total - 1)).await;
    assert_eq!((status, len), (200, 65_536), "{}: last 64 KiB", s.video_id);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "network: resolves real videos through InnerTube"]
async fn native_resolves_and_plays_to_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = ResolverConfig::new(dir.path());
    let backend = NativeBackend::new();

    for round in 0..2 {
        for (n, id) in IDS.iter().enumerate() {
            let label = if round + n == 0 { "cold (fetches a visitor session)" } else { "warm" };
            let t = Instant::now();
            let info = backend.extract_one(id, &cfg).await.expect("resolves");
            let took = t.elapsed();
            let f = select_format(&info.formats, &Quality::Best, CodecPreference::Opus).unwrap();
            let s = to_resolved(&info, f);
            eprintln!(
                "{id} {label}: {took:?}  itag={} {} bitrate={:?} rate={:?} len={:?} dur={:?} loudness={:?} title={:?}",
                s.itag, s.mime, s.bitrate, s.sample_rate, s.content_length, s.duration, s.loudness_db, s.title
            );
            if round == 0 {
                let mut itags: Vec<u32> = info.formats.iter().map(|f| f.itag).collect();
                itags.sort();
                eprintln!("  formats: {itags:?}");
                assert_eq!(s.itag, 251);
                assert!(info.formats.iter().any(|f| f.itag == 140));
                assert!(s.loudness_db.is_some());
                assert!(s.expires_at > std::time::SystemTime::now() + Duration::from_secs(3600));
                check_plays(&s).await;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "network: resolves real videos through InnerTube"]
async fn resolver_with_only_the_native_backend() {
    let dir = tempfile::tempdir().unwrap();
    let r =
        Resolver::with_backends(ResolverConfig::new(dir.path()), vec![NativeBackend::new() as Arc<dyn StreamBackend>]);

    for id in IDS {
        let t = Instant::now();
        let s = r.resolve(id).await.expect("resolves");
        eprintln!("resolve {id}: {:?} itag={}", t.elapsed(), s.itag);
        check_plays(&s).await;
    }
    assert_eq!(r.status().await.last_source.as_deref(), Some("native/visionos"));

    let t = Instant::now();
    let again = r.resolve(IDS[0]).await.unwrap();
    assert!(t.elapsed() < Duration::from_millis(50), "cached");
    assert_eq!(again.itag, 251);

    // A batch, as prefetch sends it, runs concurrently.
    let ids = ["dQw4w9WgXcQ", "kXYiU_JCYtU", "fJ9rUzIMcZQ", "hTWKbfoikeg"];
    let t = Instant::now();
    r.prefetch(&ids);
    while r.status().await.cached < IDS.len() + ids.len() {
        assert!(t.elapsed() < Duration::from_secs(30), "prefetch took too long");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    eprintln!("prefetch of {} ids: {:?}", ids.len(), t.elapsed());

    let e = r.resolve("xxxxxxxxxxx").await.unwrap_err();
    eprintln!("unavailable id: {e}");
    assert!(e.is_permanent(), "{e:?}");
}
