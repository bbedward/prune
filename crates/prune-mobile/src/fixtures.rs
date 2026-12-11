//! Writes what the core sends the apps, and the player commands they send it, as JSON files in
//! `packages/apple/Tests/ModelTests/Fixtures`. The iOS app's tests decode them with its own
//! models, so the two sides can't drift apart unnoticed.

use crate::api::{Envelope, Event, State};
use crate::run::{library, lyrics_failure, saved_settings};
use prune_core::{
    Album, AlbumRef, AlbumSummary, Artist, ArtistRef, ArtistSummary, Command, Item, LikeStatus, PlaybackStatus,
    Playlist, PlaylistSummary, QueueSource, RepeatMode, Shelf, Thumbnail, Track, TrackKind,
};
use prune_ytm::{Account, Explore, Feed, Mood, SearchResults};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head><metadata>
<ttm:agent xml:id="v1" type="person"><ttm:name type="full">Lead</ttm:name></ttm:agent>
<ttm:agent xml:id="v2" type="person"><ttm:name type="full">Duet</ttm:name></ttm:agent>
</metadata></head><body><div>
<p begin="1.5" end="4.25" ttm:agent="v1"><span begin="1.5" end="2">Every</span> <span begin="2" end="2.75">word</span> <span begin="2.75" end="4.25">fills</span><span ttm:role="x-bg"><span begin="3" end="4">(fills)</span></span></p>
<p begin="5" end="8" ttm:agent="v2"><span begin="5" end="6">The</span> <span begin="6" end="8">answer</span></p>
</div></body></tt>"#;

const LRC: &str = "[00:01.50]A line\n[00:04.00]Another line\n";

fn thumbnails() -> Vec<Thumbnail> {
    vec![
        Thumbnail { url: "https://lh3.googleusercontent.com/art=w60-h60-l90-rj".into(), width: 60, height: 60 },
        Thumbnail { url: "https://lh3.googleusercontent.com/art=w544-h544-l90-rj".into(), width: 544, height: 544 },
    ]
}

fn track(id: &str, title: &str) -> Track {
    Track {
        id: id.into(),
        title: title.into(),
        artists: vec![
            ArtistRef { id: Some("UCartist".into()), name: "An Artist".into() },
            ArtistRef { id: None, name: "A Guest".into() },
        ],
        album: Some(AlbumRef { id: "MPREb_album".into(), name: "An Album".into() }),
        duration: Some(215.5),
        thumbnails: thumbnails(),
        kind: TrackKind::Song,
        explicit: true,
        like: LikeStatus::Like,
        view_count: Some(1234567),
        loudness_db: Some(-6.5),
    }
}

/// A track with every optional field missing, as search results often are.
fn bare_track() -> Track {
    let mut t = Track::new("bareVideo01", "A video");
    t.kind = TrackKind::Video;
    t
}

fn album_summary() -> AlbumSummary {
    AlbumSummary {
        id: "MPREb_album".into(),
        name: "An Album".into(),
        artists: vec![ArtistRef { id: Some("UCartist".into()), name: "An Artist".into() }],
        year: Some(2024),
        thumbnails: thumbnails(),
        kind: "Album".into(),
    }
}

fn artist_summary() -> ArtistSummary {
    ArtistSummary {
        id: "UCartist".into(),
        name: "An Artist".into(),
        thumbnails: thumbnails(),
        subscribers: Some("1.2M".into()),
    }
}

fn playlist_summary() -> PlaylistSummary {
    PlaylistSummary {
        id: "VLPLlist".into(),
        name: "A Playlist".into(),
        author: Some("Someone".into()),
        track_count: Some(42),
        thumbnails: thumbnails(),
    }
}

fn reply(value: impl Serialize) -> Event {
    Event::Reply { id: 7, ok: true, value: serde_json::to_value(value).unwrap(), error: None }
}

