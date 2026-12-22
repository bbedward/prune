//! Signing in without asking anything: Prune looks for a YouTube Music sign-in in every browser
//! on the computer and uses the first one that works. With none, it opens YouTube Music in the
//! default browser and keeps looking until you've signed in there.

use crate::api::{Account, Api};
use crate::inbox::{Inbox, Msg};
use crate::state::App;
use prune_core::Settings;
#[cfg(not(windows))]
use rookie::{config::Browser, enums::Cookie};
use std::collections::HashMap;
#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use tokio::runtime::Handle;

#[cfg(not(windows))]
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Chromium,
    Firefox,
    #[cfg(target_os = "macos")]
    Safari,
}

/// Browsers to try, most likely first: the name shown, rookie's name and how its cookies are kept.
#[cfg(not(windows))]
const BROWSERS: &[(&str, &str, Kind)] = &[
    ("Chrome", "chrome", Kind::Chromium),
    ("Arc", "arc", Kind::Chromium),
    ("Brave", "brave", Kind::Chromium),
    ("Edge", "edge", Kind::Chromium),
    ("Firefox", "firefox", Kind::Firefox),
    ("Zen", "zen", Kind::Firefox),
    ("Vivaldi", "vivaldi", Kind::Chromium),
    ("Opera", "opera", Kind::Chromium),
    ("Chromium", "chromium", Kind::Chromium),
    ("LibreWolf", "librewolf", Kind::Firefox),
    #[cfg(target_os = "macos")]
    ("Safari", "safari", Kind::Safari),
];

/// Every cookie file a browser has under `home`. There can be several: one for each profile, and
/// a copy left by an old install next to the one in use (a package, then a Flatpak).
#[cfg(not(windows))]
fn stores(home: &str, config: &Browser, kind: Kind) -> Vec<PathBuf> {
    let home = glob::Pattern::escape(home);
    let no_channels = [String::new()];
    let channels = config.channels.as_deref().unwrap_or(&no_channels);
    let mut found: Vec<PathBuf> = vec![];
    for path in &config.paths {
        for channel in channels {
            let path = path.replace('~', &home).replace("{channel}", channel);
            let patterns = match kind {
                Kind::Firefox => vec![format!("{path}/*/cookies.sqlite"), format!("{path}/Profiles/*/cookies.sqlite")],
                _ => vec![path],
            };
            let mut files: Vec<PathBuf> =
                patterns.iter().filter_map(|p| glob::glob(p).ok()).flatten().flatten().collect();
            if kind == Kind::Firefox {
                files.sort_by_key(|f| std::cmp::Reverse(modified(f)));
            }
            files.retain(|f| !found.contains(f));
            found.extend(files);
        }
    }
    found
}

#[cfg(not(windows))]
fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

/// The YouTube sign-in a cookie file holds, as a Cookie header, if it has one.
#[cfg(not(windows))]
fn youtube_cookies(config: &Browser, kind: Kind, store: PathBuf) -> Option<(String, Vec<Cookie>)> {
    let domains = Some(vec!["youtube.com".into()]);
    let cookies = match kind {
        Kind::Chromium => rookie::chromium_based(config, store, domains),
        Kind::Firefox => rookie::firefox_based(store, domains),
        #[cfg(target_os = "macos")]
        Kind::Safari => rookie::safari_based(store, domains),
    };
    let cookies: Vec<_> = cookies.ok()?.into_iter().filter(|c| c.domain.ends_with("youtube.com")).collect();
    let signed_in = cookies.iter().any(|c| c.name == "SAPISID" || c.name == "__Secure-3PAPISID");
    if !signed_in {
        return None;
    }
    let header = cookies.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ");
    Some((header, cookies))
}

/// The same cookies as a Netscape cookies.txt, for yt-dlp (Premium formats).
#[cfg(not(windows))]
fn cookies_txt(cookies: &[Cookie]) -> String {
    let mut s = String::from("# Netscape HTTP Cookie File\n");
    for c in cookies {
        let sub = if c.domain.starts_with('.') { "TRUE" } else { "FALSE" };
        let exp = c.expires.unwrap_or(0);
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            c.domain,
            sub,
            c.path,
            if c.secure { "TRUE" } else { "FALSE" },
            exp,
            c.name,
            c.value
        ));
    }
    s
}

/// The cookie files already tried, and when each had last changed.
type Tried = HashMap<PathBuf, Option<SystemTime>>;

/// Signs in with the first sign-in that YouTube Music accepts, from every browser or only the one
/// named. Files that haven't changed since they were `tried` are skipped. It blocks (keychains,
/// the network), so it never runs on an async thread.
#[cfg(not(windows))]
fn sign_in(only: Option<&str>, tried: &mut Tried, rt: &Handle, api: &Arc<dyn Api>) -> Option<(&'static str, Account)> {
    let home = std::env::var("HOME").ok()?;
    for &(name, id, kind) in BROWSERS.iter().filter(|(name, ..)| only.is_none_or(|o| o == *name)) {
        let config = rookie::config::get_browser_config(id);
        for store in stores(&home, config, kind) {
            let changed = modified(&store);
            if tried.insert(store.clone(), changed) == Some(changed) {
                continue;
            }
            let Some((header, cookies)) = youtube_cookies(config, kind, store) else { continue };
            if let Some(account) = rt.block_on(adopt(api.clone(), header, cookies_txt(&cookies))) {
                return Some((name, account));
            }
        }
    }
    None
}

