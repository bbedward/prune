//! Live tests against music.youtube.com. Run with
//! `cargo test -p prune-ytm --test live -- --ignored --test-threads=2`.

use prune_core::{Item, Lyrics, TrackKind};
use prune_ytm::{SearchKind, Ytm};

const WEIRD_FISHES: &str = "LUjGtyYEi90";
const IN_RAINBOWS: &str = "MPREb_R6C9lU4QEg2";
const RADIOHEAD: &str = "UCr_iyUANcn9OX_yy9piYoLw";

fn ytm() -> (Ytm, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (Ytm::new(dir.path()), dir)
}

#[tokio::test]
#[ignore]
async fn home_has_shelves() {
    let (y, _d) = ytm();
    let feed = y.home().await.unwrap();
    for s in &feed.shelves {
        eprintln!("{} ({} items, first: {:?})", s.title, s.items.len(), s.items.first().map(Item::title));
    }
    assert!(feed.shelves.len() >= 3, "{} shelves", feed.shelves.len());
    assert!(feed.shelves.iter().all(|s| !s.items.is_empty()));
    let more = y.home_more(feed.continuation.as_deref().expect("continuation")).await.unwrap();
    assert!(!more.shelves.is_empty());
}

#[tokio::test]
#[ignore]
async fn search_finds_weird_fishes() {
    let (y, _d) = ytm();
    let r = y.search("radiohead weird fishes").await.unwrap();
    eprintln!("top: {:?}", r.top.as_ref().map(Item::title));
    let t = r.tracks.iter().find(|t| &*t.id == WEIRD_FISHES).unwrap_or_else(|| panic!("{:#?}", r.tracks));
    assert_eq!(t.artists[0].id.as_deref(), Some(RADIOHEAD));
    assert_eq!(t.album.as_ref().map(|a| a.id.as_str()), Some(IN_RAINBOWS));
    for t in r.tracks.iter().chain(&r.videos) {
        assert!(!t.artists.is_empty() && t.duration.is_some(), "{t:?}");
    }
    assert!(r.tracks.iter().all(|t| t.album.as_ref().is_some_and(|a| !a.name.is_empty())), "{:#?}", r.tracks);
    let tracks = y.search_filtered("radiohead weird fishes", SearchKind::Tracks).await.unwrap();
    assert!(tracks.iter().any(|i| matches!(i, Item::Track(t) if &*t.id == WEIRD_FISHES)));
    let videos = y.search_filtered("radiohead", SearchKind::Videos).await.unwrap();
    assert!(videos.iter().any(|i| matches!(i, Item::Track(t) if t.kind == TrackKind::Video)));
    let s = y.suggestions("radioh").await.unwrap();
    assert!(s.iter().any(|s| s.contains("radiohead")), "{s:?}");
}

#[tokio::test]
#[ignore]
async fn search_get_lucky_has_artists_and_album() {
    let (y, _d) = ytm();
    let r = y.search("daft punk get lucky").await.unwrap();
    let Some(Item::Track(top)) = &r.top else { panic!("{:?}", r.top) };
    assert!(top.artists.iter().any(|a| a.name == "Daft Punk" && a.id.is_some()), "{top:?}");
    assert!(top.album.is_some() && top.duration.is_some(), "{top:?}");
    assert!(r.tracks.iter().all(|t| !t.artists.is_empty() && t.album.is_some()), "{:#?}", r.tracks);
    assert!(r.albums.iter().all(|a| !a.artists.is_empty()));
}

#[tokio::test]
#[ignore]
async fn album_in_rainbows() {
    let (y, _d) = ytm();
    let a = y.album(IN_RAINBOWS).await.unwrap();
    assert_eq!(a.tracks.len(), 10);
    assert_eq!(a.summary.year, Some(2007));
    assert!(a.playlist_id.is_some());
    let t = &a.tracks[0];
    assert!(t.duration.is_some() && !t.thumbnails.is_empty() && t.album.is_some());
    assert_eq!(t.artists[0].id.as_deref(), Some(RADIOHEAD));
}

#[tokio::test]
#[ignore]
async fn artist_radiohead() {
    let (y, _d) = ytm();
    let a = y.artist(RADIOHEAD).await.unwrap();
    assert_eq!(a.summary.name, "Radiohead");
    assert!(!a.top_tracks.is_empty());
    assert!(!a.albums.is_empty());
    eprintln!(
        "{} top, {} albums, {} singles, {} related",
        a.top_tracks.len(),
        a.albums.len(),
        a.singles.len(),
        a.related.len()
    );
}

