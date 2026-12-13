//! The window around the pages: sidebar, toolbar, player bar and the queue/lyrics pane.

use super::Width;
use super::common::*;
use crate::icons;
use crate::route::Route;
use crate::state::{App, Load, Side};
use prune_core::{Command, LikeStatus, PlaybackStatus, RepeatMode};
use rune::{El, col, el, icon, row, text, text_input};
use rune_kit::shell::{Sidebar, SidebarRow};
use rune_kit::{Kit, Slider};

pub fn sidebar(s: &App, k: &Kit) -> El {
    let nav = |label: &str, i: &'static rune::Icon, r: Route, key: &str| {
        let selected = s.nav.current == r;
        SidebarRow::new(label.to_owned())
            .icon(i)
            .height(36.0)
            .selected(selected)
            .on_select(move |s: &mut App, _| s.go(r.clone()))
            .build(k)
            .key(key.to_owned())
    };
    let mut sb = Sidebar::new()
        .label("Navigation")
        .inset(0.0)
        .header_gap(2.0)
        .row_gap(2.0)
        .header(nav("Home", &icons::HOME, Route::Home, "nav-home"))
        .header(nav("Explore", &icons::EXPLORE, Route::Explore, "nav-explore"))
        .header(nav("Library", &icons::LIBRARY, Route::Library, "nav-library"))
        .footer(nav("Plugins", &icons::PLUGINS, Route::Plugins, "nav-plugins"))
        .footer(nav("Settings", &icons::SETTINGS, Route::Settings, "nav-settings"));
    if let Some(Load::Ready(crate::inbox::Page::Library(l))) = s.pages.get(&Route::Library) {
        for (i, p) in l.playlists.iter().enumerate() {
            if let prune_core::Item::Playlist(pl) = p {
                let id = pl.id.clone();
                let selected = s.nav.current == Route::Playlist(id.clone());
                sb = sb.child(
                    SidebarRow::new(pl.name.clone())
                        .height(32.0)
                        .selected(selected)
                        .on_select(move |s: &mut App, _| s.go(Route::Playlist(id.clone())))
                        .build(k)
                        .key(format!("side-pl-{i}")),
                );
            }
        }
    }
    sb.build(k)
}

pub fn toolbar(s: &App, k: &Kit, width: Width, field_w: f32) -> El {
    let c = &k.c;
    let back = icon_button(k, "nav-back", &icons::BACK, 18.0, "Back", false, |s: &mut App| s.back());
    let fwd = icon_button(k, "nav-forward", &icons::FORWARD, 18.0, "Forward", false, |s: &mut App| s.forward());
    let field = row()
        .key("search")
        .w(field_w)
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(18.0)
        .fill(c.layer_02)
        .child(icon(&icons::SEARCH, 16.0).color(c.icon_muted))
        .child(
            text_input(&s.search, k.ty.ui)
                .key("search-input")
                .label("Search songs, albums, artists")
                .placeholder("Search songs, albums, artists", c.text_faint)
                .color(c.text_base)
                .grow(1.0)
                .auto_complete(rune::AutoComplete::List)
                .active_descendant(s.sugg_active.map(|i| format!("sugg-{i}")).unwrap_or_default())
                .on_edit(|s: &mut App| &mut s.search)
                .on_input_key(|s: &mut App, ev: &rune::KeyEvent, _: &mut rune::Tx| s.suggestion_key(ev))
                .on_input_change(|s: &mut App, _: &mut rune::Tx| s.search_changed())
                .on_submit(|s: &mut App, _| s.submit_search()),
        );
    let _ = (s.nav.can_back(), s.nav.can_forward());
    let bar = row().w_full().gap(6.0).center_y().child(back);
    let bar = if width == Width::Compact { bar } else { bar.child(fwd) };
    bar.child(field.ml(8.0))
}

