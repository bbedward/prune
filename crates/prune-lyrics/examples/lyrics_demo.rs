//! The lyrics view on a fake clock, with real word-synced lyrics (LyricsPlus' "Get Lucky",
//! fetched once into `examples/fixtures`), a made-up duet with backing vocals, and every state.
//!
//! ```sh
//! cargo run -p prune-lyrics --features ui --example lyrics_demo
//! cargo run -p prune-lyrics --features ui --example lyrics_demo -- --fetch "Radiohead" "Weird Fishes/Arpeggi"
//! lyrics_demo --list-scenes
//! lyrics_demo --snap verse.png --scene verse --at 1.2 --size 560x720
//! ```
//!
//! Space plays and pauses, ←/→ seek five seconds, a click on a line seeks to it.

use std::sync::{Arc, Mutex};

use prune_core::PositionClock;
use prune_lyrics::ui::{Accents, LyricsStatus, LyricsView, LyricsViewOptions, LyricsViewState, Palette};
use prune_lyrics::{Attribution, Choice, LyricsResult, Problem, Provider, Request, Sync};
use rune::{AppSpec, Color, Cx, El, Key, KeyEvent, TextStyle, Tx, col, el, row, text};
use rune_kit::Kit;

const GET_LUCKY: &str = include_str!("fixtures/get-lucky.json");
const WEIRD_FISHES: &str = include_str!("fixtures/weird-fishes.json");

/// A made-up duet: two singers on either side, a group line, and backing vocals under the lead.
const DUET_TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head><metadata>
<ttm:agent xml:id="v1" type="person"><ttm:name type="full">Ada</ttm:name></ttm:agent>
<ttm:agent xml:id="v2" type="person"><ttm:name type="full">Ben</ttm:name></ttm:agent>
<ttm:agent xml:id="v3" type="group"><ttm:name type="full">Both</ttm:name></ttm:agent>
</metadata></head><body dur="40"><div>
<p begin="2" end="5" ttm:agent="v1"><span begin="2" end="2.6">Under </span><span begin="2.6" end="3.1">the </span><span begin="3.1" end="3.9">city </span><span begin="3.9" end="5">lights</span><span ttm:role="x-bg"><span begin="3.6" end="4.3">(lights, </span><span begin="4.3" end="5.2">lights)</span></span></p>
<p begin="5.6" end="8.4" ttm:agent="v2"><span begin="5.6" end="6.1">I </span><span begin="6.1" end="6.6">hear </span><span begin="6.6" end="7.2">you </span><span begin="7.2" end="8.4">calling</span></p>
<p begin="8.8" end="11.6" ttm:agent="v1"><span begin="8.8" end="9.4">Every </span><span begin="9.4" end="10.1">road </span><span begin="10.1" end="10.6">leads </span><span begin="10.6" end="11.6">home</span><span ttm:role="x-bg"><span begin="10.8" end="11.8">(home)</span></span></p>
<p begin="12" end="15" ttm:agent="v2"><span begin="12" end="12.6">So </span><span begin="12.6" end="13.2">sing </span><span begin="13.2" end="13.7">it </span><span begin="13.7" end="15">back</span></p>
<p begin="15.4" end="19" ttm:agent="v3"><span begin="15.4" end="16">All </span><span begin="16" end="16.5">the </span><span begin="16.5" end="17.2">way </span><span begin="17.2" end="19">home</span></p>
<p begin="19.4" end="22" ttm:agent="v1"><span begin="19.4" end="20">We </span><span begin="20" end="20.6">were </span><span begin="20.6" end="21.2">never </span><span begin="21.2" end="22">alone</span></p>
<p begin="22.4" end="25" ttm:agent="v2"><span begin="22.4" end="23">Never </span><span begin="23" end="25">alone</span></p>
</div></body></tt>"#;

const PLAIN: &str = "Plain lyrics have no timing\nso the view shows them whole\nin the line colour, centred,\nwith \"Unsynced\" above\n\nand no fades at the edges";

struct Demo {
    lyrics: LyricsViewState,
    title: String,
    artist: String,
    duration: f64,
    /// Song position at `base_clock` on the window's clock, and whether it moves.
    base_position: f64,
    base_clock: f64,
    playing: bool,
    /// The window clock of the last poll.
    now: f64,
    cover: [Color; 2],
    fetched: Arc<Mutex<Option<Result<LyricsResult, String>>>>,
    get_lucky: LyricsResult,
}

