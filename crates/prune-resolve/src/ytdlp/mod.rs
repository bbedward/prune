//! The yt-dlp backend: runs yt-dlp as a sidecar process and reads its JSON.

pub mod install;
pub mod json;
pub mod jsrt;
pub mod visitor;

use crate::backend::{BoxFuture, ExtractRequest, StreamBackend};
use crate::config::ResolverConfig;
use crate::select::select_format;
use crate::stream::{JsRuntime, Protocol, ResolveError, StreamInfo, range_url};
use install::YtDlpTool;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use visitor::VisitorStore;

/// The ways we ask yt-dlp for a video, fastest first. Timings are in the crate README.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Strategy {
    /// visionos client with a cached visitor session: no watch page, no player JS, no
    /// manifests. One InnerTube call, no JS runtime needed (~0.45 s).
    VisionosFast,
    /// visionos client, letting yt-dlp fetch the watch page for a fresh session (~1.3 s).
    Visionos,
    /// yt-dlp's own default clients (tv_samsung and visionos anonymously; tv_downgraded, web
    /// and web_music with cookies). Needs a JS runtime. TV clients often come with a pre-roll ad, and
    /// their URLs 403 until it would have played (~5 s); the resolver waits it out.
    Default,
    /// iOS producer client: AAC only, no JS needed.
    IosProducer,
}

impl Strategy {
    pub fn name(self) -> &'static str {
        match self {
            Strategy::VisionosFast => "visionos-fast",
            Strategy::Visionos => "visionos",
            Strategy::Default => "default",
            Strategy::IosProducer => "ios_producer",
        }
    }

    fn needs_js(self) -> bool {
        matches!(self, Strategy::Default)
    }

    /// visionos and iOS don't take cookies; only `Default` signs in.
    fn uses_cookies(self) -> bool {
        matches!(self, Strategy::Default)
    }

    fn extractor_args(self, visitor: Option<&str>) -> Option<String> {
        match self {
            Strategy::VisionosFast => Some(format!(
                "youtube:player_client=visionos;player_skip=webpage,initial_data,js;skip=hls,dash;visitor_data={}",
                visitor.unwrap_or_default()
            )),
            Strategy::Visionos => Some("youtube:player_client=visionos;player_skip=js;skip=hls,dash".into()),
            Strategy::Default => None,
            Strategy::IosProducer => Some("youtube:player_client=ios_producer;player_skip=js;skip=dash".into()),
        }
    }

    /// The order to try for a config. With cookies the signed-in path goes first (Premium
    /// formats, age-restricted tracks), with the anonymous ones as fallbacks.
    pub fn plan(signed_in: bool, has_js: bool) -> Vec<Strategy> {
        let mut v = Vec::new();
        if signed_in && has_js {
            v.push(Strategy::Default);
        }
        v.extend([Strategy::VisionosFast, Strategy::Visionos]);
        if has_js && !signed_in {
            v.push(Strategy::Default);
        }
        v.push(Strategy::IosProducer);
        v
    }
}

/// Batches bigger than this are split (yt-dlp handles them one after another anyway).
const MAX_BATCH: usize = 8;
/// URLs from some sessions stop working after ~1 MiB; we probe past that.
const PROBE_MIN_LEN: u64 = 1_200_000;

type JsKey = (Option<String>, PathBuf);

pub struct YtDlpBackend {
    tool: Arc<YtDlpTool>,
    visitor: VisitorStore,
    http: parking_lot::Mutex<(Option<String>, reqwest::Client)>,
    /// The detected runtime, keyed by (configured override, bin dir).
    js: parking_lot::Mutex<Option<(JsKey, Option<JsRuntime>)>>,
    /// The data dir and visitor token behind each fast-path stream, for `url_rejected`.
    visitors_used: parking_lot::Mutex<HashMap<Arc<str>, (PathBuf, String)>>,
}

impl YtDlpBackend {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            tool: YtDlpTool::new(),
            visitor: VisitorStore::default(),
            http: parking_lot::Mutex::new((None, probe_client(None))),
            js: parking_lot::Mutex::new(None),
            visitors_used: parking_lot::Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn tool(&self) -> &Arc<YtDlpTool> {
        &self.tool
    }

