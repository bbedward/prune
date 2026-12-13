//! The main pane's pages.

use super::Width;
use super::common::*;
use crate::api::{LibraryPage, SearchPage};
use crate::inbox::Page;
use crate::route::Route;
use crate::state::{App, Load};
use prune_core::{Album, Artist, Command, Item, Playlist, QueueSource, Shelf, Track};
use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

pub fn page(s: &App, k: &Kit) -> El {
    let route = &s.nav.current;
    let body = match route {
        Route::Settings => super::settings::settings(s, k),
        Route::Plugins => super::settings::plugins(s, k),
        _ => match s.pages.get(route) {
            None | Some(Load::Loading) => spinner_page(k),
            Some(Load::Failed(e)) => col()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(centered_message(k, &format!("Couldn't load this page: {e}")))
                .child(Button::new("Try again").on_press(|s: &mut App| s.reload()).build(k).key("retry")),
            Some(Load::Ready(p)) => match p {
                Page::Shelves(shelves) => shelves_page(s, k, route.title(), shelves),
                Page::Search(r) => search_page(s, k, r),
                Page::Album(a) => album_page(s, k, a),
                Page::Artist(a) => artist_page(s, k, a),
                Page::Playlist(p) => playlist_page(s, k, p),
                Page::Library(l) => library_page(s, k, l),
            },
        },
    };
    let px = if s.width.get() == Width::Compact { 16.0 } else { 32.0 };
    col().key(format!("page-{route:?}")).w_full().px(px).pt(12.0).pb(40.0).gap(32.0).child(body)
}

fn shelves_page(s: &App, k: &Kit, title: &str, shelves: &[Shelf]) -> El {
    let mut c = col().w_full().gap(36.0).child(text(title.to_owned()).font(TITLE_XL).color(k.c.text_base));
    if shelves.is_empty() {
        return c.child(centered_message(k, "Nothing here yet."));
    }
    for (i, sh) in shelves.iter().enumerate() {
        c = c.child(shelf(s, k, &format!("shelf{i}"), &sh.title, &sh.items));
    }
    c
}

fn search_page(s: &App, k: &Kit, r: &SearchPage) -> El {
    let q = if let Route::Search(q) = &s.nav.current { q.clone() } else { String::new() };
    let mut c = col().w_full().gap(32.0).child(text(format!("Results for “{q}”")).font(TITLE_L).color(k.c.text_base));
    if let Some(top) = &r.top {
        c = c.child(
            col().gap(12.0).child(text("Top result").font(TITLE_M).color(k.c.text_base)).child(top_result(s, k, top)),
        );
    }
    for (i, sh) in r.shelves.iter().enumerate() {
        if sh.items.is_empty() {
            continue;
        }
        if sh.items.iter().all(|it| matches!(it, Item::Track(_))) {
            let tracks: Vec<Track> =
                sh.items.iter().filter_map(|it| if let Item::Track(t) = it { Some(t.clone()) } else { None }).collect();
            let mut list = col().w_full().gap(2.0);
            for ti in 0..tracks.len().min(8) {
                list = list.child(track_row(
                    s,
                    k,
                    format!("sr{i}-{ti}"),
                    &tracks,
                    ti,
                    QueueSource::Search(q.clone()),
                    true,
                ));
            }
            c = c.child(
                col().w_full().gap(10.0).child(text(sh.title.clone()).font(TITLE_M).color(k.c.text_base)).child(list),
            );
        } else {
            c = c.child(shelf(s, k, &format!("ss{i}"), &sh.title, &sh.items));
        }
    }
    c
}

fn top_result(s: &App, k: &Kit, it: &Item) -> El {
    let c = &k.c;
    let owned = it.clone();
    let id = match it {
        Item::Track(t) => t.id.to_string(),
        Item::Album(a) => a.id.clone(),
        Item::Artist(a) => a.id.clone(),
        Item::Playlist(p) => p.id.clone(),
    };
    let round = matches!(it, Item::Artist(_));
    let kind = match it {
        Item::Track(t) => format!("Song • {}", t.artist_line()),
        Item::Album(a) => {
            format!("Album • {}", a.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", "))
        }
        Item::Artist(_) => "Artist".into(),
        Item::Playlist(p) => format!("Playlist • {}", p.author.clone().unwrap_or_default()),
    };
    let art = if s.width.get() == Width::Compact { 72.0 } else { 112.0 };
    row()
        .key("top-result")
        .w_full()
        .max_w(560.0)
        .padding(18.0)
        .gap(20.0)
        .center_y()
        .radius(14.0)
        .fill(c.layer_01)
        .hover_fill(c.layer_02)
        .role("button")
        .label(it.title().to_owned())
        .child(artwork(s, it.thumbnails(), &id, art, if round { art / 2.0 } else { 8.0 }))
        .child(
            col()
                .gap(6.0)
                .grow(1.0)
                .shrink()
                .child(text(it.title().to_owned()).font(TITLE_L).color(c.text_base).truncate())
                .child(text(kind).font(k.ty.body).color(c.text_muted).truncate()),
        )
        .on_press(move |s: &mut App| open_item(s, &owned))
}

