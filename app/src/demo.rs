//! `--demo`: made-up music and a silent engine that keeps time, so the UI runs (and headless
//! snapshots render) without the network.

use crate::api::{Account, Api, ApiResult, LibraryPage, SearchPage};
use crossbeam_channel::{Receiver, Sender, unbounded};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use prune_core::*;
use prune_player::{Audio, AudioEvent, BoxError, Catalog, LoadId, Playable, Resolve};
use std::sync::Arc;
use std::time::Instant;

const ARTISTS: [&str; 8] = [
    "Juniper Coast",
    "The Quiet Hours",
    "Mara Vey",
    "Low Orchard",
    "Saint Ferro",
    "Pale Atlas",
    "Kite Season",
    "Nora Lune",
];
const WORDS: [&str; 16] = [
    "Paper",
    "Satellites",
    "Golden",
    "Hour",
    "Night",
    "Drive",
    "Velvet",
    "Static",
    "Summer",
    "Ghosts",
    "Neon",
    "Rivers",
    "Slow",
    "Motion",
    "Blue",
    "Hearts",
];

fn track(i: usize) -> Track {
    let mut t = Track::new(format!("demo{i:04}"), format!("{} {}", WORDS[i % 16], WORDS[(i * 7 + 3) % 16]));
    let a = ARTISTS[i % ARTISTS.len()];
    t.artists = vec![ArtistRef { id: Some(format!("artist{}", i % ARTISTS.len())), name: a.into() }];
    t.album = Some(AlbumRef {
        id: format!("album{}", i % 12),
        name: format!("{} {}", WORDS[(i + 5) % 16], WORDS[(i + 9) % 16]),
    });
    t.duration = Some(150.0 + ((i * 37) % 160) as f64);
    t
}

fn album(i: usize) -> AlbumSummary {
    AlbumSummary {
        id: format!("album{i}"),
        name: format!("{} {}", WORDS[(i + 5) % 16], WORDS[(i + 9) % 16]),
        artists: vec![ArtistRef { id: Some(format!("artist{}", i % 8)), name: ARTISTS[i % 8].into() }],
        year: Some(2018 + (i % 8) as u16),
        thumbnails: vec![],
        kind: "Album".into(),
    }
}

fn artist(i: usize) -> ArtistSummary {
    ArtistSummary {
        id: format!("artist{i}"),
        name: ARTISTS[i % 8].into(),
        thumbnails: vec![],
        subscribers: Some(format!("{}.{}M subscribers", 1 + i % 4, i % 9)),
    }
}

pub struct DemoApi;