fn events() -> Vec<(&'static str, Event)> {
    let playing = Arc::new(track("dQw4w9WgXcQ", "A Song"));
    let state = State {
        status: PlaybackStatus::Playing,
        track: Some(playing.clone()),
        position: 12.25,
        rate: 1.0,
        sampled_at_ms: 1_765_000_000_000,
        duration: Some(215.5),
        volume: 0.75,
        muted: false,
        shuffle: true,
        repeat: RepeatMode::All,
        buffering: false,
        queue: Arc::new(vec![playing.clone(), Arc::new(bare_track())]),
        queue_index: Some(0),
        can_next: true,
        can_previous: false,
        error: None,
        art_url: playing.art_url(544),
    };
    let stopped = State {
        status: PlaybackStatus::Stopped,
        track: None,
        position: 0.0,
        rate: 0.0,
        sampled_at_ms: 1_765_000_000_000,
        duration: None,
        volume: 1.0,
        muted: true,
        shuffle: false,
        repeat: RepeatMode::None,
        buffering: false,
        queue: Arc::new(Vec::new()),
        queue_index: None,
        can_next: false,
        can_previous: false,
        error: Some("Couldn't play".into()),
        art_url: None,
    };
    let lyrics = |lyrics: prune_lyrics::Lyrics, source: &str| {
        let result = prune_lyrics::LyricsResult {
            found: true,
            source: source.into(),
            attribution: prune_lyrics::Attribution {
                name: "A provider".into(),
                url: "https://example.com".into(),
                ..Default::default()
            },
            lyrics,
            ..Default::default()
        };
        Event::Lyrics { video_id: "dQw4w9WgXcQ".into(), result: serde_json::to_value(&result).unwrap() }
    };
    let mut plain = prune_lyrics::Lyrics::default();
    plain.plain = "Just words\nNo timing".into();
    let home = Feed {
        shelves: vec![Shelf {
            title: "Listen again".into(),
            items: vec![
                Item::Track(track("dQw4w9WgXcQ", "A Song")),
                Item::Track(bare_track()),
                Item::Album(album_summary()),
                Item::Artist(artist_summary()),
                Item::Playlist(playlist_summary()),
            ],
        }],
        continuation: Some("next".into()),
    };
    let explore = Explore {
        charts: vec![Shelf { title: "Top songs".into(), items: vec![Item::Track(track("chart000001", "Charting"))] }],
        new_albums: vec![album_summary()],
        new_videos: vec![bare_track()],
        moods: vec![Mood { id: "mood".into(), name: "Chill".into(), color: 0xFF336699 }],
        genres: vec![Mood { id: "genre".into(), name: "Jazz".into(), color: 0xFF996633 }],
    };
    let search = SearchResults {
        top: Some(Item::Artist(artist_summary())),
        tracks: vec![track("dQw4w9WgXcQ", "A Song")],
        videos: vec![bare_track()],
        albums: vec![album_summary()],
        artists: vec![artist_summary()],
        playlists: vec![playlist_summary()],
        corrected_query: Some("a song".into()),
    };
    let album = Album {
        summary: album_summary(),
        description: Some("About the album".into()),
        tracks: vec![track("dQw4w9WgXcQ", "A Song"), track("secondTrack", "Another")],
        playlist_id: Some("OLAK5uy_album".into()),
    };
    let artist = Artist {
        summary: artist_summary(),
        description: None,
        top_tracks: vec![track("dQw4w9WgXcQ", "A Song")],
        albums: vec![album_summary()],
        singles: vec![],
        related: vec![artist_summary()],
        radio_id: Some("RDartist".into()),
        shuffle_id: None,
    };
    let playlist = Playlist {
        summary: playlist_summary(),
        description: None,
        tracks: vec![track("dQw4w9WgXcQ", "A Song"), bare_track()],
        continuation: None,
    };
    let account = Account { name: "Someone".into(), handle: Some("@someone".into()), avatar_url: None };
    vec![
        ("state", Event::State(Box::new(state))),
        ("state_stopped", Event::State(Box::new(stopped))),
        ("seeked", Event::Seeked { position: 42.5 }),
        ("toast", Event::Toast { message: "Added to the queue".into() }),
        ("track_ended", Event::TrackEnded { video_id: "dQw4w9WgXcQ".into() }),
        ("lyrics_words", lyrics(prune_lyrics::parse_ttml(TTML.as_bytes()).unwrap(), "unison")),
        ("lyrics_lines", lyrics(prune_lyrics::parse_lrc(LRC.as_bytes()).unwrap(), "lrclib")),
        ("lyrics_plain", lyrics(plain, "youtubemusic")),
        ("lyrics_missing", Event::Lyrics { video_id: "dQw4w9WgXcQ".into(), result: lyrics_failure("timed out") }),
        ("reply_home", reply(home)),
        ("reply_explore", reply(explore)),
        ("reply_search", reply(search)),
        ("reply_suggestions", reply(vec!["a song", "a song live"])),
        ("reply_album", reply(album)),
        ("reply_artist", reply(artist)),
        ("reply_playlist", reply(playlist)),
        ("reply_account", reply(Some(account))),
        ("reply_account_signed_out", reply(None::<Account>)),
        (
            "reply_library",
            reply(library(
                &[playlist_summary()],
                &[album_summary()],
                &[artist_summary()],
                &[track("dQw4w9WgXcQ", "A Song")],
                &[bare_track()],
            )),
        ),
        ("reply_library_signed_out", reply(json!({ "signed_in": false }))),
        ("reply_settings", reply(saved_settings("high", "bass"))),
        ("reply_mood", reply(vec![Shelf { title: "Chill".into(), items: vec![Item::Playlist(playlist_summary())] }])),
        ("reply_player", reply(Value::Null)),
        ("reply_error", Event::Reply { id: 8, ok: false, value: Value::Null, error: Some("Not found".into()) }),
    ]
}

