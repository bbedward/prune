//! Parser tests against trimmed responses captured from music.youtube.com (2026-12-11).

use prune_core::{Item, LikeStatus, Lyrics, TrackKind};
use prune_ytm::parse::pages;
use serde_json::Value;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

#[test]
fn home_first_page() {
    let feed = pages::feed(&fixture("home.json"));
    // The tastebuilder section is skipped.
    assert_eq!(feed.shelves.len(), 2);
    assert_eq!(feed.shelves[0].title, "Celebrating Hanukkah");
    assert_eq!(feed.shelves[1].title, "Today's biggest hits");
    assert!(
        feed.continuation
            .as_deref()
            .is_some_and(|c| c.starts_with("4qmF"))
    );

    let Item::Playlist(p) = &feed.shelves[0].items[0] else {
        panic!("{:?}", feed.shelves[0].items[0])
    };
    assert_eq!(p.id, "RDCLAK5uy_lDcIbVKuJ8skb2ShoPPHFmX5BLJCaBCOc");
    assert_eq!(p.name, "Jewish Music Classics");
    assert!(p.author.as_deref().unwrap().starts_with("Topol"));
    assert!(p.thumbnails.iter().any(|t| t.width == 544));

    let Item::Album(a) = &feed.shelves[0].items[3] else {
        panic!("{:?}", feed.shelves[0].items[3])
    };
    assert_eq!(a.id, "MPREb_oqmkEJl7Fw3");
    assert_eq!(a.kind, "Album");
    assert_eq!(a.artists[0].name, "Maccabeats");
    assert_eq!(a.artists[0].id.as_deref(), Some("UCEg5tmfi6WmJZRnezYLVHSg"));
}

#[test]
fn home_continuation_rows() {
    let feed = pages::feed(&fixture("home_continuation.json"));
    assert_eq!(feed.shelves[0].title, "Song mixes");
    assert!(feed.continuation.is_some());
    let Item::Track(t) = &feed.shelves[0].items[0] else {
        panic!()
    };
    assert_eq!(&*t.id, "fRyhqobl0sk");
    assert_eq!(t.title, "All I Want for Christmas Is You");
    assert_eq!(t.artists[0].name, "Mariah Carey");
    assert_eq!(t.artists[0].id.as_deref(), Some("UCKRnq8aBOCanYlffje7HyvA"));
    assert_eq!(
        t.album.as_ref().map(|a| a.id.as_str()),
        Some("MPREb_JCxqCCAndci")
    );
    assert_eq!(t.view_count, Some(2_500_000_000));
    assert_eq!(t.kind, TrackKind::Song);
    let Item::Playlist(p) = &feed.shelves[1].items[0] else {
        panic!()
    };
    assert_eq!(p.name, "Mellow Pop Classics");
}

#[test]
fn next_single_track() {
    let p = pages::next(&fixture("next.json"));
    assert_eq!(p.tracks.len(), 1);
    let t = &p.tracks[0];
    assert_eq!(&*t.id, "LUjGtyYEi90");
    assert_eq!(t.title, "Weird Fishes / Arpeggi");
    assert_eq!(t.artists[0].id.as_deref(), Some("UCr_iyUANcn9OX_yy9piYoLw"));
    assert_eq!(t.album.as_ref().unwrap().id, "MPREb_R6C9lU4QEg2");
    assert_eq!(t.duration, Some(319.0));
    assert_eq!(t.kind, TrackKind::Song);
    assert!(!t.explicit);
    assert_eq!(p.like, LikeStatus::Indifferent);
    assert_eq!(p.lyrics_id.as_deref(), Some("MPLYt_R6C9lU4QEg2-4"));
    assert_eq!(p.related_id.as_deref(), Some("MPTRt_R6C9lU4QEg2-4"));
    let (automix, params) = p.automix.unwrap();
    assert_eq!(automix, "RDAMVMLUjGtyYEi90");
    assert!(params.is_some());
    assert!(p.continuation.is_none());
}

