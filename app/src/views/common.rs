//! Pieces every page uses: artwork, track rows, cards and shelves.

use crate::state::App;
use prune_core::{Item, QueueSource, Thumbnail, Track, best_thumbnail, resize_thumbnail_url};
use rune::{El, Icon, TextStyle, col, el, icon, oklch, row, text};
use rune_kit::Kit;

pub const TITLE_XL: TextStyle = TextStyle::new(30.0, 700.0);
pub const TITLE_L: TextStyle = TextStyle::new(22.0, 700.0);
pub const TITLE_M: TextStyle = TextStyle::new(17.0, 650.0);

pub fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".into();
    }
    let s = secs as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A stable hue for things without artwork.
fn hue_of(key: &str) -> f32 {
    let mut h: u32 = 2166136261;
    for b in key.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16777619);
    }
    (h % 360) as f32
}

/// The URL `artwork` fetches for `thumbs` at `size` points.
pub fn art_url(thumbs: &[Thumbnail], size: f32, scale: f32) -> Option<String> {
    let px = (size * scale).ceil() as u32;
    best_thumbnail(thumbs, px).map(|t| resize_thumbnail_url(&t.url, px.max(120)))
}

/// Square (or round) artwork, `size` points, from the best of `thumbs`.
pub fn artwork(s: &App, thumbs: &[Thumbnail], key: &str, size: f32, radius: f32) -> El {
    let px = (size * s.scale).ceil() as u32;
    let base = el().size(size, size).radius(radius).clip_rounded(radius);
    let url = best_thumbnail(thumbs, px).map(|t| resize_thumbnail_url(&t.url, px.max(120)));
    if let (Some(url), Some(art)) = (url, s.art.as_ref())
        && let Some(p) = art.get(&url)
    {
        return base.pixels(&p);
    }
    let h = hue_of(key);
    base.fill(oklch(0.32, 0.06, h)).center().child(icon(&crate::icons::MUSIC, size * 0.32).color(oklch(0.7, 0.05, h)))
}

pub fn icon_button(
    k: &Kit,
    key: impl Into<String>,
    i: &'static Icon,
    size: f32,
    label: &str,
    active: bool,
    on: impl Fn(&mut App) + 'static,
) -> El {
    let c = &k.c;
    el().key(key.into())
        .size(size + 12.0, size + 12.0)
        .radius((size + 12.0) / 2.0)
        .center()
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .hover_fill(c.hover)
        .child(icon(i, size).color(if active { c.text_accent } else { c.icon_base }))
        .on_press(on)
}

pub fn track_row(s: &App, k: &Kit, key: String, tracks: &[Track], i: usize, source: QueueSource, show_art: bool) -> El {
    let c = &k.c;
    let t = &tracks[i];
    let playing = s.snap.track.as_ref().is_some_and(|p| p.id == t.id);
    let list = tracks.to_vec();
    let mut left = row().gap(12.0).center_y().grow(1.0).shrink();
    if show_art {
        left = left.child(artwork(s, &t.thumbnails, &t.id, 40.0, 4.0));
    } else {
        left = left.child(el().w(24.0).center().child(text(format!("{}", i + 1)).font(k.ty.small).color(if playing {
            c.text_accent
        } else {
            c.text_faint
        })));
    }
    left = left.child(
        col()
            .gap(2.0)
            .grow(1.0)
            .shrink()
            .child(
                text(t.title.clone())
                    .font(k.ty.ui_medium)
                    .color(if playing { c.text_accent } else { c.text_base })
                    .truncate(),
            )
            .child(text(sub_line(t)).font(k.ty.small).color(c.text_muted).truncate()),
    );
    let dur = t.duration.map(fmt_time).unwrap_or_default();
    let radio_track = t.clone();
    let next_track = t.clone();
    row()
        .key(key)
        .w_full()
        .h(if show_art { 56.0 } else { 48.0 })
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .hover_fill(c.hover)
        .role("button")
        .label(format!("{} by {}", t.title, t.artist_line()))
        .child(left)
        .child(
            row()
                .gap(2.0)
                .center_y()
                .child(icon_button(
                    k,
                    format!("{}-next", t.id),
                    &crate::icons::PLAY_NEXT,
                    16.0,
                    "Play next",
                    false,
                    move |s: &mut App| {
                        s.send(prune_core::Command::PlayNext(vec![next_track.clone()]));
                        s.toast("Playing next");
                    },
                ))
                .child(icon_button(
                    k,
                    format!("{}-radio", t.id),
                    &crate::icons::RADIO,
                    16.0,
                    "Start radio",
                    false,
                    move |s: &mut App| {
                        s.send(prune_core::Command::PlayRadio(radio_track.clone()));
                    },
                )),
        )
        .child(el().w(44.0).child(text(dur).font(k.ty.small).color(c.text_faint)))
        .on_press(move |s: &mut App| s.play_tracks(&list, i, source.clone()))
}

