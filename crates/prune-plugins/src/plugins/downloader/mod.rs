//! Downloader: Pear's `downloader` without ffmpeg. The audio stream Prune plays is fetched in
//! `&range=` chunks; WebM Opus is remuxed into Ogg Opus (`.opus`) in Rust and AAC is saved as the
//! `.m4a` it already is; then title, artist, album, track number and cover art are tagged.
//!
//! The app's track menus call [`download_track`] (and [`download_tracks`] for an album or
//! playlist) directly; the plugin adds "Download current track", "Download queue" and Pear's
//! download-on-finish.

pub mod fetch;
pub mod names;
pub mod ogg;
pub mod tags;
pub mod webm;

#[cfg(test)]
mod tests;

use crate::api::{Host, Plugin, PluginCx, PluginMeta, PluginSettings, SettingSpec};
use crate::plugins::util::{Shutdown, event_stream};
use parking_lot::Mutex;
use prune_core::{PlayerEvent, Track};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::task::JoinHandle;

pub const ID: &str = "downloader";

/// What to save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Opus streams become `.opus` (Ogg); AAC streams stay `.m4a`.
    Opus,
    /// The stream's own container: `.webm` (untagged) or `.m4a`.
    Source,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DownloadOptions {
    pub folder: PathBuf,
    pub preset: Preset,
    /// Leave files (and playlist folders) that already exist alone instead of failing.
    pub skip_existing: bool,
    /// Written as the track number tag (albums).
    pub track_number: Option<u32>,
}

impl DownloadOptions {
    /// `~/Music/Prune`.
    pub fn default_folder() -> PathBuf {
        home_dir().map(|h| h.join("Music").join("Prune")).unwrap_or_else(|| PathBuf::from("Prune"))
    }

    /// The options in the downloader's settings (`Registry::settings_for("downloader")`).
    pub fn from_settings(s: &PluginSettings) -> Self {
        Self {
            folder: expand_folder(&s.str("downloadFolder")),
            preset: if s.str("selectedPreset") == "source" { Preset::Source } else { Preset::Opus },
            skip_existing: s.bool("skipExisting"),
            track_number: None,
        }
    }
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self { folder: Self::default_folder(), preset: Preset::Opus, skip_existing: false, track_number: None }
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// A folder setting: `~` expanded, empty meaning the default.
pub fn expand_folder(s: &str) -> PathBuf {
    let s = s.trim();
    if s.is_empty() {
        return DownloadOptions::default_folder();
    }
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\"))
        && let Some(h) = home_dir()
    {
        return h.join(rest);
    }
    if s == "~"
        && let Some(h) = home_dir()
    {
        return h;
    }
    PathBuf::from(s)
}

/// The extension a stream will be saved with, from what the resolver says it is (a mime type
/// like `audio/webm; codecs="opus"` or a codec like `opus` / `mp4a.40.2`).
pub fn extension_for(codec: &str, preset: Preset) -> &'static str {
    let c = codec.to_ascii_lowercase();
    let opus = c.contains("webm") || c.contains("opus");
    match (opus, preset) {
        (true, Preset::Opus) => "opus",
        (true, Preset::Source) => "webm",
        (false, _) => "m4a",
    }
}

fn is_mp4(data: &[u8]) -> bool {
    data.len() >= 8 && &data[4..8] == b"ftyp"
}

