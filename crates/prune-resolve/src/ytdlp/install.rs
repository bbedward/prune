//! Installing and updating yt-dlp in `data_dir/bin`.
//!
//! We install the PyInstaller *onedir* build (`yt-dlp_macos.zip`, `yt-dlp_linux.zip`,
//! `yt-dlp_win.zip`…) when the platform has one: the single-file builds unpack ~35 MB of Python
//! into a temp dir on every run, which costs ~3 s per call on macOS; the onedir build starts in
//! ~0.13 s. The single-file binary is the fallback. Every download is checked against the
//! release's `SHA2-256SUMS`.

use crate::stream::{ResolveError, from_unix_secs, unix_secs};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const REPO: &str = "yt-dlp/yt-dlp";
const META_FILE: &str = "yt-dlp.json";
pub const UPDATE_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const USER_AGENT: &str = concat!("prune/", env!("CARGO_PKG_VERSION"), " (+https://github.com/bbedward/prune)");

/// Release assets for this platform: (onedir zip, single binary).
pub fn platform_assets() -> Option<(Option<&'static str>, &'static str)> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    Some(match (os, arch) {
        ("macos", _) => (Some("yt-dlp_macos.zip"), "yt-dlp_macos"),
        ("linux", "x86_64") => (Some("yt-dlp_linux.zip"), "yt-dlp_linux"),
        ("linux", "aarch64") => (Some("yt-dlp_linux_aarch64.zip"), "yt-dlp_linux_aarch64"),
        // No single-file armv7l build; `yt-dlp` is the zipapp (needs python3 >= 3.10).
        ("linux", "arm") => (Some("yt-dlp_linux_armv7l.zip"), "yt-dlp"),
        ("windows", "x86_64") => (Some("yt-dlp_win.zip"), "yt-dlp.exe"),
        ("windows", "aarch64") => (Some("yt-dlp_win_arm64.zip"), "yt-dlp_arm64.exe"),
        ("windows", "x86") => (Some("yt-dlp_win_x86.zip"), "yt-dlp_x86.exe"),
        _ => return None,
    })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Meta {
    version: String,
    /// Relative to the bin dir.
    exe: String,
    asset: String,
    /// Unix seconds of the last check for a newer release.
    checked_at: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub exe: PathBuf,
    pub version: Option<String>,
    /// Ours to update (false for `PRUNE_YTDLP` or a yt-dlp found on PATH).
    pub managed: bool,
    pub checked_at: Option<SystemTime>,
}

pub struct YtDlpTool {
    http: parking_lot::Mutex<(Option<String>, reqwest::Client)>,
    lock: tokio::sync::Mutex<()>,
    /// Set when an update check is running in the background.
    checking: std::sync::atomic::AtomicBool,
}

impl YtDlpTool {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            http: parking_lot::Mutex::new((None, build_client(None))),
            lock: tokio::sync::Mutex::new(()),
            checking: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn client(&self, proxy: &Option<String>) -> reqwest::Client {
        let mut g = self.http.lock();
        if g.0 != *proxy {
            *g = (proxy.clone(), build_client(proxy.as_deref()));
        }
        g.1.clone()
    }

    /// What's installed now, without touching the network.
    pub fn current(&self, bin_dir: &Path) -> Option<Installed> {
        if let Some(p) = std::env::var_os("PRUNE_YTDLP").map(PathBuf::from) {
            return Some(Installed { exe: p, version: None, managed: false, checked_at: None });
        }
        if let Some(meta) = read_meta(bin_dir) {
            let exe = bin_dir.join(&meta.exe);
            if exe.is_file() {
                return Some(Installed {
                    exe,
                    version: Some(meta.version),
                    managed: true,
                    checked_at: Some(from_unix_secs(meta.checked_at)),
                });
            }
        }
        None
    }

