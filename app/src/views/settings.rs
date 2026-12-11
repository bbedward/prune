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
    row()
        .key(key.to_owned())
        .w_full()
        .py(12.0)
        .px(16.0)
        .radius(k.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_weak)
        .center_y()
        .justify_between()
        .gap(16.0)
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .shrink()
                .child(text(title.to_owned()).font(k.ty.ui_medium).color(c.text_base))
                .child(text(desc.to_owned()).font(k.ty.small).color(c.text_muted).wrap()),
        )
        .child(control)
}

pub fn settings(s: &App, k: &Kit) -> El {
    let c = &k.c;
    let account = match &s.account {
        Some(a) => setting_row(
            k,
            "acct",
            &format!("Signed in as {}", a.name),
            a.handle.as_deref().unwrap_or(""),
            Button::new("Sign out")
                .on_press(|s: &mut App| crate::actions::sign_out(s))
                .build(k)
                .cursor(rune::Cursor::Pointer)
                .key("signout"),
        ),
        None => {
            let mut col_el = col()
                .w_full()
                .gap(10.0)
                .child(
                    text("Sign in to see your library, likes and mixes. Prune uses the YouTube Music sign-in from your browser; if it doesn't find one, it opens YouTube Music for you to sign in there.")
                        .font(k.ty.body)
                        .color(c.text_muted)
                        .wrap(),
                )
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(
                            Button::new(if s.signing_in { "Looking for your sign-in…" } else { "Sign in" })
                                .variant(ButtonVariant::Contrast)
                                .disabled(s.signing_in)
                                .on_press(|s: &mut App| crate::signin::start(s))
                                .build(k)
                                .cursor(rune::Cursor::Pointer)
                                .key("sign-in"),
                        )
                        .child(
                            text(if s.paste_cookies { "Hide" } else { "Paste cookies instead" })
                                .font(k.ty.small)
                                .color(c.text_faint)
                                .cursor(rune::Cursor::Pointer)
                                .on_press(|s: &mut App| s.paste_cookies = !s.paste_cookies),
                        ),
                );
            if s.paste_cookies {
                col_el = col_el
                    .child(
                        text_input(&s.cookies, k.ty.mono)
                            .key("cookies-input")
                            .label("cookies.txt")
                            .placeholder("A cookies.txt, or a Cookie header from music.youtube.com", c.text_faint)
                            .color(c.text_base)
                            .w_full()
                            .h(80.0)
                            .padding(10.0)
                            .radius(8.0)
                            .fill(c.layer_02)
                            .on_edit(|s: &mut App| &mut s.cookies),
                    )
                    .child(
                        Button::new("Use these cookies")
                            .on_press(|s: &mut App| crate::actions::sign_in_paste(s))
                            .build(k)
                            .cursor(rune::Cursor::Pointer)
                            .key("si-paste"),
                    );
            }
            col_el
        }
    };
    let opts = crate::actions::player_options(s);
    let toggle =
        |key: &'static str, title: &str, desc: &str, on: bool, f: fn(&mut prune_player::PlayerOptions, bool)| {
            setting_row(
                k,
                key,
                title,
                desc,
                Switch::new(on)
                    .on_toggle(move |s: &mut App| crate::actions::set_player_option(s, move |o| f(o, !on)))
                    .build(k)
                    .cursor(rune::Cursor::Pointer),
            )
        };
    let playback = col()
        .w_full()
        .gap(8.0)
        .child(toggle(
            "opt-radio",
            "Keep playing",
            "When the queue ends, continue with similar songs.",
            opts.autoplay_radio,
            |o, v| o.autoplay_radio = v,
        ))
        .child(setting_row(
            k,
            "opt-quality",
            "Audio quality",
            "Best uses 256 kbps Opus with YouTube Music Premium, about 160 kbps otherwise. Applies from the next song.",
            {
                let cur =
                    s.sv.settings
                        .get_value("audio.quality")
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "best".into());
                let mut r = row().gap(4.0);
                for (val, label) in [("best", "Best"), ("high", "High"), ("low", "Data saver")] {
                    let on = cur == val;
                    r = r.child(
                        rune::el()
                            .key(format!("q-{val}"))
                            .h(28.0)
                            .px(12.0)
                            .center()
                            .radius(14.0)
                            .fill(if on { c.bg_contrast } else { c.layer_02 })
                            .hover_fill(if on { c.bg_contrast } else { c.hover })
                            .role("radio")
                            .checked(on)
                            .label(label)
                            .child(text(label).font(k.ty.small_medium).color(if on {
                                c.text_contrast
                            } else {
                                c.text_base
                            }))
                            .cursor(rune::Cursor::Pointer)
                            .on_press(move |s: &mut App| crate::live::set_quality(&s.sv.settings, val)),
                    );
                }
                r
            },
        ))
        .child(setting_row(
            k,
            "opt-more",
            "More playback options",
            "Equalizer, crossfade, speed, skipping disliked songs and the rest are plugins.",
            Button::new("Plugins")
                .on_press(|s: &mut App| s.go(crate::route::Route::Plugins))
                .build(k)
                .cursor(rune::Cursor::Pointer)
                .key("to-plugins"),
        ));
    let (update_status, ready) = {
        let st = crate::update::state().lock();
        (st.status.clone(), st.staged.is_some())
    };
    let mut about = col()
        .w_full()
        .gap(6.0)
        .child(text(format!("Prune {}", crate::VERSION)).font(k.ty.ui_medium).color(c.text_base));
    if !update_status.is_empty() {
        about = about.child(text(update_status).font(k.ty.small).color(c.text_muted));
    }
    if ready {
        about = about.child(
            Button::new("Restart to update")
                .variant(ButtonVariant::Contrast)
                .on_press(|_: &mut App| crate::update::restart())
                .build(k)
                .cursor(rune::Cursor::Pointer)
                .key("restart-update"),
        );
    }
    let about = about.child(
        text("Unofficial. Not affiliated with YouTube or Google. MIT licensed.").font(k.ty.small).color(c.text_muted),
    );
    col()
        .w_full()
        .gap(32.0)
        .child(text("Settings").font(TITLE_XL).color(c.text_base))
        .child(section(k, "Account", account))
        .child(section(k, "Playback", playback))
        .child(crate::extras::settings_sections(s, k))
        .child(section(k, "About", about))
}

pub fn plugins(s: &App, k: &Kit) -> El {
    col()
        .w_full()
        .gap(24.0)
        .child(text("Plugins").font(TITLE_XL).color(k.c.text_base))
        .child(crate::extras::plugins_page(s, k))
}