    fn http(&self, proxy: &Option<String>) -> reqwest::Client {
        let mut g = self.http.lock();
        if g.0 != *proxy {
            *g = (proxy.clone(), probe_client(proxy.as_deref()));
        }
        g.1.clone()
    }

    /// The JS runtime for `cfg`, detected once per (override, bin dir).
    pub fn js_runtime(&self, cfg: &ResolverConfig) -> Option<JsRuntime> {
        let key = (cfg.js_runtime.clone(), cfg.bin_dir());
        let mut g = self.js.lock();
        if let Some((k, rt)) = &*g
            && *k == key
        {
            return rt.clone();
        }
        let rt = jsrt::detect(cfg.js_runtime.as_deref(), &cfg.bin_dir());
        tracing::debug!("JS runtime for yt-dlp: {rt:?}");
        *g = Some((key, rt.clone()));
        rt
    }

    pub async fn ensure_ytdlp(&self, cfg: &ResolverConfig) -> Result<PathBuf, ResolveError> {
        self.tool.ensure(&cfg.bin_dir(), &cfg.proxy).await
    }

    /// The strategies tried for `cfg`, in order.
    pub fn plan_for(&self, cfg: &ResolverConfig) -> Vec<Strategy> {
        let signed_in = cfg.cookies_file.as_ref().is_some_and(|p| p.is_file());
        Strategy::plan(signed_in, self.js_runtime(cfg).is_some())
    }

    /// Runs exactly the given strategies in order (for diagnostics and benchmarks; the resolver
    /// uses [`plan_for`](Self::plan_for)). Results are probed like in normal resolves.
    pub async fn extract_with(
        &self,
        ids: &[Arc<str>],
        cfg: &ResolverConfig,
        plan: &[Strategy],
    ) -> Vec<Result<StreamInfo, ResolveError>> {
        self.extract_all(ids, cfg, Some(plan)).await
    }

    async fn extract_all(
        &self,
        ids: &[Arc<str>],
        cfg: &ResolverConfig,
        plan: Option<&[Strategy]>,
    ) -> Vec<Result<StreamInfo, ResolveError>> {
        let exe = match self.tool.exe_for_resolve(&cfg.bin_dir(), &cfg.proxy).await {
            Ok(p) => p,
            Err(e) => return ids.iter().map(|_| Err(e.clone())).collect(),
        };
        let js = self.js_runtime(cfg);
        let plan = plan.map(<[Strategy]>::to_vec).unwrap_or_else(|| self.plan_for(cfg));

        let mut results: Vec<Option<Result<StreamInfo, ResolveError>>> = vec![None; ids.len()];
        let mut last_err: Vec<Option<ResolveError>> = vec![None; ids.len()];
        for strategy in plan {
            let pending: Vec<usize> = (0..ids.len()).filter(|&i| results[i].is_none()).collect();
            if pending.is_empty() {
                break;
            }
            let visitor = if strategy == Strategy::VisionosFast {
                match self.visitor.get(&cfg.data_dir, &self.http(&cfg.proxy)).await {
                    Ok(v) => Some(v),
                    Err(e) => {
                        tracing::debug!("no visitor session, skipping {}: {e}", strategy.name());
                        continue;
                    }
                }
            } else {
                None
            };
            let batch: Vec<Arc<str>> = pending.iter().map(|&i| ids[i].clone()).collect();
            let t = Instant::now();
            let mut out = self.run(&exe, strategy, &batch, cfg, js.as_ref(), visitor.as_deref()).await;
            tracing::debug!("yt-dlp {} for {} id(s) took {:?}", strategy.name(), batch.len(), t.elapsed());

            // Probe the URLs we'd play, all at once.
            let probes: Vec<_> = pending
                .iter()
                .map(|&i| {
                    let url = match out.get(&ids[i]) {
                        Some(Ok(info)) => probe_target(info, cfg),
                        _ => None,
                    };
                    let http = self.http(&cfg.proxy);
                    tokio::spawn(async move {
                        match url {
                            Some((url, headers)) => probe(&http, &url, &headers).await,
                            None => Ok(()),
                        }
                    })
                })
                .collect();
            let mut rotate = false;
            for (&i, probe) in pending.iter().zip(probes) {
                let probe = probe.await.unwrap_or(Ok(()));
                match (out.remove(&ids[i]), probe) {
                    (Some(Ok(info)), Ok(())) if !info.formats.is_empty() => {
                        if let Some(v) = &visitor {
                            let mut used = self.visitors_used.lock();
                            if used.len() > 2000 {
                                used.clear();
                            }
                            used.insert(ids[i].clone(), (cfg.data_dir.clone(), v.clone()));
                        }
                        results[i] = Some(Ok(info));
                    }
                    (Some(Ok(_)), Ok(())) => last_err[i] = Some(ResolveError::NoAudioFormat),
                    (Some(Ok(_)), Err(e)) => {
                        tracing::info!("{}: {} URL failed the probe ({e})", ids[i], strategy.name());
                        rotate = true;
                        last_err[i] = Some(e);
                    }
                    (Some(Err(e)), _) if e.is_permanent() => results[i] = Some(Err(e)),
                    (Some(Err(e)), _) => {
                        if matches!(e, ResolveError::Blocked(_)) {
                            rotate = true;
                        }
                        tracing::debug!("{}: {} failed: {e}", ids[i], strategy.name());
                        last_err[i] = Some(e);
                    }
                    (None, _) => last_err[i] = Some(ResolveError::Extractor(format!("no output for {}", ids[i]))),
                }
            }
            if rotate && let Some(v) = &visitor {
                self.visitor.rotate(&cfg.data_dir, v);
            }
        }
        results
            .into_iter()
            .zip(last_err)
            .map(|(r, e)| r.unwrap_or_else(|| Err(e.unwrap_or(ResolveError::NoAudioFormat))))
            .collect()
    }