    /// The yt-dlp to run for a resolve: the installed one (kicking off a daily update check in the
    /// background), else install now, else one on PATH.
    pub async fn exe_for_resolve(
        self: &Arc<Self>,
        bin_dir: &Path,
        proxy: &Option<String>,
    ) -> Result<PathBuf, ResolveError> {
        if let Some(inst) = self.current(bin_dir) {
            if inst.managed
                && check_due(inst.checked_at)
                && !self.checking.swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                let me = self.clone();
                let (bin_dir, proxy) = (bin_dir.to_path_buf(), proxy.clone());
                tokio::spawn(async move {
                    if let Err(e) = me.ensure(&bin_dir, &proxy).await {
                        tracing::warn!("yt-dlp update check failed: {e}");
                    }
                    me.checking.store(false, std::sync::atomic::Ordering::Release);
                });
            }
            return Ok(inst.exe);
        }
        self.ensure(bin_dir, proxy).await
    }

    /// Installs yt-dlp if missing and updates it if the last check is more than a day old.
    pub async fn ensure(&self, bin_dir: &Path, proxy: &Option<String>) -> Result<PathBuf, ResolveError> {
        let _g = self.lock.lock().await;
        if let Some(p) = std::env::var_os("PRUNE_YTDLP") {
            return Ok(PathBuf::from(p));
        }
        let installed = self.current(bin_dir);
        if let Some(inst) = &installed
            && !check_due(inst.checked_at)
        {
            return Ok(inst.exe.clone());
        }
        let http = self.client(proxy);
        let latest = match latest_tag(&http).await {
            Ok(t) => t,
            Err(e) => {
                return match installed {
                    // Offline or rate-limited: keep what we have, try again later.
                    Some(inst) => {
                        tracing::warn!("yt-dlp update check failed: {e}");
                        Ok(inst.exe)
                    }
                    None => which_ytdlp().ok_or_else(|| ResolveError::NotInstalled(format!("download failed: {e}"))),
                };
            }
        };
        if let Some(inst) = &installed {
            if inst.version.as_deref() == Some(latest.as_str()) {
                let mut meta = read_meta(bin_dir).unwrap_or_default();
                meta.checked_at = unix_secs(SystemTime::now());
                write_meta(bin_dir, &meta)?;
                return Ok(inst.exe.clone());
            }
            tracing::info!("updating yt-dlp {:?} -> {latest}", inst.version);
        }
        match install(&http, bin_dir, &latest).await {
            Ok(exe) => Ok(exe),
            Err(e) => match installed {
                Some(inst) => {
                    tracing::warn!("yt-dlp update to {latest} failed: {e}");
                    Ok(inst.exe)
                }
                None => which_ytdlp().ok_or(e),
            },
        }
    }
}

fn check_due(checked_at: Option<SystemTime>) -> bool {
    checked_at.is_none_or(|t| SystemTime::now().duration_since(t).map_or(true, |d| d >= UPDATE_INTERVAL))
}

pub(crate) fn build_client(proxy: Option<&str>) -> reqwest::Client {
    let mut b = reqwest::Client::builder().user_agent(USER_AGENT).connect_timeout(Duration::from_secs(15));
    if let Some(p) = proxy.filter(|p| !p.is_empty()) {
        match reqwest::Proxy::all(p) {
            Ok(p) => b = b.proxy(p),
            Err(e) => tracing::warn!("ignoring proxy {p:?}: {e}"),
        }
    }
    b.build().unwrap_or_default()
}

fn read_meta(bin_dir: &Path) -> Option<Meta> {
    serde_json::from_slice(&std::fs::read(bin_dir.join(META_FILE)).ok()?).ok()
}

