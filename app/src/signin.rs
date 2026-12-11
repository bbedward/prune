//! Signing in without asking anything: Prune looks for a YouTube Music sign-in in every browser
//! on the computer and uses the first one it finds. With none, it opens YouTube Music in the
//! default browser and keeps looking until you've signed in there.

use crate::inbox::{Inbox, Msg};
use crate::state::App;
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

/// One look through every browser: its name, a Cookie header and a cookies.txt.
#[cfg(not(windows))]
fn find() -> Option<(&'static str, String, String)> {
    browsers().into_iter().find_map(|(name, read)| youtube_cookies(read).map(|(h, c)| (name, h, cookies_txt(&c))))
}

/// Windows: Chromium encrypts cookies to the browser itself, so only the paste route works.
#[cfg(windows)]
fn find() -> Option<(&'static str, String, String)> {
    None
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
                if let Some((browser, header, txt)) = find() {
                    let dir = prune_core::data_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(dir.join("cookies.txt"), txt);
                    crate::live::use_cookies_file(dir.join("cookies.txt"));
                    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                    let acct = rt.ok().and_then(|rt| rt.block_on(api.sign_in_header(header)).ok()).flatten();
                    let ok = acct.is_some();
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
