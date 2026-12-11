# prune-session

OS media sessions for Prune: MPRIS on Linux, Now Playing on macOS, System Media Transport
Controls on Windows. Each one listens to the `Hub`, publishes what is playing, and turns remote
control (media keys, Control Center, KDE/GNOME widgets, `playerctl`, the Windows flyout) into
`Command`s.

```rust
let session = prune_session::start(hub.clone(), prune_session::SessionOptions {
    app_name: "Prune".into(),          // MPRIS Identity
    desktop_entry: "prune".into(),     // MPRIS DesktopEntry, bus name org.mpris.MediaPlayer2.prune
    enable_mpris: true,                // Linux; on by default (pear-desktop#4571)
    art_cache_dir: prune_core::cache_dir().join("art"),
    hwnd: None,                        // Windows: Some(main window) for GetForWindow
})?;
// keep `session` alive; dropping it unregisters everything and joins its thread
```

`SessionOptions::default()` fills in all of the above, and `.with_hwnd(hwnd)` sets the window.
`start` returns `SessionError::{DBus, Platform, Io}` on failure. `SessionHandle::is_active()` is
false when the platform has no session or MPRIS is turned off.

## Position semantics (pear-desktop#4768)

Position is never sampled from a progress bar. The snapshot carries a `PositionClock` taken from
the audio output's heard frames:

- **MPRIS `Position`** is computed when a client calls `Get`: `clock.at_instant(now)` in µs, kept
  within the track. It moves while playing and stays frozen while paused or buffering.
- **`Seeked`** is sent only for `PlayerEvent::Seeked`. The player already applies the rule
  (track change, real seek, or >100 ms drift), and play/pause never sends it.
- **`SetPosition` and `Seek`** keep fractional seconds. `SetPosition` with a stale track id, or a
  position outside the track, is ignored as the spec says. `Seek` past the end acts as Next, and
  before the start it seeks to 0.
- **Now Playing (macOS)** gets `ElapsedPlaybackTime` = clock position at the moment of the update
  and `PlaybackRate` = clock rate, so macOS extrapolates exactly like the clock. Updates happen on
  TrackChanged, StatusChanged, Seeked, RateChanged, DurationChanged and Buffering (the clock's rate
  changes then), never on ticks.
- **SMTC (Windows)** gets timeline properties from the clock on the same events, plus every 5 s
  while ticking.

## Other Pear fixes carried over