impl Demo {
    fn position(&self, clock: f64) -> f64 {
        let p = if self.playing { self.base_position + (clock - self.base_clock) } else { self.base_position };
        p.clamp(0.0, self.duration.max(1.0))
    }

    fn seek(&mut self, to: f64) {
        self.base_position = to.clamp(0.0, self.duration);
        self.base_clock = self.now;
    }

    fn toggle(&mut self) {
        self.base_position = self.position(self.now);
        self.base_clock = self.now;
        self.playing = !self.playing;
    }

    fn load(&mut self, title: &str, artist: &str, duration: f64, result: Result<&LyricsResult, String>, start: f64) {
        self.title = title.into();
        self.artist = artist.into();
        self.duration = duration;
        self.lyrics.set_track(format!("{artist}\n{title}"), duration);
        self.lyrics.set_result(result);
        self.base_position = start;
        self.base_clock = self.now;
    }

    fn clock(&self) -> PositionClock {
        PositionClock::new(self.position(self.now), if self.playing { 1.0 } else { 0.0 })
    }
}

fn parse(json: &str) -> LyricsResult {
    serde_json::from_str(json).expect("fixture")
}

/// A two-tone cover, as album art would come in: RGBA8.
fn cover_pixels(a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let t = ((x + y) as f32 / 126.0).clamp(0.0, 1.0);
            let c = if (x / 8 + y / 8) % 5 == 0 { b } else { a };
            let shade = 0.7 + 0.3 * (1.0 - t);
            rgba.extend_from_slice(&[
                (c[0] as f32 * shade) as u8,
                (c[1] as f32 * shade) as u8,
                (c[2] as f32 * shade) as u8,
                255,
            ]);
        }
    }
    rgba
}

fn srgb(c: [u8; 3]) -> Color {
    rune::color::hex(&format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])).unwrap_or(Color::BLACK)
}

fn set_cover(s: &mut Demo, a: [u8; 3], b: [u8; 3]) {
    let palette = s.lyrics.options().palette;
    s.lyrics.set_accents(Accents::from_art(&palette, &cover_pixels(a, b), 64, 64));
    s.cover = [srgb(a), srgb(b)];
}

fn init() -> Demo {
    let get_lucky = parse(GET_LUCKY);
    let mut s = Demo {
        lyrics: LyricsViewState::new(LyricsViewOptions { palette: Palette::dark(), ..Default::default() }),
        title: String::new(),
        artist: String::new(),
        duration: 0.0,
        base_position: 0.0,
        base_clock: 0.0,
        playing: true,
        now: 0.0,
        cover: [Color::BLACK; 2],
        fetched: Arc::new(Mutex::new(None)),
        get_lucky: get_lucky.clone(),
    };
    // Random Access Memories' gold on black.
    set_cover(&mut s, [214, 170, 82], [40, 34, 30]);
    s.load("Get Lucky", "Daft Punk", 369.0, Ok(&get_lucky), 28.5);
    s
}

fn fake_choices() -> Vec<Choice> {
    let c = |source: Provider, name: &str, sync: Sync, problem: Option<Problem>| Choice {
        source,
        attribution: Attribution { name: name.into(), ..Default::default() },
        sync,
        instrumental: false,
        problem,
    };
    vec![
        c(Provider::LYRICS_PLUS, "LyricsPlus", Sync::Word, None),
        c(Provider::KUGOU, "KuGou", Sync::Word, Some(Problem::Length)),
        c(Provider::LRCLIB, "LRCLIB", Sync::Line, None),
        c(Provider::YOUTUBE_MUSIC, "YouTube Music", Sync::Line, None),
    ]
}

/// Get Lucky as another source would have it: line synced (LRCLIB, YouTube Music).
fn line_synced(mut result: LyricsResult, source: Provider, name: &str) -> LyricsResult {
    for line in &mut result.lyrics.synced {
        line.words.clear();
    }
    result.source = source;
    result.attribution = Attribution { name: name.into(), ..Default::default() };
    result
}