/// The search suggestions, as wide as the search field.
pub fn suggestions(s: &App, k: &Kit, field_w: Option<f32>) -> Option<El> {
    if s.suggestions.is_empty() || !s.search.focused {
        return None;
    }
    let c = &k.c;
    // A press on a suggestion keeps the field focused, or the list would close before it lands.
    let mut list = col()
        .key("suggestions")
        .role("listbox")
        .label("Suggestions")
        .w(field_w.unwrap_or(420.0))
        .padding(6.0)
        .radius(12.0)
        .fill(c.layer_01)
        .preserve_focus_on_press(true);
    for (i, q) in s.suggestions.iter().enumerate() {
        let item = row()
            .key(format!("sugg-{i}"))
            .role("option")
            .label(q.clone())
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(8.0)
            .hover_fill(c.hover)
            .child(icon(&icons::SEARCH, 14.0).color(c.icon_faint))
            .child(text(q.clone()).font(k.ty.ui).color(c.text_base).truncate())
            .on_press(move |s: &mut App| s.pick_suggestion(i));
        list = list.child(if s.sugg_active == Some(i) { item.fill(c.hover) } else { item });
    }
    Some(k.elevate(list, &k.elevation.floating))
}

pub fn player_bar(s: &App, k: &Kit, width: Width, track_w: Option<f32>) -> El {
    let c = &k.c;
    let snap = &s.snap;
    let playing = snap.status == PlaybackStatus::Playing;
    let dur = snap.duration().unwrap_or(0.0);
    let pos = s.scrub.unwrap_or_else(|| snap.position()).min(dur.max(0.0));
    let compact = width == Width::Compact;
    let liked = snap.track.as_ref().is_some_and(|t| t.like == LikeStatus::Like);
    let like = icon_button(
        k,
        "like",
        if liked { &icons::LIKE_ON } else { &icons::LIKE },
        18.0,
        "Like",
        liked,
        |s: &mut App| s.send(Command::ToggleLike),
    );
    let play_icon = if playing { &icons::PAUSE } else { &icons::PLAY };
    let busy = snap.buffering && playing;
    let play_size = if compact { 40.0 } else { 44.0 };
    let play = el()
        .key("play")
        .size(play_size, play_size)
        .radius(play_size / 2.0)
        .center()
        .fill(c.bg_contrast)
        .role("button")
        .label(if playing { "Pause" } else { "Play" })
        .focusable(true)
        .child(if busy {
            rune_kit::Spinner::new().color(c.text_contrast).build(k)
        } else {
            icon(play_icon, 22.0).color(c.text_contrast)
        })
        .on_press(|s: &mut App| s.send(Command::PlayPause));
    let next = icon_button(k, "next", &icons::NEXT, 20.0, "Next", false, |s: &mut App| s.send(Command::Next));
    let queue = icon_button(
        k,
        "queue",
        &icons::QUEUE,
        18.0,
        "Queue",
        s.side == Side::Queue && s.side_shown(),
        |s: &mut App| s.toggle_side(Side::Queue),
    );
    let lyrics = icon_button(
        k,
        "lyrics",
        &icons::LYRICS,
        18.0,
        "Lyrics",
        s.side == Side::Lyrics && s.side_shown(),
        |s: &mut App| s.toggle_side(Side::Lyrics),
    );
    let seek = seek_bar(k, pos, dur, track_w);

    if compact {
        // Mini player: seek bar on top, then the main buttons.
        let mut controls = row().w_full().h(60.0).px(12.0).gap(6.0).center_y().child(now_playing(s, k, 44.0));
        if snap.track.is_some() {
            controls = controls.child(like);
        }
        return col()
            .key("player-bar")
            .w_full()
            .fill(c.layer_01)
            .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
            .child(row().w_full().px(12.0).pt(4.0).child(seek))
            .child(controls.child(play).child(next).child(lyrics).child(queue));
    }

    let mut now = row().gap(12.0).center_y().w(if width == Width::Wide { 320.0 } else { 240.0 }).shrink();
    now = now.child(now_playing(s, k, 56.0));
    if snap.track.is_some() {
        if width == Width::Wide {
            let disliked = snap.track.as_ref().is_some_and(|t| t.like == LikeStatus::Dislike);
            now = now.child(icon_button(
                k,
                "dislike",
                if disliked { &icons::DISLIKE_ON } else { &icons::DISLIKE },
                18.0,
                "Dislike",
                disliked,
                |s: &mut App| s.send(Command::ToggleDislike),
            ));
        }
        now = now.child(like);
    }

    let repeat_icon = if snap.repeat == RepeatMode::One { &icons::REPEAT_ONE } else { &icons::REPEAT };
    let transport = row()
        .gap(10.0)
        .center()
        .child(icon_button(k, "shuffle", &icons::SHUFFLE, 18.0, "Shuffle", snap.shuffle, |s: &mut App| {
            s.send(Command::ToggleShuffle)
        }))
        .child(icon_button(k, "prev", &icons::PREV, 20.0, "Previous", false, |s: &mut App| s.send(Command::Previous)))
        .child(play)
        .child(next)
        .child(icon_button(
            k,
            "repeat",
            repeat_icon,
            18.0,
            "Repeat",
            snap.repeat != RepeatMode::None,
            |s: &mut App| s.send(Command::CycleRepeat),
        ));
    let middle = col().grow(1.0).shrink().max_w(640.0).gap(4.0).items_center().child(transport).child(
        row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(text(fmt_time(pos)).font(k.ty.small.features("'tnum' 1")).color(c.text_muted))
            .child(seek)
            .child(text(fmt_time(dur)).font(k.ty.small.features("'tnum' 1")).color(c.text_muted)),
    );
    let mut right = row().gap(4.0).center_y().justify_end().child(icon_button(
        k,
        "mute",
        if snap.muted || snap.volume == 0.0 { &icons::MUTED } else { &icons::VOLUME },
        18.0,
        "Mute",
        false,
        |s: &mut App| s.send(Command::ToggleMute),
    ));
    if width == Width::Wide {
        let vol = if snap.muted { 0.0 } else { snap.volume };
        right = right.w(320.0).child(
            Slider::new("volume", vol)
                .label("Volume")
                .hide_label()
                .width(110.0)
                .on_change(|s: &mut App, v: f32, _| {
                    if s.snap.muted {
                        s.send(Command::SetMuted(false));
                    }
                    s.send(Command::SetVolume(v));
                })
                .build(k),
        );
    }
    row()
        .key("player-bar")
        .w_full()
        .h(84.0)
        .px(18.0)
        .gap(20.0)
        .center_y()
        .fill(c.layer_01)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak)
        .child(now)
        .child(el().grow(1.0).center().child(middle))
        .child(right.child(lyrics).child(queue))
}

