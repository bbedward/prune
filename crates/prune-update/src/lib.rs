//! Prune's self-updater. It reads `latest.json` from the latest GitHub release, which names the
//! version and, for every file of the release, its SHA-256 and an Ed25519 signature made with
//! the release key (`PRUNE_UPDATE_KEY` in CI). A newer version is downloaded in the background,
//! installed only when its hash and signature match the public key built in here, and put in
//! this copy's place: the `.app` bundle on macOS, the AppImage (`$APPIMAGE`) on Linux, the exe on
//! Windows. The release files' names never change (see AGENTS.md).
//!
//! Every call here blocks; run them off the UI thread, and outside a tokio runtime.
//!
//! ```no_run
//! use prune_update::{UpdateConfig, Updater, UpdateEvent};
//! let updater = Updater::new(UpdateConfig::for_this_build(env!("CARGO_PKG_VERSION")));
//! let events = updater.auto(std::time::Duration::from_secs(6 * 3600));
//! for event in events {
//!     if let UpdateEvent::Ready(staged) = event {
//!         updater.install_and_restart(staged).unwrap();
//!         // Quit now: the new version starts once this process has exited.
//!     }
//! }
//! ```

mod install;
mod manifest;

use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use crossbeam_channel::Receiver;

pub use install::{cleanup, obstacle};
pub use manifest::{Asset, Manifest, is_newer, statement, verify_signature};

/// Where Prune is released.
pub const REPO: &str = "bbedward/prune";
/// The public half of the release key (Ed25519, raw 32 bytes, base64). The private half is the
/// `PRUNE_UPDATE_KEY` secret of the release workflow and is never in the repository.
pub const PUBLIC_KEY: &str = "hw4CqC1acbiTU7kMBjcz4Lgg0vOorQWMqLLwT+hObGg=";
/// The commit this copy was built from, when the build said (`PRUNE_COMMIT`).
pub const BUILD_COMMIT: Option<&str> = option_env!("PRUNE_COMMIT");
/// The manifest every release carries.
pub const MANIFEST: &str = "latest.json";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("GitHub couldn't be reached: {0}")]
    Network(#[from] reqwest::Error),
    #[error("the download failed ({0})")]
    Status(u16),
    #[error("the release's latest.json can't be read: {0}")]
    Manifest(#[from] serde_json::Error),
    #[error("the download doesn't match its hash, so it wasn't installed")]
    Hash,
    #[error("the download isn't signed by Prune's key, so it wasn't installed")]
    Signature,
    #[error("the download isn't a copy of Prune: {0}")]
    NotPrune(String),
    #[error("this copy can't update itself: {0}")]
    Obstacle(&'static str),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct UpdateConfig {
    /// `owner/name` on GitHub.
    pub repo: String,
    /// This copy's version, `CARGO_PKG_VERSION` (`scripts/release-version.sh` writes it).
    pub current_version: String,
    /// The release key's public half, base64 (`PUBLIC_KEY`).
    pub public_key: String,
    /// The release file this copy is replaced with (`default_asset_name()`).
    pub asset_name: String,
}

impl UpdateConfig {
    /// Prune's repository and key, and this system's release file. In a debug build
    /// `PRUNE_RELEASES` (a releases URL, `file://` too) and `PRUNE_UPDATE_PUBLIC_KEY` point the
    /// updater at another place, to try an update.
    pub fn for_this_build(current_version: &str) -> Self {
        let public_key = if cfg!(debug_assertions) {
            std::env::var("PRUNE_UPDATE_PUBLIC_KEY").unwrap_or_else(|_| PUBLIC_KEY.into())
        } else {
            PUBLIC_KEY.into()
        };
        Self {
            repo: REPO.into(),
            current_version: current_version.into(),
            public_key,
            asset_name: default_asset_name().unwrap_or_default().into(),
        }
    }
}

/// The release file for the system and processor this was built for. Never rename one: installed
/// copies look for it by this name.
pub fn default_asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("Prune-macos-arm64.zip"),
        ("macos", "x86_64") => Some("Prune-macos-x86_64.zip"),
        ("linux", "x86_64") => Some("Prune-linux-x86_64.AppImage"),
        ("linux", "aarch64") => Some("Prune-linux-aarch64.AppImage"),
        ("windows", "x86_64") => Some("Prune-windows-x86_64.zip"),
        _ => None,
    }
}