fn view(s: &Demo, cx: &mut Cx<Demo>) -> El {
    let dark = true;
    let _ = cx;
    let k = Kit::from_palette(rune_kit::PaletteSeed {
        bg: rune::oklch(0.16, 0.006, 300.0),
        fg: rune::oklch(0.96, 0.004, 300.0),
        accent: rune::oklch(0.68, 0.16, 318.0),
    });
    let p = s.lyrics.options().palette;
    let mut layer = Vec::new();
    let lyrics = LyricsView::new(|s: &mut Demo| &mut s.lyrics)
        .on_seek(|s: &mut Demo, secs, _: &mut Tx| s.seek(secs))
        .on_retry(|s: &mut Demo, _: &mut Tx| {
            let r = s.get_lucky.clone();
            s.lyrics.set_result(Ok(&r));
        })
        .on_sources(
            |s: &mut Demo, _: &mut Tx| s.lyrics.set_choices(Some(fake_choices()), None),
            |s: &mut Demo, source: Provider, _: &mut Tx| {
                let lucky = s.get_lucky.clone();
                let result = match source.as_str() {
                    "lrclib" => line_synced(lucky, Provider::LRCLIB, "LRCLIB"),
                    "youtubemusic" => line_synced(lucky, Provider::YOUTUBE_MUSIC, "YouTube Music"),
                    _ => lucky,
                };
                let at = s.position(s.now);
                s.lyrics.set_track(format!("{source}"), s.duration);
                s.lyrics.set_result(Ok(&result));
                s.lyrics.set_choices(Some(fake_choices()), Some(source));
                s.seek(at);
            },
        )
        .build(&s.lyrics, &k, &mut layer);

    let position = s.position(s.now);
    let fmt = |t: f64| format!("{}:{:02}", (t / 60.0) as u32, (t % 60.0) as u32);
    let cover = el()
        .size(56.0, 56.0)
        .radius(10.0)
        .linear_gradient(std::f32::consts::FRAC_PI_4 * 3.0, [(0.0, s.cover[0]), (1.0, s.cover[1])]);
    let progress = if s.duration > 0.0 { (position / s.duration) as f32 } else { 0.0 };
    let bar = el()
        .key("bar")
        .w_full()
        .h(4.0)
        .radius(2.0)
        .fill(p.outline.alpha(0.3))
        .child(el().h(4.0).w_frac(progress).radius(2.0).fill(s.lyrics.accents().lead()));
    let header = row().gap(14.0).items_center().child(cover).child(
        col()
            .grow(1.0)
            .gap(4.0)
            .child(text(s.title.clone()).font(TextStyle::new(17.0, 650.0)).color(p.on_surface))
            .child(
                text(format!(
                    "{}  ·  {} / {}{}",
                    s.artist,
                    fmt(position),
                    fmt(s.duration),
                    if s.playing { "" } else { "  ·  paused" }
                ))
                .font(TextStyle::new(13.0, 400.0))
                .color(p.on_surface_variant),
            )
            .child(bar),
    );
    let body = col()
        .w_full()
        .h_full()
        .fill(if dark { rune::color::hex("#141218").unwrap_or(Color::BLACK) } else { Color::WHITE })
        .padding(16.0)
        .gap(14.0)
        .child(header)
        .child(el().w_full().grow(1.0).min_h(0.0).child(lyrics));
    rune_kit::root(body, layer)
}

fn poll(s: &mut Demo, clock: f64, tx: &mut Tx) -> bool {
    s.now = clock;
    let mut changed = false;
    if let Some(result) = s.fetched.lock().ok().and_then(|mut f| f.take()) {
        let (title, artist, duration) = (s.title.clone(), s.artist.clone(), s.duration);
        match &result {
            Ok(r) => s.load(&title, &artist, duration, Ok(r), 0.0),
            Err(e) => s.load(&title, &artist, duration, Err(e.clone()), 0.0),
        }
        changed = true;
    }
    if s.playing && s.position(clock) >= s.duration {
        s.playing = false;
        s.base_position = s.duration;
    }
    // The header's time ticks once a second; the lyrics move on their own.
    let second = s.position(clock).floor();
    if s.playing {
        tx.wake_at(clock + (second + 1.0 - s.position(clock)).max(0.01));
    }
    let header_tick = SECOND.with(|last| last.replace(second) != second);
    let clock_now = s.clock();
    changed |= s.lyrics.poll(&clock_now, tx);
    changed || header_tick
}

thread_local! { static SECOND: std::cell::Cell<f64> = const { std::cell::Cell::new(-1.0) }; }