fn write_meta(bin_dir: &Path, meta: &Meta) -> Result<(), ResolveError> {
    let tmp = bin_dir.join(format!("{META_FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(meta).map_err(|e| ResolveError::Io(e.to_string()))?)?;
    std::fs::rename(&tmp, bin_dir.join(META_FILE))?;
    Ok(())
}

/// A `yt-dlp` on PATH, as a last resort.
fn which_ytdlp() -> Option<PathBuf> {
    let name = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(unix) {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// The latest release tag, from the GitHub API, else from the `/releases/latest` redirect.
async fn latest_tag(http: &reqwest::Client) -> Result<String, ResolveError> {
    let api = async {
        let v: serde_json::Value = http
            .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
            .header("Accept", "application/vnd.github+json")
            .timeout(Duration::from_secs(20))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        v.get("tag_name")
            .and_then(|t| t.as_str())
            .map(str::to_owned)
            .ok_or_else(|| ResolveError::Network("release without tag_name".into()))
    };
    match api.await {
        Ok(t) => Ok(t),
        Err(e) => {
            tracing::debug!("GitHub API failed ({e}), trying the releases/latest redirect");
            let resp = http
                .get(format!("https://github.com/{REPO}/releases/latest"))
                .timeout(Duration::from_secs(20))
                .send()
                .await?;
            let path = resp.url().path().to_owned();
            path.rsplit_once("/tag/").map(|(_, t)| t.to_owned()).filter(|t| !t.is_empty()).ok_or(e)
        }
    }
}

/// Parses a `SHA2-256SUMS` file into (file name, hex digest) pairs.
pub fn parse_sums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let hash = it.next()?.to_ascii_lowercase();
            let name = it.next()?.trim_start_matches('*').to_owned();
            (hash.len() == 64).then_some((name, hash))
        })
        .collect()
}

async fn install(http: &reqwest::Client, bin_dir: &Path, tag: &str) -> Result<PathBuf, ResolveError> {
    let (zip_asset, bin_asset) = platform_assets().ok_or_else(|| {
        ResolveError::NotInstalled(format!("no yt-dlp build for {}-{}", std::env::consts::OS, std::env::consts::ARCH))
    })?;
    std::fs::create_dir_all(bin_dir)?;
    let base = format!("https://github.com/{REPO}/releases/download/{tag}");
    let sums = http
        .get(format!("{base}/SHA2-256SUMS"))
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let sums = parse_sums(&sums);
    let digest_of = |asset: &str| sums.iter().find(|(n, _)| n == asset).map(|(_, h)| h.clone());

    let dir_name = format!("yt-dlp-{tag}");
    let final_dir = bin_dir.join(&dir_name);
    let mut result = Err(ResolveError::NotInstalled("nothing tried".into()));
    if let Some(zip_asset) = zip_asset {
        result = install_zip(http, bin_dir, &base, zip_asset, digest_of(zip_asset), &final_dir)
            .await
            .map(|exe| (exe, zip_asset));
        if let Err(e) = &result {
            tracing::warn!("installing {zip_asset} failed ({e}); trying {bin_asset}");
        }
    }
    if result.is_err() {
        result = install_binary(http, bin_dir, &base, bin_asset, digest_of(bin_asset), &final_dir)
            .await
            .map(|exe| (exe, bin_asset));
    }
    let (exe, asset) = result?;

    // First run warms the OS's code-signing checks (~3 s on macOS) and proves the build runs.
    let version = run_version(&exe).await?;
    if version != tag {
        tracing::warn!("yt-dlp {tag} reports version {version}");
    }
    let rel = exe.strip_prefix(bin_dir).unwrap_or(&exe).to_string_lossy().into_owned();
    write_meta(
        bin_dir,
        &Meta { version: tag.to_owned(), exe: rel, asset: asset.to_owned(), checked_at: unix_secs(SystemTime::now()) },
    )?;
    // Old versions go once nothing points at them (best effort; Windows keeps running ones locked).
    if let Ok(rd) = std::fs::read_dir(bin_dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("yt-dlp-") && name != dir_name {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    tracing::info!("installed yt-dlp {tag} at {}", exe.display());
    Ok(exe)
}

/// Downloads `url` to `dest`, returning the SHA-256 hex digest.
async fn download(http: &reqwest::Client, url: &str, dest: &Path) -> Result<String, ResolveError> {
    use tokio::io::AsyncWriteExt;
    let mut resp = http.get(url).timeout(Duration::from_secs(600)).send().await?.error_for_status()?;
    let mut file = tokio::fs::File::create(dest).await?;
    let mut hasher = Sha256::new();
    while let Some(chunk) = resp.chunk().await? {
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(hex(&hasher.finalize()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn verify(asset: &str, got: &str, want: Option<String>) -> Result<(), ResolveError> {
    match want {
        Some(w) if w == got => Ok(()),
        Some(w) => Err(ResolveError::NotInstalled(format!("{asset}: SHA-256 mismatch (got {got}, want {w})"))),
        None => Err(ResolveError::NotInstalled(format!("{asset} is not listed in SHA2-256SUMS"))),
    }
}

async fn install_zip(
    http: &reqwest::Client,
    bin_dir: &Path,
    base: &str,
    asset: &str,
    want: Option<String>,
    final_dir: &Path,
) -> Result<PathBuf, ResolveError> {
    let zip_path = bin_dir.join(format!(".{asset}.download"));
    let got = download(http, &format!("{base}/{asset}"), &zip_path).await;
    let got = match got {
        Ok(g) => g,
        Err(e) => {
            let _ = std::fs::remove_file(&zip_path);
            return Err(e);
        }
    };
    if let Err(e) = verify(asset, &got, want) {
        let _ = std::fs::remove_file(&zip_path);
        return Err(e);
    }
    let partial = bin_dir.join(format!(".{}.partial", final_dir.file_name().unwrap_or_default().to_string_lossy()));
    let (zp, pp) = (zip_path.clone(), partial.clone());
    let res = tokio::task::spawn_blocking(move || extract_zip(&zp, &pp))
        .await
        .map_err(|e| ResolveError::Io(e.to_string()))?;
    let _ = std::fs::remove_file(&zip_path);
    res?;
    let exe_name =
        find_exe_in(&partial).ok_or_else(|| ResolveError::NotInstalled(format!("{asset} has no yt-dlp executable")))?;
    let _ = std::fs::remove_dir_all(final_dir);
    std::fs::rename(&partial, final_dir)?;
    Ok(final_dir.join(exe_name))
}

async fn install_binary(
    http: &reqwest::Client,
    bin_dir: &Path,
    base: &str,
    asset: &str,
    want: Option<String>,
    final_dir: &Path,
) -> Result<PathBuf, ResolveError> {
    let partial = bin_dir.join(format!(".{asset}.download"));
    let got = download(http, &format!("{base}/{asset}"), &partial).await;
    let res = got.and_then(|g| verify(asset, &g, want));
    if let Err(e) = res {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    set_executable(&partial)?;
    let _ = std::fs::remove_dir_all(final_dir);
    std::fs::create_dir_all(final_dir)?;
    let exe = final_dir.join(asset);
    std::fs::rename(&partial, &exe)?;
    Ok(exe)
}

fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), ResolveError> {
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest)?;
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| ResolveError::Io(format!("zip: {e}")))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| ResolveError::Io(format!("zip: {e}")))?;
        // `enclosed_name` rejects absolute paths and `..`.
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut f = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut f)?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

/// The top-level `yt-dlp*` executable in an extracted onedir build.
fn find_exe_in(dir: &Path) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("yt-dlp") && (!cfg!(windows) || n.ends_with(".exe")))
        .collect();
    names.sort_by_key(|n| n.len());
    let name = names.into_iter().next()?;
    set_executable(&dir.join(&name)).ok()?;
    Some(name)
}

fn set_executable(p: &Path) -> Result<(), ResolveError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(p)?.permissions();
        perm.set_mode(perm.mode() | 0o755);
        std::fs::set_permissions(p, perm)?;
    }
    let _ = p;
    Ok(())
}