fn serial_for(id: &str) -> u32 {
    // FNV-1a: a stable Ogg serial per video.
    id.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// Turns downloaded bytes into the file to save: (bytes, extension, taggable).
pub fn convert(
    data: Vec<u8>,
    preset: Preset,
    video_id: &str,
    vendor: &str,
) -> Result<(Vec<u8>, &'static str, bool), String> {
    if webm::is_webm(&data) {
        if preset == Preset::Source {
            return Ok((data, "webm", false));
        }
        let t = webm::demux_opus(&data)?;
        if t.packets.is_empty() {
            return Err("the stream has no audio".into());
        }
        let head = match t.codec_private.filter(|h| ogg::opus_head_pre_skip(h).is_some()) {
            Some(h) => h,
            None => {
                ogg::opus_head(t.channels, t.sample_rate as u32, (t.codec_delay_ns * 48_000 / 1_000_000_000) as u16)
            }
        };
        let trim = t.end_discard_ns * 48_000 / 1_000_000_000;
        Ok((ogg::mux_opus(&head, &t.packets, trim, serial_for(video_id), vendor), "opus", true))
    } else if is_mp4(&data) {
        Ok((data, "m4a", true))
    } else {
        Err("unsupported stream container".into())
    }
}

/// Downloads one track into `opts.folder` as `Artist - Title.opus|.m4a` and returns its path.
///
/// Hub-independent: the app can call it from a track's "Download" menu item. `progress` gets
/// 0..=1. With `opts.skip_existing`, an existing file is left alone and its path returned.
pub async fn download_track(
    http: &reqwest::Client,
    host: &dyn Host,
    track: &Track,
    opts: &DownloadOptions,
    progress: &(dyn Fn(f32) + Send + Sync),
) -> Result<PathBuf, String> {
    let title = names::cleanup_name(&track.title);
    let artist = names::cleanup_name(&track.artist_line());
    let (url, headers, codec) = host.resolve_stream(&track.id).await?;
    let guess = names::track_file_name(&artist, &title, extension_for(&codec, opts.preset));
    let guess_path = opts.folder.join(&guess);
    if opts.skip_existing && guess_path.exists() {
        progress(1.0);
        return Ok(guess_path);
    }
    progress(0.0);
    let data = fetch::fetch_all(http, &url, &headers, fetch::CHUNK, &|done, total| {
        if let Some(t) = total.filter(|&t| t > 0) {
            progress(0.9 * (done as f32 / t as f32).min(1.0));
        }
    })
    .await?;
    let vendor = format!("Prune {}", host.app_version());
    let id = track.id.to_string();
    let preset = opts.preset;
    let (bytes, ext, taggable) =
        tokio::task::spawn_blocking(move || convert(data, preset, &id, &vendor)).await.map_err(|e| e.to_string())??;
    let path = opts.folder.join(names::track_file_name(&artist, &title, ext));
    if opts.skip_existing && path.exists() {
        progress(1.0);
        return Ok(path);
    }
    progress(0.92);
    let cover = if taggable { fetch_cover(http, track).await } else { None };
    let info = tags::TagInfo {
        title,
        artist,
        album: track.album.as_ref().map(|a| a.name.clone()),
        track_number: opts.track_number,
        cover,
    };
    let folder = opts.folder.clone();
    let final_path = path.clone();
    tokio::task::spawn_blocking(move || save(&folder, &final_path, &bytes, taggable.then_some(&info)))
        .await
        .map_err(|e| e.to_string())??;
    progress(1.0);
    Ok(path)
}

/// Writes `bytes` beside `path` as a `.part` file, tags it, then moves it into place.
fn save(folder: &Path, path: &Path, bytes: &[u8], info: Option<&tags::TagInfo>) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("bin");
    // lofty picks the format from the extension, so the part file keeps it.
    let part = path.with_extension(format!("part.{ext}"));
    std::fs::write(&part, bytes).map_err(|e| format!("{}: {e}", part.display()))?;
    if let Some(info) = info
        && let Err(e) = tags::write_tags(&part, info)
    {
        // An untagged file beats none.
        tracing::warn!("downloader: {e} ({})", path.display());
    }
    std::fs::rename(&part, path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("{}: {e}", path.display())
    })
}

async fn fetch_cover(http: &reqwest::Client, track: &Track) -> Option<Vec<u8>> {
    let url = track.art_url(1200)?;
    let r = http.get(&url).send().await.ok()?.error_for_status().ok()?;
    let b = r.bytes().await.ok()?;
    tags::image_mime(&b).map(|_| b.to_vec())
}

/// What [`download_tracks`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaylistDownload {
    pub folder: PathBuf,
    pub files: Vec<PathBuf>,
    /// (track title, error)
    pub failed: Vec<(String, String)>,
}