/// The art, title and artist of what's playing.
fn now_playing(s: &App, k: &Kit, art_size: f32) -> El {
    let c = &k.c;
    let Some(t) = &s.snap.track else {
        return row().grow(1.0).shrink().child(text("Nothing playing").font(k.ty.ui).color(c.text_faint).truncate());
    };
    let art = artwork(s, &t.thumbnails, &t.id, art_size, 6.0);
    let playing = s.snap.status == PlaybackStatus::Playing;
    let art = if s.visualizer && playing { visualizer(s, k, art, art_size) } else { art };
    let album = t.album.clone();
    let artist = t.artists.first().and_then(|a| a.id.clone());
    row().gap(12.0).center_y().grow(1.0).shrink().child(art).child(
        col()
            .gap(3.0)
            .grow(1.0)
            .shrink()
            .child(text(t.title.clone()).font(k.ty.ui_medium).color(c.text_base).truncate().on_press(
                move |s: &mut App| {
                    if let Some(a) = &album {
                        s.go(Route::Album(a.id.clone()))
                    }
                },
            ))
            .child(text(sub_line(t)).font(k.ty.small).color(c.text_muted).truncate().on_press(move |s: &mut App| {
                if let Some(a) = &artist {
                    s.go(Route::Artist(a.clone()))
                }
            })),
    )
}