/// Windows: Chromium encrypts cookies to the browser itself, so only the paste route works.
#[cfg(windows)]
fn sign_in(_: Option<&str>, _: &mut Tried, _: &Handle, _: &Arc<dyn Api>) -> Option<(&'static str, Account)> {
    None
}

/// The setting naming the browser the sign-in came from, to take it again from there when
/// YouTube stops accepting the copy Prune keeps.
const BROWSER_KEY: &str = "account.browser";

/// Signs in with a browser's cookies: the header for YouTube Music, then the cookies.txt for yt-dlp.
#[cfg(not(windows))]
async fn adopt(api: Arc<dyn Api>, header: String, txt: String) -> Option<Account> {
    let account = api.sign_in_header(header).await.ok().flatten()?;
    let path = prune_core::data_dir().join("cookies.txt");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if prune_ytm::auth::write_private(&path, txt.as_bytes()).is_ok() {
        crate::live::use_cookies_file(Some(path));
    }
    Some(account)
}

/// At launch, when the saved session no longer works: the same browser's current sign-in, if
/// it still has one.
pub async fn renew(settings: &Settings, api: Arc<dyn Api>) -> Option<Account> {
    let browser = settings.get_value(BROWSER_KEY)?.as_str()?.to_owned();
    let rt = Handle::current();
    let found = tokio::task::spawn_blocking(move || sign_in(Some(&browser), &mut Tried::new(), &rt, &api));
    found.await.ok().flatten().map(|(_, account)| account)
}

/// Forgets the browser sign-in: yt-dlp's cookies.txt and where it came from.
pub fn forget(settings: &Settings) {
    settings.set_value(BROWSER_KEY, serde_json::Value::Null);
    let _ = std::fs::remove_file(prune_core::data_dir().join("cookies.txt"));
    crate::live::use_cookies_file(None);
}

static LOOKING: AtomicBool = AtomicBool::new(false);

/// The "Sign in" button: look now; if nothing's there, open YouTube Music and keep looking.
pub fn start(s: &mut App) {
    if LOOKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(inbox) = s.inbox.clone() else { return };
    s.signing_in = true;
    let api = s.sv.api.clone();
    let settings = s.sv.settings.clone();
    let rt = s.sv.rt.clone();
    std::thread::Builder::new()
        .name("prune-sign-in".into())
        .spawn(move || {
            let done = |inbox: &Inbox, msg: Option<String>| {
                LOOKING.store(false, Ordering::Release);
                inbox.send(Msg::SignInDone(msg));
            };
            let mut tried = Tried::new();
            let mut opened = false;
            let deadline = Instant::now() + Duration::from_secs(300);
            loop {
                if let Some((browser, account)) = sign_in(None, &mut tried, &rt, &api) {
                    settings.set_value(BROWSER_KEY, browser.into());
                    inbox.send(Msg::Account(Some(account)));
                    return done(&inbox, Some(format!("Signed in with your {browser} account")));
                }
                if !opened {
                    opened = true;
                    let _ = open::that("https://music.youtube.com");
                    inbox.send(Msg::Toast("Sign in to YouTube Music in your browser; Prune will pick it up".into()));
                }
                if Instant::now() > deadline {
                    return done(&inbox, Some("Didn't find a YouTube Music sign-in that works in any browser".into()));
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        })
        .ok();
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    fn home_with(files: &[&str]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for f in files {
            let f = home.path().join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "").unwrap();
        }
        home
    }

    fn found(home: &tempfile::TempDir, paths: &[&str], channels: &[&str], kind: Kind) -> Vec<String> {
        let config = Browser {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            channels: Some(channels.iter().map(|c| c.to_string()).collect()),
            unix_crypt_name: None,
            osx_key_service: None,
            osx_key_user: None,
        };
        let stores = stores(home.path().to_str().unwrap(), &config, kind);
        stores.iter().map(|f| f.strip_prefix(home.path()).unwrap().to_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn an_old_install_does_not_hide_the_flatpak_or_other_profiles() {
        let files = ["chrome/Default/Cookies", "chrome/Profile 1/Cookies", "flatpak/chrome/Default/Cookies"];
        let home = home_with(&files);
        let paths = [
            "~/chrome{channel}/Default/Cookies",
            "~/chrome{channel}/Profile */Cookies",
            "~/flatpak/chrome/Default/Cookies",
        ];
        assert_eq!(found(&home, &paths, &["", "-beta"], Kind::Chromium), files);
    }

    #[test]
    fn firefox_profiles_are_found_in_both_layouts() {
        let home = home_with(&["firefox/a.default/cookies.sqlite", "mac/Profiles/b.default/cookies.sqlite"]);
        assert_eq!(
            found(&home, &["~/firefox", "~/mac"], &[""], Kind::Firefox),
            ["firefox/a.default/cookies.sqlite", "mac/Profiles/b.default/cookies.sqlite"]
        );
    }
}
