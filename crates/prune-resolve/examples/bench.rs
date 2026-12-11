//! Times the native backend and each yt-dlp strategy, and checks the URLs play to the end.
//!
//! ```sh
//! cargo run -p prune-resolve --example bench -- [rounds] [video ids...]
//! ```
//!
//! Uses `$PRUNE_RESOLVE_LIVE_DIR` (default `$TMPDIR/prune-resolve-live`) as the data dir.

use prune_resolve::{
    CodecPreference, NativeBackend, Quality, ResolveError, ResolverConfig, Strategy, StreamInfo, YtDlpBackend,
    select_format,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let rounds: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(3);
    let mut ids: Vec<Arc<str>> = args.map(Arc::from).collect();
    if ids.is_empty() {
        ids = ["LUjGtyYEi90", "dQw4w9WgXcQ", "kXYiU_JCYtU", "fJ9rUzIMcZQ"].into_iter().map(Arc::from).collect();
    }
    let dir = std::env::var_os("PRUNE_RESOLVE_LIVE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("prune-resolve-live"));
    let cfg = ResolverConfig::new(dir);
    let backend = YtDlpBackend::new();
    let exe = backend.ensure_ytdlp(&cfg).await.expect("yt-dlp");
    println!("yt-dlp: {}  js runtime: {:?}", exe.display(), backend.js_runtime(&cfg).map(|r| r.path));
    let http = reqwest::Client::new();
    let native = NativeBackend::new();

    for strategy in [
        None,
        Some(Strategy::VisionosFast),
        Some(Strategy::Visionos),
        Some(Strategy::Default),
        Some(Strategy::IosProducer),
    ] {
        let name = strategy.map_or("native", Strategy::name);
        let mut times = Vec::new();
        let mut ok = 0;
        let mut total = 0;
        for round in 0..rounds {
            let id = ids[round % ids.len()].clone();
            let t = Instant::now();
            let r: Result<StreamInfo, ResolveError> = match strategy {
                None => native.extract_one(&id, &cfg).await,
                Some(s) => backend.extract_with(std::slice::from_ref(&id), &cfg, &[s]).await.pop().unwrap(),
            };
            let mut elapsed = t.elapsed();
            total += 1;
            let info = match r {
                Ok(i) => i,
                Err(e) => {
                    println!("  {name:<14} {id}: error: {e}");
                    times.push(elapsed);
                    continue;
                }
            };
            let f = select_format(&info.formats, &Quality::Best, CodecPreference::Opus).unwrap();
            // Time to playable includes any ad wait.
            if let Some(wait) = f.available_at.and_then(|a| a.duration_since(SystemTime::now()).ok()) {
                tokio::time::sleep(wait + Duration::from_millis(200)).await;
                elapsed = t.elapsed();
            }
            times.push(elapsed);
            let len = f.content_length.unwrap_or(1);
            let tail = format!("{}&range={}-{}", f.url, len.saturating_sub(65_536), len - 1);
            let mut req = http.get(&tail);
            for (k, v) in &f.headers {
                req = req.header(k.as_str(), v.as_str());
            }
            let status = req.send().await.map(|r| r.status().as_u16()).unwrap_or(0);
            if status == 200 || status == 206 {
                ok += 1;
            }
            println!("  {name:<14} {id}: {:>6.2}s itag {} tail HTTP {status}", elapsed.as_secs_f64(), f.itag);
        }
        times.sort();
        let med = times.get(times.len() / 2).copied().unwrap_or_default();
        println!(
            "{name:<14} median {:.2}s  min {:.2}s  max {:.2}s  playable {ok}/{total}\n",
            med.as_secs_f64(),
            times.first().copied().unwrap_or_default().as_secs_f64(),
            times.last().copied().unwrap_or_default().as_secs_f64()
        );
    }

    // One process for several ids (what prefetch does).
    let t = Instant::now();
    let rs = backend.extract_with(&ids, &cfg, &[Strategy::VisionosFast]).await;
    println!(
        "batch of {} (visionos-fast, one process): {:.2}s, {} ok",
        ids.len(),
        t.elapsed().as_secs_f64(),
        rs.iter().filter(|r| r.is_ok()).count()
    );
}