/// Downloads an album or playlist into `opts.folder/<title>` (Pear: a folder per playlist,
/// numbered tracks for albums, a lone track straight into the download folder). Fails if the
/// folder exists unless `opts.skip_existing`. `progress(index, total, fraction of that track)`.
pub async fn download_tracks(
    http: &reqwest::Client,
    host: &dyn Host,
    tracks: &[Track],
    title: &str,
    is_album: bool,
    opts: &DownloadOptions,
    progress: &(dyn Fn(usize, usize, f32) + Send + Sync),
) -> Result<PlaylistDownload, String> {
    if tracks.is_empty() {
        return Err("the playlist is empty".into());
    }
    if tracks.len() == 1 {
        let p = download_track(http, host, &tracks[0], opts, &|f| progress(0, 1, f)).await?;
        return Ok(PlaylistDownload { folder: opts.folder.clone(), files: vec![p], failed: Vec::new() });
    }
    let folder = opts.folder.join(names::folder_name(title));
    if folder.exists() {
        if !opts.skip_existing {
            return Err(format!("the folder {} already exists", folder.display()));
        }
    } else {
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    let mut out = PlaylistDownload { folder: folder.clone(), ..Default::default() };
    let total = tracks.len();
    for (i, t) in tracks.iter().enumerate() {
        let o =
            DownloadOptions { folder: folder.clone(), track_number: is_album.then_some(i as u32 + 1), ..opts.clone() };
        match download_track(http, host, t, &o, &|f| progress(i, total, f)).await {
            Ok(p) => out.files.push(p),
            Err(e) => out.failed.push((t.title.clone(), e)),
        }
    }
    Ok(out)
}

/// Pear's download-on-finish rule, checked when the next song starts: in `seconds` mode the
/// previous song was heard to within `seconds` of its end, in `percent` mode to at least
/// `percent`% of it.
pub fn should_download_on_finish(mode: &str, seconds: f64, percent: f64, duration: f64, heard_until: f64) -> bool {
    if duration <= 0.0 {
        return false;
    }
    match mode {
        "percent" => heard_until >= duration * (percent / 100.0),
        _ => duration - heard_until <= seconds,
    }
}

const PRESETS: &[(&str, &str)] =
    &[("opus", "Opus (.opus, or .m4a for AAC streams)"), ("source", "Source (as served: .webm or .m4a)")];
const FINISH_MODES: &[(&str, &str)] = &[("seconds", "Seconds before the end"), ("percent", "Percent of the song")];

#[derive(Default)]
pub struct Downloader {
    stop: Option<Shutdown>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

fn set_status(cx: &PluginCx, s: impl Into<String>) {
    cx.settings.set("status", Value::String(s.into()));
    cx.host.refresh();
}

fn display_name(t: &Track) -> String {
    let a = t.artist_line();
    if a.is_empty() { t.title.clone() } else { format!("{a} - {}", t.title) }
}

impl Downloader {
    fn spawn(&self, cx: &PluginCx, fut: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock();
        tasks.retain(|h| !h.is_finished());
        tasks.push(cx.rt.spawn(fut));
    }
}

/// Downloads one track for the plugin, reporting through the status setting and the host.
async fn plugin_download(cx: PluginCx, track: Track, opts: DownloadOptions) {
    let name = display_name(&track);
    set_status(&cx, format!("Downloading {name}…"));
    let last = Mutex::new(-1i32);
    let progress = |f: f32| {
        let pct = (f * 100.0) as i32;
        let mut l = last.lock();
        if pct / 5 != *l / 5 {
            *l = pct;
            set_status(&cx, format!("Downloading {name}: {pct}%"));
        }
    };
    match download_track(&cx.http, &*cx.host, &track, &opts, &progress).await {
        Ok(p) => {
            set_status(&cx, format!("Saved {}", p.display()));
            cx.host.toast(&format!("Downloaded {name}"));
        }
        Err(e) => {
            set_status(&cx, format!("Failed: {name}: {e}"));
            cx.host.notify("Download failed", &format!("{e}\nin {name}"), None);
        }
    }
}

impl Plugin for Downloader {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: "Downloader",
            description: "Download songs, albums and playlists as tagged .opus or .m4a files, with cover art.",
            default_enabled: false,
            pear: &["downloader"],
        }
    }

    fn settings(&self) -> Vec<SettingSpec> {
        let folder = DownloadOptions::default_folder().to_string_lossy().into_owned();
        vec![
            SettingSpec::text(
                "downloadFolder",
                "Download folder",
                "Where downloads are saved. Playlists and albums get a folder of their own.",
                &folder,
            ),
            SettingSpec::choice(
                "selectedPreset",
                "Format",
                "Prune saves the stream it plays without re-encoding.",
                "opus",
                PRESETS,
            ),
            SettingSpec::toggle(
                "skipExisting",
                "Skip existing files",
                "Don't download a song again if its file is already there.",
                false,
            ),
            SettingSpec::toggle(
                "downloadOnFinish",
                "Download songs when they finish",
                "Download each song you listened to (almost) to the end.",
                false,
            ),
            SettingSpec::choice("downloadOnFinishMode", "Counts as finished", "", "seconds", FINISH_MODES),
            SettingSpec::number(
                "downloadOnFinishSeconds",
                "Last seconds",
                "Finished when heard to within this many seconds of the end.",
                20.0,
                0.0,
                600.0,
                1.0,
                "s",
            ),
            SettingSpec::number(
                "downloadOnFinishPercent",
                "Last percent",
                "Finished when at least this much of the song was heard.",
                10.0,
                1.0,
                100.0,
                1.0,
                "%",
            ),
            SettingSpec::text("downloadOnFinishFolder", "Download-on-finish folder", "Empty: the download folder.", ""),
            SettingSpec::action("downloadCurrent", "Download current track", ""),
            SettingSpec::action(
                "downloadQueue",
                "Download queue",
                "Saves the queue as a playlist (an album when it's all one album).",
            ),
            SettingSpec::status("status", "Status"),
        ]
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        self.stop();
        let stop = Shutdown::new();
        let mut events = event_stream(&cx.hub, &stop);
        let cx2 = cx.clone();
        let stop2 = stop.clone();
        let tasks = self.tasks.clone();
        let handle = cx.rt.spawn(async move {
            // The song playing, its duration and the furthest point heard (Pear's `time`).
            let mut current: Option<Arc<Track>> = None;
            let mut duration = 0.0f64;
            let mut heard = 0.0f64;
            loop {
                let ev = tokio::select! {
                    ev = events.recv() => match ev { Some(ev) => ev, None => break },
                    _ = stop2.wait() => break,
                };
                match ev {
                    PlayerEvent::Tick(clock) => heard = heard.max(clock.position),
                    PlayerEvent::DurationChanged(d) => duration = d,
                    PlayerEvent::TrackChanged(next) => {
                        let s = &cx2.settings;
                        if let Some(prev) = current.take()
                            && s.bool("downloadOnFinish")
                            && should_download_on_finish(
                                &s.str("downloadOnFinishMode"),
                                s.f64("downloadOnFinishSeconds"),
                                s.f64("downloadOnFinishPercent"),
                                duration,
                                heard,
                            )
                        {
                            let mut opts = DownloadOptions::from_settings(s);
                            let f = s.str("downloadOnFinishFolder");
                            if !f.trim().is_empty() {
                                opts.folder = expand_folder(&f);
                            }
                            let h = cx2.rt.spawn(plugin_download(cx2.clone(), (*prev).clone(), opts));
                            tasks.lock().push(h);
                        }
                        duration = next.as_ref().and_then(|t| t.duration).unwrap_or(0.0);
                        heard = 0.0;
                        current = next;
                    }
                    _ => {}
                }
            }
        });
        self.tasks.lock().push(handle);
        self.stop = Some(stop);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            s.trigger();
        }
        for h in self.tasks.lock().drain(..) {
            h.abort();
        }
    }

    fn settings_changed(&mut self, _cx: PluginCx) {
        // Settings are read when they're needed; nothing to restart.
    }

    fn action(&mut self, key: &str, cx: &PluginCx) {
        match key {
            "downloadCurrent" => {
                let Some(track) = cx.hub.read(|s| s.track.clone()) else {
                    cx.host.toast("Nothing is playing");
                    return;
                };
                let opts = DownloadOptions::from_settings(&cx.settings);
                self.spawn(cx, plugin_download(cx.clone(), (*track).clone(), opts));
            }
            "downloadQueue" => {
                let queue = cx.hub.read(|s| s.queue.clone());
                if queue.is_empty() {
                    cx.host.toast("The queue is empty");
                    return;
                }
                let tracks: Vec<Track> = queue.iter().map(|t| (**t).clone()).collect();
                let album = tracks[0]
                    .album
                    .clone()
                    .filter(|a| tracks.iter().all(|t| t.album.as_ref().map(|x| &x.id) == Some(&a.id)));
                let (title, is_album) = match &album {
                    Some(a) => (a.name.clone(), true),
                    None => ("Queue".to_owned(), false),
                };
                let opts = DownloadOptions::from_settings(&cx.settings);
                let task_cx = cx.clone();
                let fut = async move {
                    let cx = task_cx;
                    cx.host.toast(&format!("Downloading {title} ({} songs)", tracks.len()));
                    let progress = |i: usize, n: usize, _f: f32| set_status(&cx, format!("Downloading {}/{n}", i + 1));
                    match download_tracks(&cx.http, &*cx.host, &tracks, &title, is_album, &opts, &progress).await {
                        Ok(r) if r.failed.is_empty() => {
                            set_status(&cx, format!("Saved {} songs in {}", r.files.len(), r.folder.display()));
                            cx.host.notify("Download finished", &format!("{title}: {} songs", r.files.len()), None);
                        }
                        Ok(r) => {
                            let detail: Vec<String> = r.failed.iter().map(|(t, e)| format!("{t}: {e}")).collect();
                            set_status(&cx, format!("Saved {} songs, {} failed", r.files.len(), r.failed.len()));
                            cx.host.notify("Download finished with errors", &detail.join("\n"), None);
                        }
                        Err(e) => {
                            set_status(&cx, format!("Failed: {e}"));
                            cx.host.notify("Download failed", &e, None);
                        }
                    }
                };
                self.spawn(cx, fut);
            }
            _ => {}
        }
    }
}
