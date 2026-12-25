# prune-lyrics

Lyrics lookup for a track. Checks for a local `.lyricsfile.yaml` / `.ttml` / `.lrc` first, then a
disk cache, then BetterLyrics / Unison / LyricsPlus / KuGou / LRCLIB / YouTube Music. Returns
word-synced lyrics when a source has them, otherwise line-synced, otherwise plain text.

Ported from dux-go/lyrics, Copyright (c) 2026 Avenge Media LLC, MIT.

## Usage

```rust
use prune_lyrics::{Client, Options, Request};

let client = Client::new(Options {
    cache_dir: Some(prune_core::cache_dir().join("lyrics")),
    user_agent: "Prune/1 (+https://github.com/bbedward/prune)".into(),
    ..Default::default()
});

let result = client.lookup(&Request::new("Daft Punk", "Get Lucky")).await?;
if result.found {
    for line in &result.synced {
        println!("{:>8.2}  {}", line.start, line.text);
    }
}
```

`Client` is an `Arc` inside: clone it freely, but make one and keep it. The rate limiter and the
request coalescing live on it. `lookup` and `choices` need a tokio runtime.

Artist and title are required. The rest of `Request` is optional:

| Field               |                                                                                                                                                         |
| ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `album`, `duration` | Passed to the providers to narrow the match. Duration is rounded to the second.                                                                         |
| `video_id`          | Prune's YouTube video id. The YouTube Music provider asks for this video's lyrics tab directly instead of searching. Not part of the cache key.           |
| `file_url`          | The track's `file://` URL. Turns on the local file lookup below.                                                                                        |
| `providers`         | Priority order. `None` = `default_providers()`: BetterLyrics, Unison, LyricsPlus, KuGou, LRCLIB, YouTubeMusic. `Some(vec![])` = no providers, local files only. |
| `cache_only`        | Never hit the network. Local files and cached results only.                                                                                             |

## Demo

```
cargo run -p prune-lyrics --example lyrics_fetch -- "Daft Punk" "Get Lucky"
```

```
source=lyricsplus cached=false lines=114 voices=2

    31.40s  Like the legend of the Phoenix  [6 words]
    35.93s  All ends with beginnings  [4 words]
    39.98s  What keeps the planet spinnin', uh-uh  [7 words]
```

Flags: `--album`, `--duration SECS`, `--video-id ID`, `--providers a,b`, `--cache DIR`, and
`--json` to print the result JSON.

## Lookup order

**1. A chosen source.** `client.choose(&req, &provider)` makes `lookup` return that source's lyrics
whenever it has them, ahead of local files and the ranking (see "Choices").

**2. Local files.** Only if `file_url` is set. For `file:///music/get-lucky.flac` it tries, in the same folder:

```
/music/get-lucky.lyricsfile.yaml
/music/get-lucky.ttml
/music/get-lucky.lrc
/music/get-lucky.LRC
```

That's the whole search, there is no library scan. A local file beats every provider and needs no
network. Files over 256 KiB are ignored.

**3. Disk cache.** `Options::cache_dir` (`None` = no disk cache, and no choices). One JSON file per
track per provider. Misses are cached too, for 14 days. Not a BetterLyrics 401 though, that only
means their server has not cached the track yet. A line-synced entry older than 14 days is
re-requested from its provider once, and replaced only if word sync came back.
`Options::disable_upgrade` turns that off. `client.prune()` removes entries older than 90 days on
a background thread; it no-ops if it already ran in the last 24 h.

**4. Providers.** All requested at the same time, 12 second timeout. Once any provider has lyrics,
the rest get at most 2 more seconds. The answers are then ranked:

1. lyrics whose reported track length and timeline fit the requested duration (a length more than
   1% / 2 s off, or a line starting more than 3 s past the end, ranks below everything else),
2. timed over untimed,
3. a length the provider reported over an unknown one,
4. with `video_id` set, the timelines within 0.5 s of YouTube Music's (median gap), whose lyrics
   for that video are timed to its audio; others were timed to another master,
5. the timelines that agree best with another provider's (lines aligned by text, median gap,
   in bands of max(0.25 s, 0.1% of the track)),
6. words timed to their ends,
7. provider order.

A synced result whose every stamp is zero counts as a miss. LyricsPlus returns those for some Apple
tracks, and the next provider usually has real timing.

LRCLIB is asked for the track's exact signature first. When that record is plain or missing, the
title is searched and the best record for the same track and artist within 8 seconds of the
duration wins: word sync over line sync over plain, then the closest duration. A `- Topic` suffix
on the artist, YouTube's auto-generated channel naming, is ignored when matching.

A tribute, cover or karaoke recording (its artist, title or album says so) only gets timing from
records under its own artist. The original's words fit it, their timing doesn't.

| Provider       | Format                    | Sync                                  |
| -------------- | ------------------------- | ------------------------------------- |
| `betterlyrics` | TTML                      | word, voices, backing vocals          |
| `unison`       | TTML, LRC or plain        | whatever was submitted                |
| `lyricsplus`   | JSON                      | word, voices, backing vocals          |
| `kugou`        | KRC, LRC if KRC fails     | word, line from the LRC fallback      |
| `lrclib`       | LRC, sometimes Lyricsfile | line, word when there is a Lyricsfile |
| `youtubemusic` | JSON                      | line, plain when a line has no timing |