impl Api for DemoApi {
    fn home(&self) -> BoxFuture<'static, ApiResult<Vec<Shelf>>> {
        async {
            Ok(vec![
                Shelf { title: "Quick picks".into(), items: (0..16).map(|i| Item::Track(track(i))).collect() },
                Shelf { title: "Albums for you".into(), items: (0..10).map(|i| Item::Album(album(i))).collect() },
                Shelf {
                    title: "Artists you might like".into(),
                    items: (0..8).map(|i| Item::Artist(artist(i))).collect(),
                },
                Shelf {
                    title: "Mixed for you".into(),
                    items: (0..8)
                        .map(|i| {
                            Item::Playlist(PlaylistSummary {
                                id: format!("RDmix{i}"),
                                name: format!("My Mix {}", i + 1),
                                author: Some("YouTube Music".into()),
                                track_count: Some(50),
                                thumbnails: vec![],
                            })
                        })
                        .collect(),
                },
            ])
        }
        .boxed()
    }
    fn explore(&self) -> BoxFuture<'static, ApiResult<Vec<Shelf>>> {
        async {
            Ok(vec![Shelf {
                title: "New albums & singles".into(),
                items: (3..13).map(|i| Item::Album(album(i))).collect(),
            }])
        }
        .boxed()
    }
    fn search(&self, q: String) -> BoxFuture<'static, ApiResult<SearchPage>> {
        async move {
            Ok(SearchPage {
                top: Some(Item::Artist(artist(q.len() % 8))),
                shelves: vec![
                    Shelf { title: "Songs".into(), items: (20..28).map(|i| Item::Track(track(i))).collect() },
                    Shelf { title: "Albums".into(), items: (0..6).map(|i| Item::Album(album(i))).collect() },
                ],
            })
        }
        .boxed()
    }
    fn suggestions(&self, q: String) -> BoxFuture<'static, ApiResult<Vec<String>>> {
        async move {
            Ok(ARTISTS.iter().filter(|a| a.to_lowercase().contains(&q.to_lowercase())).map(|a| a.to_string()).collect())
        }
        .boxed()
    }
    fn album(&self, id: String) -> BoxFuture<'static, ApiResult<Album>> {
        async move {
            let n: usize = id.trim_start_matches("album").parse().unwrap_or(0);
            Ok(Album {
                summary: album(n),
                description: None,
                tracks: (0..11).map(|i| track(n * 11 + i)).collect(),
                playlist_id: None,
            })
        }
        .boxed()
    }
    fn artist(&self, id: String) -> BoxFuture<'static, ApiResult<Artist>> {
        async move {
            let n: usize = id.trim_start_matches("artist").parse().unwrap_or(0);
            Ok(Artist {
                summary: artist(n),
                description: Some("A made-up band for Prune's demo mode.".into()),
                top_tracks: (0..8).map(|i| track(n + i * 8)).collect(),
                albums: (0..6).map(album).collect(),
                singles: (6..10).map(album).collect(),
                related: (0..8).filter(|&i| i != n).map(artist).collect(),
                radio_id: None,
                shuffle_id: None,
            })
        }
        .boxed()
    }
    fn playlist(&self, id: String) -> BoxFuture<'static, ApiResult<Playlist>> {
        async move {
            Ok(Playlist {
                summary: PlaylistSummary {
                    id: id.clone(),
                    name: "My Mix".into(),
                    author: Some("YouTube Music".into()),
                    track_count: Some(25),
                    thumbnails: vec![],
                },
                description: None,
                tracks: (40..65).map(track).collect(),
                continuation: None,
            })
        }
        .boxed()
    }
    fn library(&self) -> BoxFuture<'static, ApiResult<LibraryPage>> {
        async { Ok(LibraryPage { liked: (70..82).map(track).collect(), ..Default::default() }) }.boxed()
    }
    fn lyrics(&self, _video_id: String) -> BoxFuture<'static, ApiResult<Option<Lyrics>>> {
        async {
            let lines = [
                "Paper satellites over the bay",
                "We were golden in the slow motion",
                "Hold the static, let it play",
                "Every river finds the ocean",
                "",
                "Neon ghosts on the night drive home",
                "Velvet hours that we never owned",
            ];
            Ok(Some(Lyrics::Synced(
                lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| LyricLine { start: 8.0 + i as f64 * 4.5, text: (*l).into() })
                    .collect(),
            )))
        }
        .boxed()
    }
    fn radio(&self, video_id: String) -> BoxFuture<'static, ApiResult<Vec<Track>>> {
        async move {
            let n = video_id.bytes().map(usize::from).sum::<usize>();
            Ok((0..15).map(|i| track(n + i * 3)).collect())
        }
        .boxed()
    }
    fn account(&self) -> BoxFuture<'static, Option<Account>> {
        async { None }.boxed()
    }
    fn sign_in_cookies(&self, _c: String) -> BoxFuture<'static, ApiResult<Option<Account>>> {
        async { Err("demo mode".to_string()) }.boxed()
    }
    fn sign_in_header(&self, _c: String) -> BoxFuture<'static, ApiResult<Option<Account>>> {
        async { Err("demo mode".to_string()) }.boxed()
    }
    fn sign_out(&self) -> BoxFuture<'static, ApiResult<()>> {
        async { Ok(()) }.boxed()
    }
}

/// The player's catalog, over any `Api`.
pub struct ApiCatalog(pub Arc<dyn Api>);

impl Catalog for ApiCatalog {
    fn radio(&self, seed: Arc<Track>) -> BoxFuture<'static, Result<Vec<Track>, BoxError>> {
        let f = self.0.radio(seed.id.to_string());
        async move { f.await.map_err(|e| e.into()) }.boxed()
    }
    fn rate(&self, _video_id: Arc<str>, _like: LikeStatus) -> BoxFuture<'static, Result<(), BoxError>> {
        async { Ok(()) }.boxed()
    }
}

pub struct DemoResolve;

impl Resolve for DemoResolve {
    fn resolve(&self, video_id: Arc<str>) -> BoxFuture<'static, Result<Playable, BoxError>> {
        async move {
            Ok(Playable {
                url: format!("demo://{video_id}"),
                video_id,
                headers: vec![],
                content_length: None,
                codec: "opus".into(),
                duration: None,
                loudness_db: None,
            })
        }
        .boxed()
    }
    fn prefetch(&self, _: Vec<Arc<str>>) {}
    fn invalidate(&self, _: &str) {}
}