/// `yt-dlp --version`.
pub async fn run_version(exe: &Path) -> Result<String, ResolveError> {
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    super::no_window(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| ResolveError::Timeout(Duration::from_secs(60)))?
        .map_err(|e| ResolveError::NotInstalled(format!("{}: {e}", exe.display())))?;
    if !out.status.success() {
        return Err(ResolveError::NotInstalled(format!(
            "{} --version: {}",
            exe.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums() {
        let text = "72dc239eb5d7706361f166198753981d5353ef2d44672d0a5034a57ce595b26d  yt-dlp\nc3cbf6c48e3bfcee55a645b4d801b3840641ba49e1223afc2c2db42e7d91f58a  yt-dlp_macos.zip\nbad line\n";
        let s = parse_sums(text);
        assert_eq!(s.len(), 2);
        assert_eq!(
            s[1],
            ("yt-dlp_macos.zip".into(), "c3cbf6c48e3bfcee55a645b4d801b3840641ba49e1223afc2c2db42e7d91f58a".into())
        );
        assert!(verify("x", "ab", Some("ab".into())).is_ok());
        assert!(verify("x", "ab", Some("cd".into())).is_err());
        assert!(verify("x", "ab", None).is_err());
    }

    #[test]
    fn assets_for_this_platform() {
        let (zip, bin) = platform_assets().expect("supported dev platform");
        assert!(bin.starts_with("yt-dlp"));
        if cfg!(target_os = "macos") {
            assert_eq!((zip, bin), (Some("yt-dlp_macos.zip"), "yt-dlp_macos"));
        }
    }

    #[test]
    fn update_due() {
        assert!(check_due(None));
        assert!(!check_due(Some(SystemTime::now())));
        assert!(check_due(Some(SystemTime::now() - UPDATE_INTERVAL - Duration::from_secs(1))));
    }

    #[test]
    fn zip_roundtrip_finds_exe() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let zp = tmp.path().join("a.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
            w.add_directory("_internal/", opts).unwrap();
            w.start_file("_internal/lib.so", opts).unwrap();
            w.write_all(b"lib").unwrap();
            let exe = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp_macos" };
            w.start_file(exe, opts).unwrap();
            w.write_all(b"exe").unwrap();
            w.start_file("../evil", opts).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        let dest = tmp.path().join("out");
        extract_zip(&zp, &dest).unwrap();
        assert!(dest.join("_internal/lib.so").is_file());
        assert!(!tmp.path().join("evil").exists());
        let exe = find_exe_in(&dest).unwrap();
        assert!(exe.starts_with("yt-dlp"));
    }
}