Each provider gets a burst of 10 requests, then one more every 2 seconds. Over that, a provider
answers `Error::RateLimited`. Identical concurrent lookups share one provider race.

## Result

```rust
pub struct LyricsResult {
    pub found: bool,
    pub source: Provider,       // which provider, or Provider::SIDECAR for a local file
    pub cached: bool,
    pub attribution: Attribution, // name, url, text when the source asks for specific wording, contributor
    pub lyrics: Lyrics,         // also reachable through Deref
}

pub struct Lyrics {
    pub synced: Vec<Line>,      // sorted by start, empty if the source has no timing
    pub plain: String,
    pub instrumental: bool,
    pub voices: BTreeMap<VoiceId, Voice>,
    pub title: String, pub artist: String, pub album: String, pub duration_ms: i64,
    pub source: SourceFormat,
    pub credit: Attribution,
}
```

No lyrics is `found: false`, not an error. Errors are for when every provider failed, the provider
id is unknown, or the 12 seconds ran out with nothing found.

On a `Line`:

- `start`, `end` are `Seconds` (`f64`) from the start of the track. `end` is 0 when unknown.
- `words` is only set for word-synced sources. Concatenating every `Word::text` gives back
  `Line::text` exactly, spaces included.
- `voice` is a key into `Lyrics::voices`, which has the singer's name and whether it's a person or a group.
- `background` is a backing vocal.
- `group` ties together lines that came from one line in the source, e.g. a lead and the backing
  vocal under it. 0 = not grouped.

No returned text can open an html tag, and commas glued to the next word get a space.

## Choices

```rust
let choices = client.choices(&req).await?;   // every source with lyrics: sidecar, then providers in order
client.choose(&req, &Provider::LRCLIB)?;     // lookup prefers LRCLIB for this track from now on
client.chosen(&req);                          // Some(Provider::LRCLIB)
client.choose(&req, &Provider::default())?;  // forget the choice
```

A `Choice` has the source, its attribution, its `sync` (`none`, `line`, `word`), `instrumental`,
and a `problem` (`length` or `overrun`) when the ranking puts it below the sources without one.
`choices` waits for every provider, where `lookup` stops early. Choices are stored under
`cache_dir/choices`, keyed by artist, title, album and duration, and outlive cache format bumps.

## Parsers

Usable without a `Client`:

```rust
prune_lyrics::parse_lrc(data)        // plain, synced, or enhanced (word-synced) LRC
prune_lyrics::parse_ttml(data)
prune_lyrics::parse_lyricsfile(data) // Lyricsfile 1.0 YAML
```

All three are a `prune_lyrics::Parser`: `fn(&[u8]) -> Result<Lyrics, Error>`. They expect hostile
input and cap it at 512 KiB, 2000 lines, 16000 words, returning `Error::TooLarge` beyond that. An
empty document is not an error, check `.is_empty()`.

To write lyrics out again, `lyrics.as_lyricsfile()` encodes any `Lyrics` (from any parser or
provider) as Lyricsfile 1.0 YAML, and hands back the original bytes untouched when the source was
already a Lyricsfile. The format requires `title`/`artist`, so other sources need them set:
parsers fill what their source carries, callers fill the rest. Voices, backing vocals and groups
are dropped, the format has no fields for them.

## Custom providers

A provider is a `Source`: an `Attribution`, a `word_sync` flag and a `fetch: Fetcher`
(`Arc<dyn Fn(Request) -> BoxFuture<'static, Result<Lyrics, Error>> + Send + Sync>`). The built-in
ones are Sources too. `Options::resolve` supplies Sources for ids that are not built in. It runs on
every lookup, so the set can change while the client lives.

```rust
let client = Client::new(Options {
    resolve: Some(Arc::new(|id: &Provider| {
        (id == "plugin_myprovider").then(|| Source {
            attribution: Attribution { name: "My Provider".into(), url: "https://example.com".into(), ..Default::default() },
            word_sync: false,
            fetch: prune_lyrics::command("/usr/lib/myprovider/fetch", Vec::<String>::new()),
        })
    })),
    ..Default::default()
});
```

A custom Source gets the same cache, rate limit and ranking as a built-in one. It only runs when
it is in `providers`; `default_providers()` is built-ins only. A fetch returning empty `Lyrics` is
a miss, cached for 14 days like any other. Errors are not cached (`Error::NotFound`,
`Error::Uncached` and `Error::UntimedSync` count as "no lyrics", not failures).

### Command