#[test]
fn next_radio_queue() {
    let p = pages::next(&fixture("next_radio.json"));
    assert_eq!(p.tracks.len(), 6);
    assert_eq!(&*p.tracks[0].id, "LUjGtyYEi90");
    assert_eq!(p.playlist_id.as_deref(), Some("RDAMVMLUjGtyYEi90"));
    assert!(p.continuation.is_some());
    for t in &p.tracks {
        assert!(!t.artists.is_empty(), "{t:?}");
        assert!(t.duration.is_some(), "{t:?}");
        assert!(!t.thumbnails.is_empty());
    }
}

#[test]
fn timed_lyrics() {
    let Some(Lyrics::Synced(lines)) = pages::lyrics(&fixture("lyrics_timed.json")) else {
        panic!()
    };
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[1].text, "In the deepest ocean");
    assert!((lines[1].start - 57.69).abs() < 1e-9);
}

#[test]
fn plain_lyrics() {
    let v = fixture("lyrics_plain.json");
    let Some(Lyrics::Plain(text)) = pages::lyrics(&v) else {
        panic!()
    };
    assert!(text.starts_with("In the deepest ocean\nThe bottom of the sea"));
    assert!(!text.contains('\r'));
    assert!(pages::lyrics_source(&v).is_some_and(|s| s.contains("Source")));
}

#[test]
fn account_menu() {
    let a = pages::account(&fixture("account_menu_signed_in.json")).unwrap();
    assert_eq!(a.name, "Test User");
    assert_eq!(a.handle.as_deref(), Some("@testuser"));
    assert!(a.avatar_url.unwrap().contains("s88"));
    assert!(pages::account(&fixture("account_menu_signed_out.json")).is_none());
}

#[test]
fn playlist_set_video_ids() {
    let (pairs, token) = pages::set_video_ids(&fixture("playlist_page.json"));
    assert_eq!(pairs.len(), 4);
    assert_eq!(
        pairs[0],
        ("oIv_Y2RPQ_A".to_owned(), "56B44F6D10557CC6".to_owned())
    );
    // The page's only continuation is for the related-playlists section, not the list.
    assert!(token.is_none());
}

#[test]
fn write_status() {
    assert!(pages::write_ok(&serde_json::json!({"status": "STATUS_SUCCEEDED"})).is_ok());
    assert!(pages::write_ok(&serde_json::json!({"status": "STATUS_FAILED"})).is_err());
    assert!(pages::write_ok(&serde_json::json!({"actions": []})).is_ok());
    assert_eq!(
        pages::created_playlist_id(&serde_json::json!({"playlistId": "PLnew"})).as_deref(),
        Some("PLnew")
    );
}

#[test]
fn charts_page() {
    let feed = pages::feed(&fixture("charts.json"));
    let titles: Vec<&str> = feed.shelves.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Video charts",
            "Genres",
            "Top albums",
            "Top artists",
            "Weekly top podcast shows"
        ]
    );
    let Item::Playlist(p) = &feed.shelves[0].items[0] else {
        panic!()
    };
    assert_eq!(p.id, "PL4fGSI1pDJn4yCNzulPkUbxgr4pl0gmI-");
    assert_eq!(p.author.as_deref(), Some("YouTube Charts"));
    let Item::Album(a) = &feed.shelves[2].items[0] else {
        panic!()
    };
    assert_eq!(a.id, "MPREb_QyFghw1wUbX");
    assert_eq!(a.year, Some(2026));
    assert_eq!(a.artists[0].name, "Anuel AA");
    let Item::Artist(r) = &feed.shelves[3].items[0] else {
        panic!()
    };
    assert_eq!(r.name, "YoungBoy Never Broke Again");
    assert_eq!(r.subscribers.as_deref(), Some("15.9M subscribers"));
    let Item::Playlist(pod) = &feed.shelves[4].items[0] else {
        panic!()
    };
    assert_eq!(pod.id, "PLzJVLNWKVr6ksDjycE7NpSptOlcaEP-jQ");
}
