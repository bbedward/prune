//! Things the UI does that reach outside it.

use crate::inbox::Msg;
use crate::state::App;
use prune_player::PlayerOptions;

pub fn player_options(s: &App) -> PlayerOptions {
    s.sv.extras.player_options.as_ref().map(|o| o.read().clone()).unwrap_or_default()
}

pub fn set_player_option(s: &mut App, f: impl FnOnce(&mut PlayerOptions)) {
    if let Some(o) = &s.sv.extras.player_options {
        let mut g = o.write();
        f(&mut g);
        s.sv.settings.set("player.options", &*g);
    }
}

pub fn sign_out(s: &mut App) {
    let api = s.sv.api.clone();
    let inbox = s.inbox.clone();
    s.sv.rt.spawn(async move {
        let _ = api.sign_out().await;
        if let Some(i) = inbox {
            i.send(Msg::Account(None));
        }
    });
}

pub fn sign_in_paste(s: &mut App) {
    let txt = s.cookies.text.clone();
    if txt.trim().is_empty() {
        s.toast("Paste your cookies.txt first");
        return;
    }
    sign_in_with(s, txt);
}

fn sign_in_with(s: &mut App, cookies: String) {
    let api = s.sv.api.clone();
    let Some(inbox) = s.inbox.clone() else { return };
    s.sv.rt.spawn(async move {
        match api.sign_in_cookies(cookies).await {
            Ok(acct) => {
                let ok = acct.is_some();
                inbox.send(Msg::Account(acct));
                inbox.send(Msg::Toast(if ok { "Signed in".into() } else { "Those cookies didn't sign in".into() }));
            }
            Err(e) => inbox.send(Msg::Toast(format!("Sign in failed: {e}"))),
        }
    });
}

pub fn sign_in_browser(s: &mut App, browser: &'static str) {
    let Some(export) = crate::extras_cookies::exporter() else {
        s.toast("Reading browser cookies isn't available in this build");
        return;
    };
    let Some(inbox) = s.inbox.clone() else { return };
    let api = s.sv.api.clone();
    s.toast(format!("Reading cookies from {browser}…"));
    s.sv.rt.spawn(async move {
        match export(browser).await {
            Ok(txt) => match api.sign_in_cookies(txt).await {
                Ok(acct) => {
                    let ok = acct.is_some();
                    inbox.send(Msg::Account(acct));
                    inbox.send(Msg::Toast(if ok {
                        "Signed in".into()
                    } else {
                        format!("No YouTube Music sign-in found in {browser}")
                    }));
                }
                Err(e) => inbox.send(Msg::Toast(format!("Sign in failed: {e}"))),
            },
            Err(e) => inbox.send(Msg::Toast(format!("Couldn't read {browser}'s cookies: {e}"))),
        }
    });
}
