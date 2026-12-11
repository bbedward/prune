//! Settings and Plugins pages.

use super::common::*;
use crate::state::App;
use rune::{El, col, row, text, text_input};
use rune_kit::{Button, ButtonVariant, Kit, Switch};

fn section(k: &Kit, title: &str, body: El) -> El {
    col().w_full().max_w(720.0).gap(12.0).child(text(title.to_owned()).font(TITLE_M).color(k.c.text_base)).child(body)
}

pub fn setting_row(k: &Kit, key: &str, title: &str, desc: &str, control: El) -> El {
    let c = &k.c;
    row().key(key.to_owned()).w_full().py(12.0).px(16.0).radius(k.radius.md).fill(c.layer_01).border(1.0, c.border_weak)
        .center_y().justify_between().gap(16.0)
        .child(
            col().gap(2.0).grow(1.0).shrink()
                .child(text(title.to_owned()).font(k.ty.ui_medium).color(c.text_base))
                .child(text(desc.to_owned()).font(k.ty.small).color(c.text_muted).wrap()),
        )
        .child(control)
}

pub fn settings(s: &App, k: &Kit) -> El {
    let c = &k.c;
    let account = match &s.account {
        Some(a) => setting_row(k, "acct", &format!("Signed in as {}", a.name), a.handle.as_deref().unwrap_or(""),
            Button::new("Sign out").on_press(|s: &mut App| crate::actions::sign_out(s)).build(k).key("signout")),
        None => col().w_full().gap(10.0)
            .child(text("Sign in with your browser's YouTube Music cookies. Prune reads them from Chrome, Firefox, Safari or Edge, or you can paste a cookies.txt.").font(k.ty.body).color(c.text_muted).wrap())
            .child(row().gap(8.0)
                .child(Button::new("From Chrome").on_press(|s: &mut App| crate::actions::sign_in_browser(s, "chrome")).build(k).key("si-chrome"))
                .child(Button::new("From Firefox").on_press(|s: &mut App| crate::actions::sign_in_browser(s, "firefox")).build(k).key("si-firefox"))
                .child(Button::new("From Safari").on_press(|s: &mut App| crate::actions::sign_in_browser(s, "safari")).build(k).key("si-safari"))
                .child(Button::new("From Edge").on_press(|s: &mut App| crate::actions::sign_in_browser(s, "edge")).build(k).key("si-edge")))
            .child(
                text_input(&s.cookies, k.ty.mono).key("cookies-input").label("cookies.txt").placeholder("…or paste cookies.txt here", c.text_faint)
                    .color(c.text_base).w_full().h(80.0).padding(10.0).radius(8.0).fill(c.layer_02)
                    .on_edit(|s: &mut App| &mut s.cookies),
            )
            .child(Button::new("Sign in").variant(ButtonVariant::Contrast).on_press(|s: &mut App| crate::actions::sign_in_paste(s)).build(k).key("si-paste")),
    };
    let opts = crate::actions::player_options(s);
    let toggle = |key: &'static str, title: &str, desc: &str, on: bool, f: fn(&mut prune_player::PlayerOptions, bool)| {
        setting_row(k, key, title, desc, Switch::new(on).on_toggle(move |s: &mut App| crate::actions::set_player_option(s, move |o| f(o, !on))).build(k))
    };
    let playback = col().w_full().gap(8.0)
        .child(toggle("opt-radio", "Keep playing", "When the queue ends, continue with similar songs.", opts.autoplay_radio, |o, v| o.autoplay_radio = v))
        .child(toggle("opt-skip", "Skip disliked songs", "Never play songs you've disliked.", opts.skip_disliked, |o, v| o.skip_disliked = v))
        .child(toggle("opt-paused", "Start paused", "Songs you pick load paused instead of playing.", opts.start_paused, |o, v| o.start_paused = v))
        .child(toggle("opt-expvol", "Exponential volume", "Makes low volumes easier to pick.", matches!(opts.volume_curve, prune_player::VolumeCurve::Exponential(_)), |o, v| {
            o.volume_curve = if v { prune_player::VolumeCurve::Exponential(3.0) } else { prune_player::VolumeCurve::Linear }
        }));
    let about = col().w_full().gap(6.0)
        .child(text(format!("Prune {}", crate::VERSION)).font(k.ty.ui_medium).color(c.text_base))
        .child(text("Unofficial. Not affiliated with YouTube or Google. MIT licensed.").font(k.ty.small).color(c.text_muted));
    col().w_full().gap(32.0)
        .child(text("Settings").font(TITLE_XL).color(c.text_base))
        .child(section(k, "Account", account))
        .child(section(k, "Playback", playback))
        .child(crate::extras::settings_sections(s, k))
        .child(section(k, "About", about))
}

pub fn plugins(s: &App, k: &Kit) -> El {
    col().w_full().gap(24.0)
        .child(text("Plugins").font(TITLE_XL).color(k.c.text_base))
        .child(crate::extras::plugins_page(s, k))
}