pub fn sub_line(t: &Track) -> String {
    let mut s = t.artist_line();
    if let Some(a) = &t.album {
        if !s.is_empty() {
            s.push_str(" • ");
        }
        s.push_str(&a.name);
    }
    s
}

fn item_subtitle(it: &Item) -> String {
    match it {
        Item::Track(t) => t.artist_line(),
        Item::Album(a) => {
            let mut s = a.kind.clone();
            let artists: Vec<&str> = a.artists.iter().map(|x| x.name.as_str()).collect();
            if !artists.is_empty() {
                s = if s.is_empty() { artists.join(", ") } else { format!("{s} • {}", artists.join(", ")) };
            }
            if let Some(y) = a.year {
                s.push_str(&format!(" • {y}"));
            }
            s
        }
        Item::Artist(a) => a.subscribers.clone().unwrap_or_else(|| "Artist".into()),
        Item::Playlist(p) => p.author.clone().unwrap_or_else(|| "Playlist".into()),
    }
}

/// What pressing an item does: tracks play (with radio), the rest open their page.
pub fn open_item(s: &mut App, it: &Item) {
    use crate::route::Route;
    match it {
        Item::Track(t) => s.send(prune_core::Command::PlayRadio(t.clone())),
        Item::Album(a) => s.go(Route::Album(a.id.clone())),
        Item::Artist(a) => s.go(Route::Artist(a.id.clone())),
        Item::Playlist(p) => s.go(Route::Playlist(p.id.clone())),
    }
}

pub fn card(s: &App, k: &Kit, key: String, it: &Item, size: f32) -> El {
    let c = &k.c;
    let round = matches!(it, Item::Artist(_));
    let id = match it {
        Item::Track(t) => t.id.to_string(),
        Item::Album(a) => a.id.clone(),
        Item::Artist(a) => a.id.clone(),
        Item::Playlist(p) => p.id.clone(),
    };
    let owned = it.clone();
    col()
        .key(key)
        .w(size)
        .gap(8.0)
        .role("button")
        .label(it.title().to_owned())
        .child(artwork(s, it.thumbnails(), &id, size, if round { size / 2.0 } else { 6.0 }))
        .child(text(it.title().to_owned()).font(k.ty.ui_medium).color(c.text_base).truncate())
        .child(text(item_subtitle(it)).font(k.ty.small).color(c.text_muted).truncate())
        .on_press(move |s: &mut App| open_item(s, &owned))
}

/// A titled row of cards that scrolls sideways.
pub fn shelf(s: &App, k: &Kit, key: &str, title: &str, items: &[Item]) -> El {
    let c = &k.c;
    let all_tracks = items.iter().all(|i| matches!(i, Item::Track(_)));
    let compact = s.width.get() == super::Width::Compact;
    let body = if all_tracks && items.len() > 4 {
        // Track shelves read better as a grid of rows, as on YouTube Music.
        let tracks: Vec<Track> =
            items.iter().filter_map(|i| if let Item::Track(t) = i { Some(t.clone()) } else { None }).collect();
        let cols = tracks.len().div_ceil(4).min(4);
        // On a phone the next column peeks in.
        let col_w = if compact { 300.0 } else { 430.0 };
        let mut r = row().gap(16.0).w_full();
        for ci in 0..cols {
            let mut col_el = col().w(col_w).gap(2.0);
            for ri in 0..4 {
                let i = ci * 4 + ri;
                if i < tracks.len() {
                    col_el = col_el.child(track_row(s, k, format!("{key}-t{i}"), &tracks, i, QueueSource::None, true));
                }
            }
            r = r.child(col_el);
        }
        r
    } else {
        items.iter().enumerate().fold(row().gap(if compact { 14.0 } else { 18.0 }), |r, (i, it)| {
            r.child(card(s, k, format!("{key}-{i}"), it, if compact { 136.0 } else { 168.0 }))
        })
    };
    col()
        .key(key.to_owned())
        .w_full()
        .gap(14.0)
        .child(text(title.to_owned()).font(TITLE_M).color(c.text_base))
        .child(el().key(format!("{key}-scroll")).w_full().scroll_x().child(body.pb(6.0)))
}

pub fn centered_message(k: &Kit, msg: &str) -> El {
    col().w_full().h(240.0).center().child(text(msg.to_owned()).font(k.ty.body).color(k.c.text_muted))
}

pub fn spinner_page(k: &Kit) -> El {
    col().w_full().h(240.0).center().child(rune_kit::Spinner::new().build(k))
}