fn on_key(s: &mut Demo, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match &ev.key {
        Key::Text(t) if t.as_str() == " " => s.toggle(),
        Key::Left => {
            let at = s.position(s.now) - 5.0;
            s.seek(at)
        }
        Key::Right => {
            let at = s.position(s.now) + 5.0;
            s.seek(at)
        }
        _ => return false,
    }
    tx.animated();
    true
}

fn setup(s: &mut Demo, wake: rune::Waker) {
    let args = rune::extra_args();
    let Some(i) = args.iter().position(|a| a == "--fetch") else { return };
    let (Some(artist), Some(title)) = (args.get(i + 1).cloned(), args.get(i + 2).cloned()) else { return };
    s.title = title.clone();
    s.artist = artist.clone();
    s.duration = 360.0;
    s.lyrics.set_track(format!("{artist}\n{title}"), 360.0);
    s.lyrics.set_loading();
    s.base_position = 0.0;
    s.playing = true;
    let slot = s.fetched.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio");
        let client = prune_lyrics::Client::new(prune_lyrics::Options::default());
        let req = Request::new(artist, title);
        let result = runtime.block_on(client.lookup(&req)).map_err(|e| e.to_string());
        *slot.lock().unwrap() = Some(result);
        wake();
    });
}

fn lyrics_with(f: impl FnOnce(&mut prune_lyrics::Lyrics)) -> prune_lyrics::Lyrics {
    let mut lyrics = prune_lyrics::Lyrics::default();
    f(&mut lyrics);
    lyrics
}

fn scene_duet(s: &mut Demo) {
    let lyrics = prune_lyrics::parse_ttml(DUET_TTML.as_bytes()).expect("duet");
    let result = LyricsResult {
        found: true,
        source: Provider::BETTER_LYRICS,
        attribution: Attribution {
            name: "Better Lyrics".into(),
            url: "https://betterlyrics.org".into(),
            ..Default::default()
        },
        lyrics,
        ..Default::default()
    };
    set_cover(s, [70, 110, 220], [235, 120, 60]);
    s.load("City Lights", "Ada & Ben", 40.0, Ok(&result), 1.5);
}

fn main() {
    rune::run(AppSpec::<Demo> {
        scenes: &[
            // Get Lucky, 28.5 s in: the intro break before the first line.
            ("intro", |_| {}),
            ("verse", |s| s.seek(31.0)),
            ("chorus", |s| s.seek(66.0)),
            ("paused", |s| {
                s.seek(33.0);
                s.playing = false;
            }),
            ("line-synced", |s| {
                let r = line_synced(s.get_lucky.clone(), Provider::LRCLIB, "LRCLIB");
                s.load("Get Lucky", "Daft Punk", 369.0, Ok(&r), 66.0);
            }),
            ("duet", scene_duet),
            ("weird-fishes", |s| {
                set_cover(s, [40, 120, 160], [210, 90, 40]);
                let r = parse(WEIRD_FISHES);
                s.load("Weird Fishes/Arpeggi", "Radiohead", 318.0, Ok(&r), 18.0);
            }),
            ("plain", |s| {
                let r = LyricsResult {
                    found: true,
                    source: Provider::LRCLIB,
                    attribution: Attribution {
                        name: "LRCLIB".into(),
                        url: "https://lrclib.net".into(),
                        ..Default::default()
                    },
                    lyrics: lyrics_with(|l| l.plain = PLAIN.into()),
                    ..Default::default()
                };
                s.load("Unsynced Song", "Somebody", 200.0, Ok(&r), 10.0);
            }),
            ("none", |s| {
                let r = LyricsResult::default();
                s.load("Nothing Here", "Nobody", 200.0, Ok(&r), 10.0);
            }),
            ("instrumental", |s| {
                let r =
                    LyricsResult { found: true, lyrics: lyrics_with(|l| l.instrumental = true), ..Default::default() };
                s.load("Aerodynamic", "Daft Punk", 212.0, Ok(&r), 10.0);
            }),
            ("error", |s| s.load("Get Lucky", "Daft Punk", 369.0, Err("HTTP 503".into()), 10.0)),
            ("loading", |s| {
                s.lyrics.set_track("loading", 369.0);
                s.lyrics.set_loading();
            }),
            ("menu", |s| {
                s.seek(70.0);
                s.lyrics.set_menu_open(true);
                s.lyrics.set_choices(Some(fake_choices()), None);
            }),
        ],
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Lyrics", (560.0, 720.0), init, view)
    });
    let _ = LyricsStatus::Idle;
}