fn header(
    s: &App,
    k: &Kit,
    thumbs: &[prune_core::Thumbnail],
    id: &str,
    round: bool,
    title: &str,
    lines: Vec<String>,
    actions: El,
) -> El {
    let c = &k.c;
    let mut info =
        col().gap(8.0).grow(1.0).shrink().child(text(title.to_owned()).font(TITLE_XL).color(c.text_base).wrap());
    for l in lines {
        info = info.child(text(l).font(k.ty.body).color(c.text_muted).wrap());
    }
    let info = info.child(actions.mt(12.0));
    match s.width.get() {
        // On a phone the art goes above the title.
        Width::Compact => {
            col().w_full().gap(20.0).child(artwork(s, thumbs, id, 180.0, if round { 90.0 } else { 10.0 })).child(info)
        }
        w => {
            let art = if w == Width::Wide { 220.0 } else { 160.0 };
            row()
                .w_full()
                .gap(28.0)
                .items_end()
                .child(artwork(s, thumbs, id, art, if round { art / 2.0 } else { 10.0 }))
                .child(info)
        }
    }
}

fn play_buttons(k: &Kit, key: &str, tracks: Vec<Track>, source: QueueSource) -> El {
    let shuffled = tracks.clone();
    let src2 = source.clone();
    row()
        .gap(10.0)
        .child(
            Button::new("Play")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Large)
                .on_press(move |s: &mut App| {
                    s.send(Command::SetShuffle(false));
                    s.play_tracks(&tracks, 0, source.clone());
                })
                .build(k)
                .key(format!("{key}-play")),
        )
        .child(
            Button::new("Shuffle")
                .control_size(ControlSize::Large)
                .on_press(move |s: &mut App| {
                    s.send(Command::SetShuffle(true));
                    s.play_tracks(&shuffled, 0, src2.clone());
                })
                .build(k)
                .key(format!("{key}-shuffle")),
        )
}

fn album_page(s: &App, k: &Kit, a: &Album) -> El {
    let artists = a.summary.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
    let total: f64 = a.tracks.iter().filter_map(|t| t.duration).sum();
    let mut meta = format!("{} • {}", if a.summary.kind.is_empty() { "Album" } else { &a.summary.kind }, artists);
    if let Some(y) = a.summary.year {
        meta.push_str(&format!(" • {y}"));
    }
    let lines = vec![meta, format!("{} songs • {}", a.tracks.len(), fmt_time(total))];
    let src = QueueSource::Album(a.summary.id.clone());
    let mut list = col().w_full().gap(2.0);
    for i in 0..a.tracks.len() {
        list = list.child(track_row(s, k, format!("al-{i}"), &a.tracks, i, src.clone(), false));
    }
    col()
        .w_full()
        .gap(28.0)
        .child(header(
            s,
            k,
            &a.summary.thumbnails,
            &a.summary.id,
            false,
            &a.summary.name,
            lines,
            play_buttons(k, "album", a.tracks.clone(), src.clone()),
        ))
        .child(list)
}

fn playlist_page(s: &App, k: &Kit, p: &Playlist) -> El {
    let mut lines = Vec::new();
    let mut meta = "Playlist".to_string();
    if let Some(a) = &p.summary.author {
        meta.push_str(&format!(" • {a}"));
    }
    lines.push(meta);
    lines.push(format!("{} songs", p.summary.track_count.unwrap_or(p.tracks.len() as u64)));
    let src = QueueSource::Playlist(p.summary.id.clone());
    let mut list = col().w_full().gap(2.0);
    for i in 0..p.tracks.len() {
        list = list.child(track_row(s, k, format!("pl-{i}"), &p.tracks, i, src.clone(), true));
    }
    col()
        .w_full()
        .gap(28.0)
        .child(header(
            s,
            k,
            &p.summary.thumbnails,
            &p.summary.id,
            false,
            &p.summary.name,
            lines,
            play_buttons(k, "playlist", p.tracks.clone(), src.clone()),
        ))
        .child(list)
}