    /// One yt-dlp process for `ids` with `strategy`.
    async fn run(
        &self,
        exe: &Path,
        strategy: Strategy,
        ids: &[Arc<str>],
        cfg: &ResolverConfig,
        js: Option<&JsRuntime>,
        visitor: Option<&str>,
    ) -> HashMap<Arc<str>, Result<StreamInfo, ResolveError>> {
        let fail = |e: ResolveError| ids.iter().map(|id| (id.clone(), Err(e.clone()))).collect();
        // A scratch dir per run: the cwd for `--write-pages` dumps and a private cookies copy
        // (yt-dlp writes its cookie jar back on exit; concurrent runs must not share one file).
        let scratch_root = cfg.data_dir.join("tmp");
        let _ = std::fs::create_dir_all(&scratch_root);
        let scratch =
            match tempfile::Builder::new().prefix("yt-dlp-").tempdir_in(&scratch_root).or_else(|_| tempfile::tempdir())
            {
                Ok(d) => d,
                Err(e) => return fail(e.into()),
            };
        let mut args: Vec<String> = vec![
            "--ignore-config".into(),
            "-j".into(),
            "--ignore-errors".into(),
            "--no-playlist".into(),
            "--no-warnings".into(),
            "--no-progress".into(),
            "--write-pages".into(),
            "--socket-timeout".into(),
            "15".into(),
            "--extractor-retries".into(),
            "1".into(),
            "--cache-dir".into(),
            cfg.data_dir.join("yt-dlp-cache").to_string_lossy().into_owned(),
        ];
        if let Some(rt) = js.filter(|_| strategy.needs_js()) {
            args.extend(["--js-runtimes".into(), jsrt::arg(rt)]);
        }
        if let Some(ea) = strategy.extractor_args(visitor) {
            args.extend(["--extractor-args".into(), ea]);
        }
        if strategy.uses_cookies()
            && let Some(src) = cfg.cookies_file.as_ref().filter(|p| p.is_file())
        {
            let copy = scratch.path().join("cookies.txt");
            match std::fs::copy(src, &copy) {
                Ok(_) => args.extend(["--cookies".into(), copy.to_string_lossy().into_owned()]),
                Err(e) => tracing::warn!("can't read cookies file {}: {e}", src.display()),
            }
        }
        if let Some(p) = cfg.proxy.as_ref().filter(|p| !p.is_empty()) {
            args.extend(["--proxy".into(), p.clone()]);
        }
        args.push("--".into());
        args.extend(ids.iter().map(|id| format!("https://music.youtube.com/watch?v={id}")));

        let timeout = Duration::from_secs(40 + 10 * ids.len() as u64);
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args(&args)
            .current_dir(scratch.path())
            .env("PYTHONIOENCODING", "utf-8")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        no_window(&mut cmd);
        let output = match tokio::time::timeout(timeout, cmd.output()).await {
            Err(_) => return fail(ResolveError::Timeout(timeout)),
            Ok(Err(e)) => return fail(ResolveError::NotInstalled(format!("{}: {e}", exe.display()))),
            Ok(Ok(o)) => o,
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let dumps = read_dumps(scratch.path());
        let now = SystemTime::now();
        let source = format!("yt-dlp/{}", strategy.name());

        let mut out: HashMap<Arc<str>, Result<StreamInfo, ResolveError>> = HashMap::new();
        for line in stdout.lines().filter(|l| l.starts_with('{')) {
            match serde_json::from_str::<serde_json::Value>(line)
                .map_err(|e| ResolveError::Extractor(format!("bad JSON: {e}")))
                .and_then(|v| json::parse_info(&v, &source, now))
            {
                Ok(mut info) => {
                    json::apply_loudness(&mut info, &dumps);
                    if let Some(id) = ids.iter().find(|id| ***id == *info.video_id) {
                        out.insert(id.clone(), Ok(info));
                    }
                }
                Err(e) => tracing::warn!("yt-dlp output: {e}"),
            }
        }
        let errors = json::parse_errors(&stderr);
        for id in ids {
            if out.contains_key(id) {
                continue;
            }
            let err = match errors.get(&**id).or_else(|| errors.get("")) {
                Some(msg) => json::classify_error(msg),
                None => {
                    let tail: String = stderr.trim().lines().last().unwrap_or("").chars().take(300).collect();
                    ResolveError::Extractor(format!(
                        "exit {:?}, no output{}{tail}",
                        output.status.code(),
                        if tail.is_empty() { "" } else { ": " }
                    ))
                }
            };
            out.insert(id.clone(), Err(err));
        }
        out
    }

    /// Writes the signed-in cookies of `browser` to `out` (only YouTube/Google ones).
    pub async fn export_browser_cookies(
        &self,
        cfg: &ResolverConfig,
        browser: &str,
        out: &Path,
    ) -> Result<(), ResolveError> {
        const BROWSERS: &[&str] =
            &["brave", "chrome", "chromium", "edge", "firefox", "opera", "safari", "vivaldi", "whale"];
        // yt-dlp's syntax is BROWSER[+KEYRING][:PROFILE][::CONTAINER]; we check the browser name.
        let name = browser.split(['+', ':']).next().unwrap_or("").to_ascii_lowercase();
        if !BROWSERS.contains(&name.as_str()) {
            return Err(ResolveError::Extractor(format!(
                "unsupported browser {browser:?} (one of {})",
                BROWSERS.join(", ")
            )));
        }
        let exe = self.tool.exe_for_resolve(&cfg.bin_dir(), &cfg.proxy).await?;
        let scratch = tempfile::tempdir()?;
        let jar = scratch.path().join("cookies.txt");
        let mut cmd = tokio::process::Command::new(&exe);
        cmd.args([
            "--ignore-config",
            "--no-warnings",
            "--skip-download",
            "--no-playlist",
            "--cookies-from-browser",
            browser,
            "--cookies",
        ])
        .arg(&jar)
        .args(["--extractor-args", "youtube:player_client=visionos;player_skip=js;skip=hls,dash"]);
        if let Some(p) = cfg.proxy.as_ref().filter(|p| !p.is_empty()) {
            cmd.args(["--proxy", p]);
        }
        cmd.args(["--", "https://music.youtube.com/watch?v=LUjGtyYEi90"])
            .current_dir(scratch.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        no_window(&mut cmd);
        let output = tokio::time::timeout(Duration::from_secs(120), cmd.output())
            .await
            .map_err(|_| ResolveError::Timeout(Duration::from_secs(120)))??;
        // yt-dlp saves the jar even when extraction itself fails, so judge by the file.
        let text = std::fs::read_to_string(&jar).unwrap_or_default();
        let filtered = filter_cookies(&text);
        if !filtered.lines().any(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let msg = json::parse_errors(&stderr).into_values().next().unwrap_or_else(|| stderr.trim().to_owned());
            return Err(ResolveError::Extractor(format!(
                "no YouTube cookies found in {browser}{}{msg}",
                if msg.is_empty() { "" } else { ": " }
            )));
        }
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_private(out, filtered.as_bytes())?;
        Ok(())
    }
}

/// The URL we'd play from `info` and its headers, if it's long enough to tell a capped session.
fn probe_target(info: &StreamInfo, cfg: &ResolverConfig) -> Option<(String, Vec<(String, String)>)> {
    let f = select_format(&info.formats, &cfg.quality, cfg.prefer)?;
    let len = f.content_length?;
    // Can't probe before the URL is live (ad-gated TV URLs); those come from full sessions anyway.
    if f.protocol != Protocol::Https || len < PROBE_MIN_LEN || f.available_at.is_some_and(|t| t > SystemTime::now()) {
        return None;
    }
    Some((range_url(&f.url, len - 1, len - 1), f.headers.clone()))
}

/// Fetches the last byte. Capped sessions answer 403 past ~1 MiB. Network trouble passes: the
/// player will find out soon enough, and we don't want a flaky probe to throw away good URLs.
async fn probe(http: &reqwest::Client, url: &str, headers: &[(String, String)]) -> Result<(), ResolveError> {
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

fn probe_client(proxy: Option<&str>) -> reqwest::Client {
    install::build_client(proxy)
}

fn read_dumps(dir: &Path) -> Vec<json::PlayerLoudness> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.ends_with(".dump") && n.contains("player")
        })
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| json::parse_player_dump(&t))
        .collect()
}