/// A newer release, found by `check`.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    pub commit: Option<String>,
    pub asset: String,
    pub url: String,
    pub sha256: String,
    pub signature: String,
}

/// A verified download, unpacked beside what it replaces, waiting for `install_and_restart`.
#[derive(Debug)]
pub struct Staged {
    pub version: String,
    /// The new `.app`, AppImage or exe.
    pub path: PathBuf,
    /// What it replaces.
    pub target: PathBuf,
}

/// What `auto` reports.
#[derive(Debug)]
pub enum UpdateEvent {
    /// A newer version was found and is being downloaded.
    Available(Update),
    /// Downloaded so far, from 0 to 1, when the size is known.
    Progress(f32),
    /// Downloaded and verified: `install_and_restart` puts it in place.
    Ready(Staged),
    /// This copy is the latest.
    UpToDate,
    Failed(String),
}

#[derive(Clone)]
pub struct Updater {
    config: UpdateConfig,
    client: reqwest::blocking::Client,
    releases: String,
    target: Option<PathBuf>,
}

impl Updater {
    pub fn new(config: UpdateConfig) -> Self {
        let client = reqwest::blocking::Client::builder()
            .user_agent(concat!("Prune/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(900))
            .build()
            .unwrap_or_default();
        let mut releases = format!("https://github.com/{}/releases", config.repo);
        if cfg!(debug_assertions)
            && let Ok(url) = std::env::var("PRUNE_RELEASES")
        {
            releases = url.trim_end_matches('/').to_string();
        }
        Self {
            config,
            client,
            releases,
            target: None,
        }
    }

    /// Reads releases from `url` instead of GitHub's: another `https://…/releases`, or a
    /// `file://` folder holding `latest.json` and the files, for tests.
    pub fn with_releases(mut self, url: &str) -> Self {
        self.releases = url.trim_end_matches('/').to_string();
        self
    }

    /// Replaces `target` instead of this copy, for tests and tools.
    pub fn with_target(mut self, target: PathBuf) -> Self {
        self.target = Some(target);
        self
    }

    pub fn config(&self) -> &UpdateConfig {
        &self.config
    }

    /// A file of a release and its size, when known. `file://` reads a folder, for tests.
    fn get(&self, url: &str) -> Result<(Box<dyn Read + Send>, Option<u64>)> {
        if let Some(path) = url.strip_prefix("file://") {
            let file = File::open(path)?;
            let length = file.metadata().ok().map(|meta| meta.len());
            return Ok((Box::new(file), length));
        }
        let response = self.client.get(url).send()?;
        if !response.status().is_success() {
            return Err(Error::Status(response.status().as_u16()));
        }
        let length = response.content_length();
        Ok((Box::new(response), length))
    }

    /// The latest release's manifest, when it is newer than this copy and has this system's file.
    pub fn check(&self) -> Result<Option<Update>> {
        let releases = &self.releases;
        let url = if releases.starts_with("file://") {
            format!("{releases}/{MANIFEST}")
        } else {
            format!("{releases}/latest/download/{MANIFEST}")
        };
        let mut text = String::new();
        self.get(&url)?.0.read_to_string(&mut text)?;
        let manifest: Manifest = serde_json::from_str(&text)?;
        if !is_newer(&manifest.version, &self.config.current_version) {
            return Ok(None);
        }
        let Some(asset) = manifest.assets.get(&self.config.asset_name) else {
            return Ok(None);
        };
        // From the release's own tag, so that a release made meanwhile can't swap the file.
        let url = if releases.starts_with("file://") {
            format!("{releases}/{}", self.config.asset_name)
        } else {
            format!(
                "{releases}/download/v{}/{}",
                manifest.version, self.config.asset_name
            )
        };
        Ok(Some(Update {
            version: manifest.version.clone(),
            commit: manifest.commit.clone(),
            asset: self.config.asset_name.clone(),
            url,
            sha256: asset.sha256.clone(),
            signature: asset.signature.clone(),
        }))
    }

    /// Downloads `update` beside what it will replace, with its progress from 0 to 1, checks its
    /// hash and signature and unpacks it.
    pub fn download(&self, update: &Update, mut progress: impl FnMut(f32)) -> Result<Staged> {
        let target = match &self.target {
            Some(target) => target.clone(),
            None => install::target().map_err(Error::Obstacle)?,
        };
        let work = install::work_dir(&target)?;
        let file = work.join(&update.asset);
        let (mut source, total) = self.get(&update.url)?;
        let mut out = File::create(&file)?;
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        loop {
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            out.write_all(&buffer[..read])?;
            done += read as u64;
            if let Some(total) = total.filter(|total| *total > 0) {
                progress((done as f32 / total as f32).min(1.0));
            }
        }
        out.sync_all()?;
        drop(out);

        let sha256 = hex(digest.finish().as_ref());
        if !sha256.eq_ignore_ascii_case(&update.sha256) {
            let _ = std::fs::remove_dir_all(&work);
            return Err(Error::Hash);
        }
        let key = base64_decode(&self.config.public_key).unwrap_or_default();
        let signature = base64_decode(&update.signature).unwrap_or_default();
        let message = statement(&update.version, &update.asset, &sha256);
        if !verify_signature(message.as_bytes(), &signature, &key) {
            let _ = std::fs::remove_dir_all(&work);
            return Err(Error::Signature);
        }
        let path = install::unpack(&file, &work)?;
        Ok(Staged {
            version: update.version.clone(),
            path,
            target,
        })
    }

    /// Puts the staged version in this copy's place and starts it as soon as this process exits.
    /// The caller quits right after.
    pub fn install_and_restart(&self, staged: Staged) -> Result<()> {
        install::replace(&staged)?;
        install::relaunch(&staged.target)
    }

    /// Looks for an update now and every `interval`, downloads what it finds and reports through
    /// the channel. It stops when the receiver is dropped, after an update is ready, or at once
    /// when this copy can't replace itself.
    pub fn auto(&self, interval: Duration) -> Receiver<UpdateEvent> {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let updater = self.clone();
        std::thread::Builder::new()
            .name("prune-update".into())
            .spawn(move || {
                if let Some(obstacle) = obstacle() {
                    tracing::info!("updates are off: {obstacle}");
                    return;
                }
                cleanup();
                loop {
                    let event = match updater.check() {
                        Ok(None) => UpdateEvent::UpToDate,
                        Ok(Some(update)) => {
                            if sender.send(UpdateEvent::Available(update.clone())).is_err() {
                                return;
                            }
                            let progress = sender.clone();
                            match updater.download(&update, |fraction| {
                                let _ = progress.send(UpdateEvent::Progress(fraction));
                            }) {
                                Ok(staged) => {
                                    let _ = sender.send(UpdateEvent::Ready(staged));
                                    return;
                                }
                                Err(error) => UpdateEvent::Failed(error.to_string()),
                            }
                        }
                        Err(error) => UpdateEvent::Failed(error.to_string()),
                    };
                    if let UpdateEvent::Failed(error) = &event {
                        tracing::warn!("update check failed: {error}");
                    }
                    if sender.send(event).is_err() {
                        return;
                    }
                    std::thread::sleep(interval);
                }
            })
            .expect("the update thread starts");
        receiver
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .ok()
}

#[cfg(test)]
mod tests;