/// Keeps time like a real engine and makes no sound.
pub struct SilentAudio {
    tx: Sender<AudioEvent>,
    rx: Receiver<AudioEvent>,
    next: LoadId,
    current: Option<LoadId>,
    pos: f64,
    anchor: Instant,
    playing: bool,
    rate: f64,
    duration: f64,
}

impl SilentAudio {
    pub fn new() -> Self {
        let (tx, rx) = unbounded();
        Self {
            tx,
            rx,
            next: 0,
            current: None,
            pos: 0.0,
            anchor: Instant::now(),
            playing: false,
            rate: 1.0,
            duration: 0.0,
        }
    }

    fn now(&self) -> f64 {
        self.pos + if self.playing { self.anchor.elapsed().as_secs_f64() * self.rate } else { 0.0 }
    }

    fn settle(&mut self) {
        self.pos = self.now();
        self.anchor = Instant::now();
    }
}

impl Audio for SilentAudio {
    fn load(&mut self, src: Playable, start_at: f64, autoplay: bool) -> LoadId {
        self.next += 1;
        let id = self.next;
        self.current = Some(id);
        self.pos = start_at;
        self.anchor = Instant::now();
        self.playing = autoplay;
        self.duration = src.duration.unwrap_or(150.0 + (src.video_id.len() as f64 * 13.0) % 120.0);
        let _ = self.tx.send(AudioEvent::Ready { id, duration: Some(self.duration) });
        if autoplay {
            let _ = self.tx.send(AudioEvent::Playing);
        }
        id
    }
    fn preload(&mut self, _src: Playable) -> LoadId {
        self.next += 1;
        self.next
    }
    fn play_preloaded(&mut self) {}
    fn play(&mut self) {
        self.settle();
        self.playing = true;
        let _ = self.tx.send(AudioEvent::Playing);
    }
    fn pause(&mut self) {
        self.settle();
        self.playing = false;
        let _ = self.tx.send(AudioEvent::Paused);
    }
    fn stop(&mut self) {
        self.settle();
        self.playing = false;
        self.current = None;
    }
    fn seek(&mut self, seconds: f64) {
        self.pos = seconds;
        self.anchor = Instant::now();
    }
    fn set_gain(&mut self, _gain: f32) {}
    fn set_muted(&mut self, _muted: bool) {}
    fn set_rate(&mut self, rate: f32) {
        self.settle();
        self.rate = f64::from(rate);
    }
    fn clock(&self) -> PositionClock {
        PositionClock::new(self.now(), if self.playing { self.rate } else { 0.0 })
    }
    fn duration(&self) -> Option<f64> {
        Some(self.duration)
    }
    fn events(&self) -> Receiver<AudioEvent> {
        self.rx.clone()
    }
}

/// Word-synced lyrics for any demo track: an intro, then a line every four seconds, its words
/// sung one by one.
pub fn lyrics(duration: f64) -> prune_lyrics::LyricsResult {
    const LINES: [&str; 6] = [
        "Paper satellites over the bay",
        "We were golden in the slow motion",
        "Hold the static, let it play",
        "Every river finds the ocean",
        "Neon ghosts on the night drive home",
        "Velvet hours that we never owned",
    ];
    let mut lyrics = prune_lyrics::Lyrics::default();
    let mut start = 5.5;
    for text in LINES.iter().cycle() {
        if start + 4.0 > duration.max(30.0) {
            break;
        }
        let parts: Vec<&str> = text.split(' ').collect();
        let step = 3.2 / parts.len() as f64;
        let words = parts
            .iter()
            .enumerate()
            .map(|(n, w)| prune_lyrics::Word {
                start: start + n as f64 * step,
                end: start + (n + 1) as f64 * step,
                text: if n + 1 < parts.len() { format!("{w} ") } else { (*w).to_string() },
            })
            .collect();
        lyrics.synced.push(prune_lyrics::Line {
            start,
            end: start + 3.6,
            text: (*text).to_string(),
            words,
            ..Default::default()
        });
        start += 4.0;
    }
    prune_lyrics::LyricsResult {
        found: true,
        source: prune_lyrics::Provider::new("demo"),
        attribution: prune_lyrics::Attribution { name: "Demo".into(), ..Default::default() },
        lyrics,
        ..Default::default()
    }
}
