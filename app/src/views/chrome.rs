//! The window around the pages: sidebar, toolbar, player bar and the queue/lyrics pane.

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
            .cursor(rune::Cursor::Pointer)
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
                        .cursor(rune::Cursor::Pointer)
                        .key(format!("side-pl-{i}")),
                );
            }
        }
    }
    sb.build(k).cursor(rune::Cursor::Pointer)
}

pub fn toolbar(s: &App, k: &Kit) -> El {
    let c = &k.c;
    let back = icon_button(k, "nav-back", &icons::BACK, 18.0, "Back", false, |s: &mut App| s.back());
    let fwd = icon_button(k, "nav-forward", &icons::FORWARD, 18.0, "Forward", false, |s: &mut App| s.forward());
    let field = row()
        .key("search")
        .w(420.0)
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
                .on_edit(|s: &mut App| &mut s.search)
                .on_submit(|s: &mut App, _| s.submit_search()),
        );
    let _ = (s.nav.can_back(), s.nav.can_forward());
    row().w_full().gap(6.0).center_y().child(back).child(fwd).child(field.ml(8.0))
}

pub fn suggestions(s: &App, k: &Kit) -> Option<El> {
    if s.suggestions.is_empty() || !s.search.focused {
        return None;
    }
    let c = &k.c;
    let mut list = col().key("suggestions").w(420.0).padding(6.0).radius(12.0).fill(c.surface_float);
    for (i, q) in s.suggestions.iter().take(8).enumerate() {
        let q2 = q.clone();
        list = list.child(
            row()
                .key(format!("sugg-{i}"))
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .hover_fill(c.hover)
                .child(icon(&icons::SEARCH, 14.0).color(c.icon_faint))
                .child(text(q.clone()).font(k.ty.ui).color(c.text_base).truncate())
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut App| {
                    s.search = rune::TextEdit::new(q2.clone());
                    s.submit_search();
                }),
        );
    }
    Some(k.elevate(list, &k.elevation.floating))
}