/// Keeps the header and the youtube.com / google.com lines of a Netscape cookies file.
pub fn filter_cookies(text: &str) -> String {
    let mut out = String::from(
        "# Netscape HTTP Cookie File\n# Exported by Prune from the browser; YouTube and Google cookies only.\n\n",
    );
    for line in text.lines() {
        // `#HttpOnly_` prefixed lines are real cookies.
        let l = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        let domain = l.split('\t').next().unwrap_or("").trim_start_matches('.');
        let keep = ["youtube.com", "google.com"].iter().any(|d| domain == *d || domain.ends_with(&format!(".{d}")));
        if keep {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// No console window flashing up on Windows.
pub(crate) fn no_window(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd;
}

impl StreamBackend for YtDlpBackend {
    fn name(&self) -> &'static str {
        "yt-dlp"
    }

    fn extract<'a>(&'a self, req: ExtractRequest<'a>) -> BoxFuture<'a, Vec<Result<StreamInfo, ResolveError>>> {
        Box::pin(async move {
            let mut all = Vec::with_capacity(req.video_ids.len());
            for chunk in req.video_ids.chunks(MAX_BATCH) {
                all.extend(self.extract_all(chunk, req.config, None).await);
            }
            all
        })
    }

    fn url_rejected(&self, info: &StreamInfo) {
        let used = self.visitors_used.lock().remove(&info.video_id);
        if let Some((dir, v)) = used {
            self.visitor.rotate(&dir, &v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans() {
        use Strategy::*;
        assert_eq!(Strategy::plan(false, true), vec![VisionosFast, Visionos, Default, IosProducer]);
        assert_eq!(Strategy::plan(false, false), vec![VisionosFast, Visionos, IosProducer]);
        assert_eq!(Strategy::plan(true, true), vec![Default, VisionosFast, Visionos, IosProducer]);
        assert!(VisionosFast.extractor_args(Some("CgtX")).unwrap().ends_with("visitor_data=CgtX"));
    }

    #[test]
    fn cookie_filter() {
        let jar = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc\n#HttpOnly_.google.com\tTRUE\t/\tTRUE\t0\tSID\tdef\n.example.com\tTRUE\t/\tFALSE\t0\tx\ty\nmusic.youtube.com\tFALSE\t/\tFALSE\t0\tz\t1\n.notyoutube.com\tTRUE\t/\tFALSE\t0\tq\tw\n";
        let f = filter_cookies(jar);
        assert!(f.contains("SAPISID"));
        assert!(f.contains("#HttpOnly_.google.com"));
        assert!(f.contains("music.youtube.com"));
        assert!(!f.contains("example.com"));
        assert!(!f.contains("notyoutube"));
    }
}
