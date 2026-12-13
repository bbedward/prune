//! Signing in without asking anything: Prune looks for a YouTube Music sign-in in every browser
//! on the computer and uses the first one it finds. With none, it opens YouTube Music in the
//! default browser and keeps looking until you've signed in there.

use crate::api::{Account, Api};
use crate::inbox::{Inbox, Msg};
use crate::state::App;
use prune_core::Settings;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Browsers to try, most likely first. Each is (name shown, reader).
#[cfg(not(windows))]
type Reader = fn(Option<Vec<String>>) -> rookie::Result<Vec<rookie::enums::Cookie>>;

#[cfg(not(windows))]
fn browsers() -> Vec<(&'static str, Reader)> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut v: Vec<(&'static str, Reader)> = vec![
        ("Chrome", rookie::chrome),
        ("Arc", rookie::arc),
        ("Brave", rookie::brave),
        ("Edge", rookie::edge),
        ("Firefox", rookie::firefox),
        ("Zen", rookie::zen),
        ("Vivaldi", rookie::vivaldi),
        ("Opera", rookie::opera),
        ("Chromium", rookie::chromium),
        ("LibreWolf", rookie::librewolf),
    ];
    #[cfg(target_os = "macos")]
    v.push(("Safari", rookie::safari));
    v
}

#[cfg(not(windows))]
/// The YouTube sign-in a browser holds, as a Cookie header, if it has one.
fn youtube_cookies(read: Reader) -> Option<(String, Vec<rookie::enums::Cookie>)> {
    let cookies = read(Some(vec!["youtube.com".into()])).ok()?;
    let cookies: Vec<_> = cookies.into_iter().filter(|c| c.domain.ends_with("youtube.com")).collect();
    let signed_in = cookies.iter().any(|c| c.name == "SAPISID" || c.name == "__Secure-3PAPISID");
    if !signed_in {
        return None;
    }
    let header = cookies.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ");
    Some((header, cookies))
}

#[cfg(not(windows))]
/// The same cookies as a Netscape cookies.txt, for yt-dlp (Premium formats).
fn cookies_txt(cookies: &[rookie::enums::Cookie]) -> String {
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

/// One look through every browser, or only the one named: its name, a Cookie header and a
/// cookies.txt.
#[cfg(not(windows))]
fn find(only: Option<&str>) -> Option<(&'static str, String, String)> {
    browsers()
        .into_iter()
        .filter(|(name, _)| only.is_none_or(|o| o == *name))
        .find_map(|(name, read)| youtube_cookies(read).map(|(h, c)| (name, h, cookies_txt(&c))))
}

/// Windows: Chromium encrypts cookies to the browser itself, so only the paste route works.
#[cfg(windows)]
fn find(_only: Option<&str>) -> Option<(&'static str, String, String)> {
    None
}

/// The setting naming the browser the sign-in came from, to take it again from there when
/// YouTube stops accepting the copy Prune keeps.
const BROWSER_KEY: &str = "account.browser";

/// Signs in with a browser's cookies: the header for YouTube Music, the cookies.txt for yt-dlp.
async fn adopt(api: Arc<dyn Api>, header: String, txt: String) -> Option<Account> {
    let path = prune_core::data_dir().join("cookies.txt");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if prune_ytm::auth::write_private(&path, txt.as_bytes()).is_ok() {
        crate::live::use_cookies_file(Some(path));
    }
    api.sign_in_header(header).await.ok().flatten()
}

/// At launch, when the saved session no longer works: the same browser's current sign-in, if
/// it still has one. Reading a browser's cookies can block (keychains), so it runs off the
/// async threads.
pub async fn renew(settings: &Settings, api: Arc<dyn Api>) -> Option<Account> {
    let browser = settings.get_value(BROWSER_KEY)?.as_str()?.to_owned();
    let found = tokio::task::spawn_blocking(move || find(Some(&browser))).await.ok().flatten();
    let (_, header, txt) = found?;
    adopt(api, header, txt).await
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
    std::thread::Builder::new()
        .name("prune-sign-in".into())
        .spawn(move || {
            let done = |inbox: &Inbox, msg: Option<String>| {
                LOOKING.store(false, Ordering::Release);
                inbox.send(Msg::SignInDone(msg));
            };
            let mut opened = false;
            let deadline = Instant::now() + Duration::from_secs(300);
            loop {
                if let Some((browser, header, txt)) = find(None) {
                    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                    let acct = rt.ok().and_then(|rt| rt.block_on(adopt(api, header, txt)));
                    let ok = acct.is_some();
                    if ok {
                        settings.set_value(BROWSER_KEY, browser.into());
                    }
                    inbox.send(Msg::Account(acct));
                    return done(
                        &inbox,
                        Some(if ok {
                            format!("Signed in with your {browser} account")
                        } else {
                            format!("{browser}'s YouTube sign-in didn't work. Sign in again there and retry.")
                        }),
                    );
                }
                if !opened {
                    opened = true;
                    let _ = open::that("https://music.youtube.com");
                    inbox.send(Msg::Toast("Sign in to YouTube Music in your browser; Prune will pick it up".into()));
                }
                if Instant::now() > deadline {
                    return done(&inbox, Some("Didn't find a YouTube Music sign-in in any browser".into()));
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        })
        .ok();
}