pub fn player_bar(s: &App, k: &Kit, track_w: Option<f32>) -> El {
    let c = &k.c;
    let snap = &s.snap;
    let playing = snap.status == PlaybackStatus::Playing;
    let dur = snap.duration().unwrap_or(0.0);
    let pos = s.scrub.unwrap_or_else(|| snap.position()).min(dur.max(0.0));

    let now = match &snap.track {
        Some(t) => {
            let art = artwork(s, &t.thumbnails, &t.id, 56.0, 6.0);
            let art = if s.visualizer && playing { visualizer(s, k, art) } else { art };
            let liked = t.like == LikeStatus::Like;
            let disliked = t.like == LikeStatus::Dislike;
            let album = t.album.clone();
            let artist = t.artists.first().and_then(|a| a.id.clone());
            row()
                .gap(12.0)
                .center_y()
                .w(320.0)
                .shrink()
                .child(art)
                .child(
                    col()
                        .gap(3.0)
                        .grow(1.0)
                        .shrink()
                        .child(
                            text(t.title.clone())
                                .font(k.ty.ui_medium)
                                .color(c.text_base)
                                .truncate()
                                .cursor(rune::Cursor::Pointer)
                                .on_press(move |s: &mut App| {
                                    if let Some(a) = &album {
                                        s.go(Route::Album(a.id.clone()))
                                    }
                                }),
                        )
                        .child(
                            text(sub_line(t))
                                .font(k.ty.small)
                                .color(c.text_muted)
                                .truncate()
                                .cursor(rune::Cursor::Pointer)
                                .on_press(move |s: &mut App| {
                                    if let Some(a) = &artist {
                                        s.go(Route::Artist(a.clone()))
                                    }
                                }),
                        ),
                )
                .child(icon_button(
                    k,
                    "dislike",
                    if disliked { &icons::DISLIKE_ON } else { &icons::DISLIKE },
                    18.0,
                    "Dislike",
                    disliked,
                    |s: &mut App| s.send(Command::ToggleDislike),
                ))
                .child(icon_button(
                    k,
                    "like",
                    if liked { &icons::LIKE_ON } else { &icons::LIKE },
                    18.0,
                    "Like",
                    liked,
                    |s: &mut App| s.send(Command::ToggleLike),
                ))
        }
        None => row().w(320.0).child(text("Nothing playing").font(k.ty.ui).color(c.text_faint)),
    };

    let repeat_icon = if snap.repeat == RepeatMode::One { &icons::REPEAT_ONE } else { &icons::REPEAT };
    let play_icon = if playing { &icons::PAUSE } else { &icons::PLAY };
    let busy = snap.buffering && playing;
    let play = el()
        .key("play")
        .size(44.0, 44.0)
        .radius(22.0)
        .center()
        .fill(c.bg_contrast)
        .role("button")
        .label(if playing { "Pause" } else { "Play" })
        .focusable(true)
        .hover_scale(1.05)
        .child(if busy { rune_kit::Spinner::new().build(k) } else { icon(play_icon, 22.0).color(c.text_contrast) })
        .cursor(rune::Cursor::Pointer)
        .on_press(|s: &mut App| s.send(Command::PlayPause));
    let transport = row()
        .gap(10.0)
        .center()
        .child(icon_button(k, "shuffle", &icons::SHUFFLE, 18.0, "Shuffle", snap.shuffle, |s: &mut App| {
            s.send(Command::ToggleShuffle)
        }))
        .child(icon_button(k, "prev", &icons::PREV, 20.0, "Previous", false, |s: &mut App| s.send(Command::Previous)))
        .child(play)
        .child(icon_button(k, "next", &icons::NEXT, 20.0, "Next", false, |s: &mut App| s.send(Command::Next)))
        .child(icon_button(
            k,
            "repeat",
            repeat_icon,
            18.0,
            "Repeat",
            snap.repeat != RepeatMode::None,
            |s: &mut App| s.send(Command::CycleRepeat),
        ));
    let seek = wavy_seek(k, pos, dur, playing && !busy, track_w);
    let middle = col().grow(1.0).shrink().max_w(640.0).gap(4.0).items_center().child(transport).child(
        row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(text(fmt_time(pos)).font(k.ty.small.features("'tnum' 1")).color(c.text_muted))
            .child(seek)
            .child(text(fmt_time(dur)).font(k.ty.small.features("'tnum' 1")).color(c.text_muted)),
    );
    let vol = if snap.muted { 0.0 } else { snap.volume };
    let right = row()
        .w(320.0)
        .gap(4.0)
        .center_y()
        .justify_end()
        .child(icon_button(
            k,
            "mute",
            if snap.muted || snap.volume == 0.0 { &icons::MUTED } else { &icons::VOLUME },
            18.0,
            "Mute",
            false,
            |s: &mut App| s.send(Command::ToggleMute),
        ))
        .child(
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
                .build(k)
                .cursor(rune::Cursor::Pointer),
        )
        .child(icon_button(
            k,
            "lyrics",
            &icons::LYRICS,
            18.0,
            "Lyrics",
            s.side == Side::Lyrics && s.inspector.is_open(),
            |s: &mut App| toggle_side(s, Side::Lyrics),
        ))
        .child(icon_button(
            k,
            "queue",
            &icons::QUEUE,
            18.0,
            "Queue",
            s.side == Side::Queue && s.inspector.is_open(),
            |s: &mut App| toggle_side(s, Side::Queue),
        ));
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
        .child(right)
}

fn toggle_side(s: &mut App, side: Side) {
    if s.inspector.is_open() && s.side == side {
        s.inspector.toggle();
    } else {
        s.side = side;
        if !s.inspector.is_open() {
            s.inspector.toggle();
        }
        if side == Side::Lyrics {
            s.ensure_lyrics();
        }
    }
}

pub fn side_pane(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let c = &k.c;
    let tabs = row()
        .gap(4.0)
        .px(12.0)
        .pt(12.0)
        .child(tab(k, "tab-queue", "Up next", s.side == Side::Queue, |s: &mut App| s.side = Side::Queue))
        .child(tab(k, "tab-lyrics", "Lyrics", s.side == Side::Lyrics, |s: &mut App| {
            s.side = Side::Lyrics;
            s.ensure_lyrics();
        }));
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
        .cursor(rune::Cursor::Pointer)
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
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut App| s.send(Command::JumpTo(i))),
        );
    }
    col().key("queue-scroll").w_full().grow(1.0).min_h(0.0).scroll(rune::ScrollSpec { stick_bottom: false }).child(list)
}