`prune_lyrics::command(name, args)` is a `Fetcher` that runs a program per lookup, so a provider
can be written in anything (dux-shell's lyrics plugins work this way). The track comes in on
stdin. `album` and `duration` are left out when unknown:

```json
{ "title": "Get Lucky", "artist": "Daft Punk", "album": "Random Access Memories", "duration": 369 }
```

The answer goes to stdout:

```json
{ "format": "ttml", "lyrics": "<tt xmlns=\"http://www.w3.org/ns/ttml\">...</tt>" }
```

`format` is `lrc`, `ttml` or `lyricsfile`, read with the parsers above. Plain text goes as `lrc`.
`{"instrumental": true}` is an instrumental. No output is no lyrics, a non-zero exit is an error.
stderr is dropped. Output over 512 KiB is `Error::TooLarge`. After 8 seconds, or once the lookup
has a winner (its future is dropped), the command is killed along with its whole process group.

## JSON

`LyricsResult` serializes to the shape the DMS shell reads (`t` = start, `e` = end, `x` = text,
`w` = words; times in seconds; `e`, `w`, `voice`, `background`, `group`, `voices` omitted when
unset). The lyrics' own `credit` is folded into `attribution`. Cache files use the same shape plus
`v`, `fetched`, `source` and `miss`.

```json
{
  "found": true,
  "source": "lyricsplus",
  "cached": false,
  "attribution": { "name": "LyricsPlus", "url": "https://github.com/ibratabian17/lyricsplus" },
  "synced": [
    { "t": 31.4, "e": 35.2, "x": "Like the legend",
      "w": [{ "t": 31.4, "e": 31.9, "x": "Like " }, { "t": 31.9, "e": 32.3, "x": "the " }, { "t": 32.3, "e": 35.2, "x": "legend" }],
      "voice": "v1" },
    { "t": 33.0, "e": 35.0, "x": "ooh", "voice": "v1", "background": true, "group": 4 }
  ],
  "plain": "Like the legend\nooh",
  "instrumental": false,
  "voices": { "v1": { "name": "Lead singer", "type": "person" } }
}
```

## Tests

```
cargo test -p prune-lyrics                                    # unit tests, no network
cargo test -p prune-lyrics --test live -- --ignored --nocapture --test-threads 1
```

The live tests ask each provider on its own for "Daft Punk – Get Lucky" and "Radiohead – Weird
Fishes/Arpeggi" (YouTube Music both by video id and by search) and print what answered.

## Lyrics view (`ui` feature)

`prune_lyrics::ui` is dux's lyrics view (`LyricsOverlay.qml`, `LyricsLine.qml`, `LyricsAccent.qml`)
in Rune. The app owns a `LyricsViewState`, feeds it lyrics, and calls its `poll` every frame:

```rust
use prune_lyrics::ui::{Accents, LyricsView, LyricsViewOptions, LyricsViewState};

// state
let mut lyrics = LyricsViewState::new(LyricsViewOptions::default());
lyrics.set_track(track_key, duration_secs);           // on a track change (status: Loading)
lyrics.set_result(Ok(&result));                       // when Client::lookup answers
lyrics.set_accents(Accents::from_art(&palette, &rgba, w, h)); // colours from the cover

// AppSpec::poll
changed |= s.lyrics.poll(&snapshot.clock, tx);        // prune_core::PositionClock

// view
let el = LyricsView::new(|s: &mut App| &mut s.lyrics)
    .on_seek(|s: &mut App, secs, _| s.hub.send(Command::Seek(secs)))
    .on_retry(|s: &mut App, _| s.lookup_lyrics())
    .on_sources(|s: &mut App, _| s.list_lyrics_choices(), |s: &mut App, source, _| s.choose_lyrics(source))
    .build(&s.lyrics, &kit, &mut layer);
```

`lyrics_view(&state, &kit, lens, on_seek)` is the same without the sources menu.

What it draws: the active line full size in the accent; other lines at 0.8 scale and 40% alpha;
word-synced parts filling word by word with a soft leading edge; duet singers on alternating sides
in their own colours, group voices in a mixed colour, backing vocals in the smaller font; a wavy
progress ring for instrumental breaks over 5 s; edge fades; "Unsynced" plain lyrics; "No results",
"Instrumental" and "Unavailable" (with Retry); the credit line; and a menu of sources (Auto, then
`Client::choices`, with "Word synced"/"Line synced" and "Different length"/"Runs past the end").

Motion: when the line changes the view snaps to it and every row catches up on its own curve,
nearest first; a seek further than a view scrolls on a critically damped spring. A wheel, drag or
arrow key browses (every line full size, "Follow playback" appears); clicking a line seeks there
and follows again.

How it animates without rebuilding: discrete changes (the centred line, a part starting or
ending, a linger running out) rebuild the view, and `poll` asks `Tx::wake_at` for the next one.
The sweep in between is one `Live<f32>` edge per wrapped row, bound into the row's element shader
(`lyrics_fill`, the QML shader ported to WGSL) and set from `poll` each frame from
`PositionClock::now()`. The centred row's shader runs its clock while it sweeps, which keeps
frames (and `poll`) coming; paused or on a line-synced line the window rests.

Try it: `cargo run -p prune-lyrics --features ui --example lyrics_demo` (`--list-scenes`,
`--snap out.png --scene verse --at 1.2`, `--script examples/scripts/demo.json --out frames/`, or
`-- --fetch "Artist" "Title"` for a live lookup).