fn artist_page(s: &App, k: &Kit, a: &Artist) -> El {
    let mut lines = Vec::new();
    if let Some(sub) = &a.summary.subscribers {
        lines.push(sub.clone());
    }
    let src = QueueSource::Artist(a.summary.id.clone());
    let first = a.top_tracks.first().cloned();
    let actions = row().gap(10.0).child(play_buttons(k, "artist", a.top_tracks.clone(), src.clone())).child(
        Button::new("Radio")
            .control_size(ControlSize::Large)
            .on_press(move |s: &mut App| {
                if let Some(t) = &first {
                    s.send(Command::PlayRadio(t.clone()));
                }
            })
            .build(k)
            .key("artist-radio"),
    );
    let mut c = col().w_full().gap(36.0).child(header(
        s,
        k,
        &a.summary.thumbnails,
        &a.summary.id,
        true,
        &a.summary.name,
        lines,
        actions,
    ));
    if !a.top_tracks.is_empty() {
        let mut list = col().w_full().gap(2.0);
        for i in 0..a.top_tracks.len().min(10) {
            list = list.child(track_row(s, k, format!("ar-{i}"), &a.top_tracks, i, src.clone(), true));
        }
        c = c.child(col().w_full().gap(10.0).child(text("Songs").font(TITLE_M).color(k.c.text_base)).child(list));
    }
    let shelves: [(&str, Vec<Item>); 3] = [
        ("Albums", a.albums.iter().cloned().map(Item::Album).collect()),
        ("Singles & EPs", a.singles.iter().cloned().map(Item::Album).collect()),
        ("Fans might also like", a.related.iter().cloned().map(Item::Artist).collect()),
    ];
    for (i, (title, items)) in shelves.iter().enumerate() {
        if !items.is_empty() {
            c = c.child(shelf(s, k, &format!("arsh{i}"), title, items));
        }
    }
    if let Some(d) = &a.description {
        c = c.child(
            col()
                .gap(8.0)
                .max_w(760.0)
                .child(text("About").font(TITLE_M).color(k.c.text_base))
                .child(text(d.clone()).font(k.ty.body).color(k.c.text_muted).wrap()),
        );
    }
    c
}

fn library_page(s: &App, k: &Kit, l: &LibraryPage) -> El {
    let mut c = col().w_full().gap(36.0).child(text("Library").font(TITLE_XL).color(k.c.text_base));
    if s.account.is_none() {
        c = c.child(
            col()
                .gap(12.0)
                .max_w(560.0)
                .child(
                    text("Sign in to see your playlists, albums, artists and liked songs.")
                        .font(k.ty.body)
                        .color(k.c.text_muted)
                        .wrap(),
                )
                .child(
                    Button::new("Sign in")
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut App| s.go(Route::Settings))
                        .build(k)
                        .key("lib-signin"),
                ),
        );
    }
    if !l.liked.is_empty() {
        let mut list = col().w_full().gap(2.0);
        for i in 0..l.liked.len().min(12) {
            list = list.child(track_row(
                s,
                k,
                format!("liked-{i}"),
                &l.liked,
                i,
                QueueSource::Playlist("LM".into()),
                true,
            ));
        }
        c = c.child(col().w_full().gap(10.0).child(text("Liked songs").font(TITLE_M).color(k.c.text_base)).child(list));
    }
    for (i, (title, items)) in
        [("Playlists", &l.playlists), ("Albums", &l.albums), ("Artists", &l.artists)].iter().enumerate()
    {
        if !items.is_empty() {
            c = c.child(shelf(s, k, &format!("lib{i}"), title, items));
        }
    }
    if !l.history.is_empty() {
        let mut list = col().w_full().gap(2.0);
        for i in 0..l.history.len().min(20) {
            list = list.child(track_row(s, k, format!("hist-{i}"), &l.history, i, QueueSource::None, true));
        }
        c = c.child(
            col().w_full().gap(10.0).child(text("Recently played").font(TITLE_M).color(k.c.text_base)).child(list),
        );
    }
    c
}