#[tokio::test]
#[ignore]
async fn playlist_and_more() {
    let (y, _d) = ytm();
    // Long YTM playlist so there is a continuation.
    let p = y.playlist("RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs").await.unwrap();
    assert!(!p.tracks.is_empty());
    eprintln!("{}: {} tracks, continuation {}", p.summary.name, p.tracks.len(), p.continuation.is_some());
    let big = y.playlist("PLMC9KNkIncKtPzgY-5rmhvj7fax8fdxoj").await.unwrap();
    eprintln!("{}: {} tracks", big.summary.name, big.tracks.len());
    let c = big.continuation.expect("big playlist continues");
    let more = y.playlist_more(&c).await.unwrap();
    assert!(!more.items.is_empty());
}

#[tokio::test]
#[ignore]
async fn radio_and_up_next() {
    let (y, _d) = ytm();
    let r = y.radio(WEIRD_FISHES).await.unwrap();
    assert!(r.len() >= 10, "{} tracks", r.len());
    let up = y.up_next(WEIRD_FISHES, None).await.unwrap();
    assert!(up.items.len() >= 10, "{} tracks", up.items.len());
    let more = y.up_next_more(up.continuation.as_deref().unwrap()).await.unwrap();
    assert!(!more.items.is_empty());
}

#[tokio::test]
#[ignore]
async fn track_details() {
    let (y, _d) = ytm();
    let t = y.track(WEIRD_FISHES).await.unwrap();
    assert_eq!(t.title, "Weird Fishes / Arpeggi");
    assert_eq!(t.album.unwrap().id, IN_RAINBOWS);
    assert_eq!(t.duration, Some(319.0));
    assert!(!t.explicit);
    // HUMBLE. (album version) is marked explicit.
    let h = y.track("H4RELGc9su8").await.unwrap();
    assert!(h.explicit, "{h:?}");
    // A music video is a Video.
    let v = y.track("tvTRZJ-4EyI").await.unwrap();
    assert_eq!(v.kind, TrackKind::Video, "{v:?}");
}

#[tokio::test]
#[ignore]
async fn lyrics_weird_fishes() {
    let (y, _d) = ytm();
    let l = y.lyrics(WEIRD_FISHES).await.unwrap().expect("lyrics");
    match l {
        Lyrics::Synced(lines) => {
            eprintln!("synced, {} lines", lines.len());
            assert!(lines.iter().any(|l| l.text.contains("deepest ocean")));
        }
        Lyrics::Plain(t) => {
            eprintln!("plain");
            assert!(t.contains("deepest ocean"));
        }
    }
}

#[tokio::test]
#[ignore]
async fn related_and_explore() {
    let (y, _d) = ytm();
    let rel = y.related(WEIRD_FISHES).await.unwrap();
    assert!(!rel.is_empty());
    let e = y.explore().await.unwrap();
    eprintln!(
        "explore: charts {:?}, {} new albums, {} new videos, {} moods, {} genres",
        e.charts.iter().map(|s| (&s.title, s.items.len())).collect::<Vec<_>>(),
        e.new_albums.len(),
        e.new_videos.len(),
        e.moods.len(),
        e.genres.len()
    );
    assert!(e.charts.len() >= 3);
    assert!(!e.new_albums.is_empty());
    assert!(!e.moods.is_empty() || !e.genres.is_empty());
    let m = e.moods.first().or(e.genres.first()).unwrap();
    let shelves = y.mood(&m.id).await.unwrap();
    assert!(!shelves.is_empty());
}

#[tokio::test]
#[ignore]
async fn signed_out_behaviour() {
    let (y, _d) = ytm();
    assert!(!y.is_signed_in().await);
    assert!(y.account().await.is_none());
    // Cookies that aren't signed in are refused and not stored.
    let e = y.set_cookie_header("SAPISID=bogus; SID=bogus").await.unwrap_err();
    eprintln!("{e}");
    assert!(!y.is_signed_in().await);
    assert!(!y.data_dir().join("ytm-cookies.txt").exists());
}

#[tokio::test]
#[ignore]
async fn every_search_filter() {
    let (y, _d) = ytm();
    for kind in [
        SearchKind::Tracks,
        SearchKind::Videos,
        SearchKind::Albums,
        SearchKind::Artists,
        SearchKind::Playlists,
        SearchKind::CommunityPlaylists,
    ] {
        let items = y.search_filtered("radiohead", kind).await.unwrap();
        let ok = items.iter().filter(|i| match kind {
            SearchKind::Tracks => matches!(i, Item::Track(t) if t.kind == TrackKind::Song),
            SearchKind::Videos => matches!(i, Item::Track(t) if t.kind == TrackKind::Video),
            SearchKind::Albums => matches!(i, Item::Album(_)),
            SearchKind::Artists => matches!(i, Item::Artist(_)),
            SearchKind::Playlists | SearchKind::CommunityPlaylists => {
                matches!(i, Item::Playlist(_))
            }
        });
        let n = ok.count();
        eprintln!("{kind:?}: {n}/{}", items.len());
        // Few artists match "radiohead", and some visitor ids get only 2 featured playlists
        // (an A/B test on YouTube's side).
        assert!(n >= 2 && n == items.len(), "{kind:?}: {items:#?}");
    }
}