- **Volume round-trip (#4672).** MPRIS `Volume` reads back exactly what was written. Right after
  a write, the written value is reported until the player's `VolumeChanged` confirms it, and
  `PropertiesChanged` carries the new value. After that, the snapshot's `f32` is widened through
  its shortest decimal form, so 0.39 reads back as 0.39, not 0.38999998. A muted player reports
  0, and raising the volume unmutes it. LoopStatus, Shuffle and Rate writes work the same way.
- **Immediate metadata and artwork (#4734).** `TrackChanged` publishes title, artists, album,
  length and the https art URL at once. The art is also downloaded once per track into
  `art_cache_dir`, and Metadata switches to `file://` when it lands, because KDE handles remote
  art badly. A track id has at most one download in flight. Repeated or delayed updates never
  fetch twice, and queued downloads for tracks that were skipped meanwhile are dropped. The cache
  keeps the newest 256 images.

## Platforms

| | Linux | macOS | Windows |
|---|---|---|---|
| API | MPRIS 2.2 via `zbus` 5 (pure Rust, async-io) | `MPNowPlayingInfoCenter` + `MPRemoteCommandCenter` (`objc2-media-player`) | `SystemMediaTransportControls` (`windows` 0.62) |
| Thread | one pump thread + zbus's executor | pump thread; MediaPlayer calls go to the **main queue** | pump thread; SMTC objects are agile |
| Art | https at once, then `file://` from the cache | downloaded once, `MPMediaItemArtwork` from an `NSImage` | `RandomAccessStreamReference::CreateFromUri(https)` |
| Commands | Next, Previous, Pause, PlayPause, Stop, Play, Seek, SetPosition, OpenUri; writable LoopStatus, Rate, Shuffle, Volume | play, pause, toggle, stop, next, previous, changePlaybackPosition, skip ±10 s, changePlaybackRate, like/dislike | play, pause, stop, next, previous, ff/rewind ±10 s, position, rate, shuffle, repeat |

MPRIS details:
- Bus name `org.mpris.MediaPlayer2.<desktop_entry>`. If another instance holds it, the session
  falls back to `…<desktop_entry>.instance<pid>`.
- Track ids are `/org/prune/track/<id>`, where bytes outside `[A-Za-z0-9]` become `_xx` hex. This
  is lossless, unlike Pear's `_MINUS_`, and stays out of the spec-reserved `/org/mpris`. With no
  track, the id is `/org/mpris/MediaPlayer2/TrackList/NoTrack`.
- `OpenUri` takes `music.youtube.com/watch?v=`, `youtube.com/watch?v=` and `youtu.be/` links, and
  sends `PlayTracks` with `Track::new(id, "")`. Other URIs get `InvalidArgs`.
- `PropertiesChanged` only carries values that changed since the last announcement.
- MinimumRate/MaximumRate are `0.25`/`4.0`. Setting Rate to 0 pauses, and values outside the range
  are ignored.

macOS: the main thread must run a run loop. Rune's `NSApplication` does. In a bare CLI, call
`CFRunLoopRunInMode` as `examples/demo.rs` does, or nothing is published.

## Layout

- `src/logic.rs`: platform-independent rules and unit tests (µs conversions, track ids, Metadata,
  event → signal mapping, command mapping, pending writes).
- `src/art.rs`: the cover art cache (single in-flight download per track).
- `src/pump.rs`: the event thread shared by all platforms.
- `src/mpris.rs`, `src/macos.rs`, `src/windows.rs`: one module per platform.
- `examples/demo.rs`: fakes a playing track and prints remote commands. On macOS it also reads
  Now Playing back through MediaRemote, and `--self-test` drives the handlers through it.
- `tests/mpris_linux.rs`: MPRIS end to end over a real session bus (skipped without one).

## Verifying

```sh
cargo test -p prune-session
cargo run -p prune-session --example demo -- 20               # then use media keys / Control Center
cargo run -p prune-session --example demo -- 16 --self-test   # macOS: scripted MediaRemote round-trip
dbus-run-session -- cargo test -p prune-session --test mpris_linux   # Linux
```

What has been verified:

- **macOS (27.2, Apple Silicon).** MediaRemote reports our pid as the Now Playing app, with title,
  artist, album, duration, rate, and 544×544 JPEG artwork (198,932 bytes). Its elapsed time
  extrapolated to "now" matches our clock within 0.1 ms after each update (about 6 ms on the very
  first one). `MRMediaRemoteSendCommand` reached our handlers: toggle play/pause gave rate 0 and
  frozen elapsed time, position 100.25 gave `Seek(100.25)` with elapsed 100.250 reported,
  skip-forward gave `SeekBy(10)`, rate 1.5 gave `SetRate(1.5)` with rate 1.5 reported, and like
  and next arrived too.
- **Linux (Debian, aarch64, in Docker, dbus-daemon).** `tests/mpris_linux.rs` passes. It covers
  metadata at once with https art, then `file://` with exactly one HTTP request despite duplicate
  TrackChanged; Position extrapolating 500 ms over 500 ms and frozen while paused; no Seeked on
  play or pause; `SetPosition` fractional plus stale-id rejection; relative `Seek`; Volume 0.39
  round-trip; LoopStatus, Rate and OpenUri; and the bus name being released on drop. It was also
  checked with `playerctl` against the demo. `cargo check --target x86_64-unknown-linux-gnu`
  passes with `CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc`. From macOS without a Linux
  sysroot, `ring`'s build script (via `reqwest`/rustls) fails on `assert.h`.
- **Windows.** `cargo check`/`clippy --target x86_64-pc-windows-msvc` are clean. It is **untested
  at runtime.**

## Gaps

- Windows has not been run. SMTC art uses the remote URL, not the cache.
- macOS: the Control Center layout with skip ±10 s registered next to next/previous was not
  checked visually. Some surfaces may prefer skip buttons. If they do, drop the skip commands in
  `register_commands`.
- MPRIS: `CanRaise`/`CanQuit` are false (there is no raise hook into the app yet). There is no
  TrackList interface and no Fullscreen.
- The 0.25–4.0 rate range is an assumption. Align it with what `prune-audio` supports.