/// Pear's visualizer: spectrum bars rising behind the cover art.
fn visualizer(s: &App, k: &Kit, art: El) -> El {
    let bands = s.sv.extras.host.as_ref().and_then(|h| h.audio.as_ref()).map(|a| a.spectrum(14)).unwrap_or_default();
    let mut bars =
        row().key("viz").absolute(0.0, 0.0).size(56.0, 56.0).gap(1.0).items_end().radius(6.0).clip_rounded(6.0);
    for (i, v) in bands.iter().enumerate() {
        let h = (v.powf(0.6) * 56.0).clamp(2.0, 56.0);
        bars = bars.child(el().key(format!("viz-{i}")).w(3.0).h(h).radius(1.5).fill(k.c.text_accent.alpha(0.85)));
    }
    el().size(56.0, 56.0).child(art.layer_opacity(0.55)).child(bars)
}

/// The seek bar: a wave while playing (Material 3's expressive progress), flat while paused or
/// loading. The played part waves and drifts, the rest is a flat track, and a pill marks where
/// playback is. Press or drag anywhere on it to seek; the wave follows the drag.
fn wavy_seek(k: &Kit, pos: f64, dur: f64, waving: bool, width: Option<f32>) -> El {
    use rune::{LineCap, Path, Shape};
    const H: f32 = 22.0;
    const WAVELENGTH: f32 = 28.0;
    const AMPLITUDE: f32 = 2.6;
    const STROKE: f32 = 4.0;
    // One wavelength a second, drifting right, the same way the line plays.
    static DRIFT: &[rune::Beat] = &[
        rune::Beat::new(0.0).translate(-WAVELENGTH, 0.0).easing(rune::Easing::LINEAR),
        rune::Beat::new(1.1).translate(0.0, 0.0).easing(rune::Easing::LINEAR),
    ];
    let c = &k.c;
    let accent = c.text_accent;
    let w = width.unwrap_or(0.0).max(0.0);
    let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let played = (w * frac).max(0.0);
    let mid = H / 2.0;

    // The rest of the track, flat, from just after the thumb.
    let rest_x = (played + 6.0).min(w);
    let rest = Shape::new().line([rest_x, mid], [w.max(rest_x), mid], STROKE, LineCap::Round, c.border_base);

    // The played part: a sine wave one wavelength wider than it, slid along by `DRIFT` and cut
    // to the played width by its parent.
    let played_el = if waving && played > 2.0 {
        let span = played + WAVELENGTH * 2.0;
        let mut path = Path::new().move_to([0.0, mid]);
        let steps = (span / 2.0).ceil() as usize;
        for n in 1..=steps {
            let x = n as f32 * 2.0;
            let y = mid + AMPLITUDE * (x / WAVELENGTH * std::f32::consts::TAU).sin();
            path = path.line_to([x, y]);
        }
        let wave = el()
            .key("seek-wave")
            .absolute(0.0, 0.0)
            .size(span, H)
            .shape(Shape::new().stroke_path(&path, STROKE, LineCap::Round, accent))
            .sequence(rune::Sequence::new(DRIFT).repeating());
        el().key("seek-played").absolute(0.0, 0.0).size((played - 3.0).max(0.0), H).clip_rounded(0.0).child(wave)
    } else {
        el().key("seek-played").absolute(0.0, 0.0).size(played, H).shape(Shape::new().line(
            [STROKE / 2.0, mid],
            [(played - 4.0).max(STROKE / 2.0), mid],
            STROKE,
            LineCap::Round,
            accent,
        ))
    };
    let thumb =
        el().key("seek-thumb").absolute((played - 2.0).max(0.0), mid - 9.0).size(4.0, 18.0).radius(2.0).fill(accent);

    el().key("seek-track")
        .grow(1.0)
        .h(H)
        .role("slider")
        .label("Seek")
        .cursor(rune::Cursor::Pointer)
        .shape(rest)
        .child(played_el)
        .child(thumb)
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