/// The player commands, in the order `ModelTests.swift` builds them.
fn commands() -> Vec<Command> {
    let t = track("dQw4w9WgXcQ", "A Song");
    vec![
        Command::PlayPause,
        Command::Next,
        Command::Previous,
        Command::Seek(12.5),
        Command::SetVolume(0.5),
        Command::ToggleShuffle,
        Command::CycleRepeat,
        Command::SetRepeat(RepeatMode::One),
        Command::PlayTracks {
            tracks: vec![t.clone(), bare_track()],
            start: 1,
            source: QueueSource::Album("MPREb_album".into()),
        },
        Command::PlayTracks { tracks: vec![t.clone()], start: 0, source: QueueSource::None },
        Command::PlayRadio(t.clone()),
        Command::Enqueue(vec![t.clone()]),
        Command::PlayNext(vec![t]),
        Command::JumpTo(3),
        Command::RemoveFromQueue(1),
        Command::MoveInQueue { from: 2, to: 0 },
        Command::SetLike(LikeStatus::Dislike),
        Command::ToggleLike,
        Command::ToggleDislike,
    ]
}

/// Envelopes as the app sends them, in the order `ModelTests.swift` builds them.
fn envelopes() -> Vec<Value> {
    vec![
        json!({ "id": 1, "command": { "type": "home" } }),
        json!({ "id": 2, "command": { "type": "search", "query": "a song" } }),
        json!({ "id": 3, "command": { "type": "album", "id": "MPREb_album" } }),
        json!({ "id": 4, "command": { "type": "sign_in", "cookie_header": "SID=a; HSID=b" } }),
        json!({ "id": 5, "command": { "type": "set_quality", "quality": "high" } }),
        json!({ "id": 6, "command": { "type": "set_equalizer", "preset": "bass" } }),
        json!({ "id": 7, "command": { "type": "player", "command": { "type": "seek", "value": 12.5 } } }),
        json!({ "id": 8, "command": { "type": "foreground", "foreground": false } }),
        json!({ "id": 9, "command": { "type": "mood", "id": "mood" } }),
        json!({ "id": 10, "command": { "type": "settings" } }),
    ]
}

#[test]
fn writes_the_fixtures() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/apple/Tests/ModelTests/Fixtures");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, event) in events() {
        let json = serde_json::to_string_pretty(&event).unwrap();
        std::fs::write(dir.join(format!("{name}.json")), json + "\n").unwrap();
    }
    let written = serde_json::to_string_pretty(&commands()).unwrap();
    std::fs::write(dir.join("commands.json"), written + "\n").unwrap();
    let envelopes = envelopes();
    for envelope in &envelopes {
        serde_json::from_value::<Envelope>(envelope.clone()).unwrap();
    }
    std::fs::write(dir.join("envelopes.json"), serde_json::to_string_pretty(&envelopes).unwrap() + "\n").unwrap();
    for command in commands() {
        let json = serde_json::to_string(&command).unwrap();
        assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), command);
    }
}
