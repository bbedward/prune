//! Parser tests for browse pages and search, against trimmed responses captured from
//! music.youtube.com (2026-12-11).

use prune_core::{Item, TrackKind};
use prune_ytm::parse::{browse, pages};
use serde_json::Value;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

#[test]
fn album_in_rainbows() {
    let a = browse::album(&fixture("album.json"), "MPREb_R6C9lU4QEg2").unwrap();
    assert_eq!(a.summary.name, "In Rainbows");
    assert_eq!(a.summary.kind, "Album");
    assert_eq!(a.summary.year, Some(2007));
    assert_eq!(a.summary.artists[0].name, "Radiohead");
    assert_eq!(
        a.summary.artists[0].id.as_deref(),
        Some("UCr_iyUANcn9OX_yy9piYoLw")
    );
    assert_eq!(
        a.playlist_id.as_deref(),
        Some("OLAK5uy_m59x-hBFsC789l1_qWwFXwH3gjntwy_CA")
    );
    assert!(
        a.description
            .unwrap()
            .starts_with("In Rainbows is the seventh studio album")
    );
    assert_eq!(a.tracks.len(), 10);
    let t = &a.tracks[3];
    assert_eq!(t.title, "Weird Fishes / Arpeggi");
    assert_eq!(t.duration, Some(319.0));
    assert_eq!(t.artists[0].name, "Radiohead", "album artist fills in");
    assert_eq!(t.album.as_ref().unwrap().id, "MPREb_R6C9lU4QEg2");
    assert!(!t.thumbnails.is_empty(), "album art fills in");
    assert!(a.tracks[0].view_count.is_some());
}

#[test]
fn artist_radiohead() {
    let a = browse::artist(&fixture("artist.json"), "UCr_iyUANcn9OX_yy9piYoLw").unwrap();
    assert_eq!(a.summary.name, "Radiohead");
    assert_eq!(a.summary.subscribers.as_deref(), Some("5.5M subscribers"));
    assert!(
        a.description
            .unwrap()
            .starts_with("Radiohead are an English rock band")
    );
    assert_eq!(
        a.top_tracks
            .iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>(),
        ["Creep", "No Surprises", "Let Down"]
    );
    assert_eq!(a.top_tracks[0].album.as_ref().unwrap().name, "Pablo Honey");
    assert_eq!(a.albums.len(), 3);
    assert_eq!(a.albums[0].name, "KID A MNESIA");
    assert_eq!(a.albums[0].year, Some(2021));
    assert_eq!(
        a.albums[0].artists[0].id.as_deref(),
        Some("UCr_iyUANcn9OX_yy9piYoLw")
    );
    assert_eq!(a.singles.len(), 3);
    assert_eq!(a.singles[0].kind, "Single");
    assert_eq!(
        a.related
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["PJ Harvey", "Thom Yorke", "Joy Division"]
    );
    assert_eq!(a.radio_id.as_deref(), Some("RDEMk8jEIzOyB2trfXZrSEVz_Q"));
    assert!(a.shuffle_id.is_some());
}

#[test]
fn playlist_first_page() {
    let p = browse::playlist(
        &fixture("playlist_long.json"),
        "PLMC9KNkIncKtPzgY-5rmhvj7fax8fdxoj",
    )
    .unwrap();
    assert!(p.summary.name.starts_with("Pop Music Playlist"));
    assert_eq!(p.summary.track_count, Some(200));
    assert!(p.summary.author.is_some());
    assert_eq!(p.tracks.len(), 4);
    assert!(
        p.tracks
            .iter()
            .all(|t| !t.artists.is_empty() && t.duration.is_some())
    );
    assert!(
        p.continuation
            .as_deref()
            .is_some_and(|c| c.starts_with("4qmF"))
    );

    let small = browse::playlist(
        &fixture("playlist_page.json"),
        "RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs",
    )
    .unwrap();
    assert_eq!(small.summary.name, "The Hit List");
    assert_eq!(small.summary.author.as_deref(), Some("YouTube Music"));
    assert_eq!(small.summary.track_count, Some(52));
    let t = &small.tracks[1];
    assert_eq!(t.title, "Solar Eclipse");
    assert_eq!(
        t.artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        ["Drake", "Don Toliver"]
    );
    // No continuation for the list itself (the page's only token is for related playlists).
    assert!(small.continuation.is_none());
}

#[test]
fn playlist_continuation_page() {
    let (items, token) = browse::list(&fixture("playlist_continuation.json"));
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|i| matches!(i, Item::Track(_))));
    assert!(token.is_none());
}

#[test]
fn search_main_page() {
    let p = browse::search(&fixture("search_main.json"));
    let Some(Item::Track(top)) = &p.top else {
        panic!("{:?}", p.top)
    };
    assert_eq!(&*top.id, "LUjGtyYEi90");
    assert_eq!(top.duration, Some(319.0));
    assert_eq!(top.artists[0].name, "Radiohead");
    let kinds = |f: fn(&Item) -> bool| p.items.iter().filter(|i| f(i)).count();
    assert!(kinds(|i| matches!(i, Item::Artist(_))) >= 1);
    assert!(kinds(|i| matches!(i, Item::Album(_))) >= 1);
    assert!(kinds(|i| matches!(i, Item::Track(t) if t.kind == TrackKind::Video)) >= 1);
    let artist = p
        .items
        .iter()
        .find_map(|i| {
            if let Item::Artist(a) = i {
                Some(a)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(artist.id, "UCr_iyUANcn9OX_yy9piYoLw");
}

#[test]
fn search_filtered_tracks() {
    let (items, token) = browse::list(&fixture("search_tracks.json"));
    assert_eq!(items.len(), 4);
    let Item::Track(t) = &items[0] else { panic!() };
    assert_eq!(&*t.id, "LUjGtyYEi90");
    assert_eq!(t.album.as_ref().unwrap().name, "In Rainbows");
    assert_eq!(t.duration, Some(319.0));
    assert_eq!(t.view_count, Some(69_000_000));
    assert!(token.is_some());
}

#[test]
fn search_community_playlists() {
    let (items, _) = browse::list(&fixture("search_community_playlists.json"));
    let Item::Playlist(p) = &items[0] else {
        panic!()
    };
    assert_eq!(p.id, "PLUwsfagaCki8ibIU--3oKGVXqhKhl3_SW");
    assert_eq!(p.author.as_deref(), Some("Ali Aideel Ismail"));
}

#[test]
fn search_suggestions() {
    let s = browse::suggestions(&fixture("suggestions.json"));
    assert_eq!(s[0], "radiohead");
    assert_eq!(s.len(), 6);
}

#[test]
fn moods_and_genres() {
    let (moods, genres) = browse::moods(&fixture("moods.json"));
    assert_eq!(
        moods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["Chill", "Christmas", "Commute", "Energize"]
    );
    assert_eq!(moods[0].id, "ggMPOg1uX1JOQWZFeDByc2Jm");
    assert_eq!(moods[0].color, 4288988671);
    assert_eq!(genres[0].name, "African");
}

#[test]
fn new_releases() {
    let feed = pages::feed(&fixture("new_releases.json"));
    let albums = feed
        .shelves
        .iter()
        .flat_map(|s| &s.items)
        .filter(|i| matches!(i, Item::Album(_)))
        .count();
    let videos = feed
        .shelves
        .iter()
        .flat_map(|s| &s.items)
        .filter(|i| matches!(i, Item::Track(_)))
        .count();
    assert!(albums >= 3, "{feed:?}");
    assert!(videos >= 3);
}