/// Bottom tabs, in place of the sidebar on a phone.
pub fn tab_bar(s: &App, k: &Kit) -> El {
    let c = &k.c;
    let tabs: [(&str, &'static rune::Icon, Route); 5] = [
        ("Home", &icons::HOME, Route::Home),
        ("Explore", &icons::EXPLORE, Route::Explore),
        ("Library", &icons::LIBRARY, Route::Library),
        ("Plugins", &icons::PLUGINS, Route::Plugins),
        ("Settings", &icons::SETTINGS, Route::Settings),
    ];
    let mut bar =
        row().key("tab-bar").w_full().h(56.0).fill(c.layer_01).border_sides([1.0, 0.0, 0.0, 0.0], c.border_weak);
    for (label, i, r) in tabs {
        let on = s.nav.current == r && !s.cover;
        let color = if on { c.text_accent } else { c.text_muted };
        bar = bar.child(
            col()
                .key(format!("tab-{}", label.to_lowercase()))
                .grow(1.0)
                .h_full()
                .gap(3.0)
                .center()
                .role("tab")
                .label(label.to_owned())
                .focusable(true)
                .child(icon(i, 20.0).color(color))
                .child(text(label.to_owned()).font(k.ty.small).color(color))
                .on_press(move |s: &mut App| s.go(r.clone())),
        );
    }
    bar
}

/// The queue and lyrics; `covering` adds a close button.
pub fn side_pane(s: &App, k: &Kit, layer: &mut Vec<El>, covering: bool) -> El {
    let c = &k.c;
    let mut tabs = row()
        .w_full()
        .gap(4.0)
        .px(12.0)
        .pt(12.0)
        .center_y()
        .child(tab(k, "tab-queue", "Up next", s.side == Side::Queue, |s: &mut App| s.side = Side::Queue))
        .child(tab(k, "tab-lyrics", "Lyrics", s.side == Side::Lyrics, |s: &mut App| {
            s.side = Side::Lyrics;
            s.ensure_lyrics();
        }));
    if covering {
        tabs = tabs.child(el().grow(1.0)).child(icon_button(
            k,
            "side-close",
            &icons::CLOSE,
            14.0,
            "Close",
            false,
            |s: &mut App| s.cover = false,
        ));
    }
    let body = match s.side {
        Side::Queue => queue(s, k),
        Side::Lyrics => col().key("dank-lyrics").w_full().grow(1.0).min_h(0.0).child(crate::lyrics::view(s, k, layer)),
    };
    col().w_full().h_full().gap(8.0).fill(c.bg_base).child(tabs).child(body)
}

fn tab(k: &Kit, key: &str, label: &str, on: bool, f: impl Fn(&mut App) + 'static) -> El {
    let c = &k.c;
    el().key(key.to_owned())
        .h(32.0)
        .px(14.0)
        .center()
        .radius(16.0)
        .role("tab")
        .label(label.to_owned())
        .fill(if on { c.layer_03 } else { rune::Color::TRANSPARENT })
        .hover_fill(c.hover)
        .child(text(label.to_owned()).font(k.ty.ui_medium).color(if on { c.text_base } else { c.text_muted }))
        .on_press(f)
}

fn queue(s: &App, k: &Kit) -> El {
    let c = &k.c;
    let q = s.snap.queue.clone();
    if q.is_empty() {
        return centered_message(k, "The queue is empty.");
    }
    let cur = s.snap.queue_index;
    let mut list = col().key("queue-list").w_full().px(8.0).gap(2.0);
    for (i, t) in q.iter().enumerate() {
        let is_cur = Some(i) == cur;
        list = list.child(
            row()
                .key(format!("q-{i}-{}", t.id))
                .w_full()
                .h(56.0)
                .px(8.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .fill(if is_cur { c.layer_02 } else { rune::Color::TRANSPARENT })
                .hover_fill(c.hover)
                .child(artwork(s, &t.thumbnails, &t.id, 40.0, 4.0))
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .shrink()
                        .child(
                            text(t.title.clone())
                                .font(k.ty.ui_medium)
                                .color(if is_cur { c.text_accent } else { c.text_base })
                                .truncate(),
                        )
                        .child(text(t.artist_line()).font(k.ty.small).color(c.text_muted).truncate()),
                )
                .child(text(t.duration.map(fmt_time).unwrap_or_default()).font(k.ty.small).color(c.text_faint))
                .child(icon_button(
                    k,
                    format!("q-rm-{i}"),
                    &icons::CLOSE,
                    12.0,
                    "Remove from queue",
                    false,
                    move |s: &mut App| s.send(Command::RemoveFromQueue(i)),
                ))
                .on_press(move |s: &mut App| s.send(Command::JumpTo(i))),
        );
    }
    col().key("queue-scroll").w_full().grow(1.0).min_h(0.0).scroll(rune::ScrollSpec { stick_bottom: false }).child(list)
}

/// Pear's visualizer: spectrum bars rising behind the cover art.
fn visualizer(s: &App, k: &Kit, art: El, size: f32) -> El {
    let bands = s.sv.extras.host.as_ref().and_then(|h| h.audio.as_ref()).map(|a| a.spectrum(14)).unwrap_or_default();
    let mut bars =
        row().key("viz").absolute(0.0, 0.0).size(size, size).gap(1.0).items_end().radius(6.0).clip_rounded(6.0);
    for (i, v) in bands.iter().enumerate() {
        let h = (v.powf(0.6) * size).clamp(2.0, size);
        bars = bars.child(el().key(format!("viz-{i}")).w(3.0).h(h).radius(1.5).fill(k.c.text_accent.alpha(0.85)));
    }
    el().size(size, size).child(art.layer_opacity(0.55)).child(bars)
}

/// The seek bar: a flat track, the played part in the accent, and a round thumb that shows
/// while the pointer is over it (or a drag holds it). Press or drag anywhere to seek.
fn seek_bar(k: &Kit, pos: f64, dur: f64, width: Option<f32>) -> El {
    const H: f32 = 16.0;
    const TRACK: f32 = 4.0;
    const THUMB: f32 = 12.0;
    let c = &k.c;
    let w = width.unwrap_or(0.0).max(0.0);
    let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let played = w * frac;
    let y = (H - TRACK) / 2.0;
    el().key("seek-track")
        .grow(1.0)
        .h(H)
        .role("slider")
        .label("Seek")
        .cursor(rune::Cursor::Pointer)
        .hover_group()
        .child(el().key("seek-rest").absolute(0.0, y).w(w).h(TRACK).radius(TRACK / 2.0).fill(c.border_base))
        .child(el().key("seek-played").absolute(0.0, y).w(played).h(TRACK).radius(TRACK / 2.0).fill(c.text_accent))
        .child(
            el().key("seek-thumb")
                .absolute((played - THUMB / 2.0).clamp(0.0, (w - THUMB).max(0.0)), (H - THUMB) / 2.0)
                .size(THUMB, THUMB)
                .radius(THUMB / 2.0)
                .fill(c.text_base)
                .group_opacity(0.0, 1.0),
        )
        .on_drag(|s: &mut App, d: &mut rune::Drag, _: &mut rune::Tx| {
            let dur = s.snap.duration().unwrap_or(0.0);
            if dur <= 0.0 || d.w <= 0.0 {
                return;
            }
            let target = f64::from((d.x / d.w).clamp(0.0, 1.0)) * dur;
            if matches!(d.phase, rune::Phase::Up) {
                s.scrub = None;
                s.send(Command::Seek(target));
            } else {
                s.scrub = Some(target);
            }
        })
}
