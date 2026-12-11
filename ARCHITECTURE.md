# Prune architecture

Prune is a native YouTube Music desktop player in Rust, drawn with [Rune](https://github.com/anomalyco/rune).
It is a rewrite of [Pear Desktop](https://github.com/pear-devs/pear-desktop) without Electron or a
webview: Prune talks to YouTube Music's InnerTube API, decodes the audio itself and draws its own UI.

## Crates

```
app/                 prune binary: Rune UI, wiring, tray, menus, shortcuts
crates/prune-core    model (Track, Album…), PositionClock, Hub (commands/events/snapshot), Settings
crates/prune-ytm     YouTube Music API: search, home, album/artist/playlist, radio, library, likes, lyrics, auth
crates/prune-resolve video id → playable audio URL (yt-dlp sidecar; caching and prefetch)
crates/prune-audio   audio engine: HTTP source → demux/decode → DSP chain → rune-media AudioOutput
crates/prune-player  the player: queue, shuffle/repeat, autoplay radio; drives resolve + audio, owns the Hub snapshot
crates/prune-session OS media sessions: MPRIS (Linux), MPNowPlayingInfoCenter (macOS), SMTC (Windows)
crates/prune-plugins plugin API + the plugins (Pear parity)
```

Dependency direction: `prune-core` ← everything. `prune-player` depends on `prune-ytm`, `prune-resolve`,
`prune-audio`. `prune-session` and `prune-plugins` depend only on `prune-core` (plus `prune-ytm` /
`prune-audio` handles passed in through `PluginCx`). The app depends on all of them.

## The hub

Everything talks through `prune_core::Hub`:

- `hub.send(Command)`: anyone asks the player to do something (UI, MPRIS, API server, shortcuts, plugins).
- `hub.subscribe() -> Receiver<PlayerEvent>`: everyone hears what happened.
- `hub.snapshot()` / `hub.read(|s| ..)`: synchronous reads (MPRIS `Get`, API `GET /song`).
- Only `prune-player` calls `hub.update` and `hub.publish`.

## Position and MPRIS semantics (carried over from pear-desktop PRs)

- **#4768 (sub-second position):** position is a `PositionClock { position, at, rate }` taken from
  the audio output's latency-adjusted heard-frame counter. Readers extrapolate while playing and
  see it frozen while paused (rate 0). MPRIS `Position` is `clock.now()` in µs. `Seeked` fires
  only on a track change, a real seek, or when a new sample is more than 100 ms off the
  extrapolated clock (`SEEK_DRIFT_THRESHOLD`), never on play/pause. `SetPosition` and `Seek` keep
  fractional seconds.
- **#4672 (volume round-trip):** `PlayerSnapshot::volume` is the user-facing 0..=1 value. Setting
  0.39 reads back 0.39 from every surface. Curves (exponential volume) only shape the gain inside
  `prune-audio`.
- **#4734 (immediate metadata):** `TrackChanged` carries the full track (title, artists, album,
  art URL, duration) at once; sessions publish metadata and artwork immediately and fetch artwork
  once per track (no duplicate downloads from delayed updates).
- **#4571:** MPRIS is on by default on Linux.
- **#4578, #4581, #4713:** shortcuts include like/dislike, seek ±N seconds (configurable), and speed steps.

## Threads

- UI thread: Rune. `AppSpec::setup` registers the Rune waker with `hub.on_event`, and `poll`
  drains a hub subscription.
- A tokio multi-thread runtime for network (ytm, resolver, plugins, API server).
- `prune-player` runs its own thread that owns the queue and the engine handle.
- `prune-audio` decodes on its own thread, and the output's render callback runs on the OS audio thread.

## Streams

As of 2026-12, RustyPipe's own signature deobfuscation is broken and iOS-client URLs return 403
without a PO token, so stream URLs come from yt-dlp (with a JS runtime: deno, node, bun or quickjs),
which Prune downloads and keeps updated. URLs are cached until they expire, and upcoming queue
items are resolved early. Media requests use the `&range=a-b` query parameter in chunks, not a Range
header.

## Plugins (Pear parity)

| Pear plugin | Prune |
|---|---|
| api-server | plugin: Pear-compatible REST + WebSocket API (same routes, so existing clients work) |
| amuse, tuna-obs, lumiastream | plugins: now-playing HTTP integrations |
| discord | plugin: Rich Presence over Discord IPC |
| scrobbler | plugin: Last.fm + ListenBrainz |
| synced-lyrics, lyrics-genius | plugin: providers (LRCLib, YTM, Genius…) + a lyrics pane in the app, with a cache (#4734) |
| sponsorblock | plugin: skip `music_offtopic` segments |
| notifications | plugin: OS notification on track change |
| shortcuts | app: global shortcuts + media keys (+ #4578/#4581/#4713) |
| downloader | plugin: download via yt-dlp (+ tags, cover art) |
| equalizer, audio-compressor, exponential-volume, precise-volume, playback-speed, crossfade, skip-silences, custom-output-device | audio engine features toggled by plugins |
| visualizer, ambient-mode, album-color-theme | app: GPU views fed by the engine's analyser tap and cover-art palette |
| skip-disliked-songs, disable-autoplay, ad-speedup | player options (no ads in a native client) |
| album-actions | app: like/dislike all in album/playlist |
| music-together | plugin: shared session (host/guest) over the network |
| picture-in-picture | app: always-on-top mini player (Rune overlay) |
| navigation, in-app-menu, clock, compact-sidebar | app: built-in back/forward, native menus, clock, compact sidebar |
| taskbar-mediacontrol, touchbar | session: Windows thumbbar buttons, macOS Touch Bar |
| captions-selector, quality-changer, video-toggle | audio quality picker; music videos are out of scope for v1 |
| do-not-track, no-google-login, blur-nav-bar, transparent-player, unobtrusive-player, performance-improvement, bypass-age-restrictions, auth-proxy-adapter | not applicable: these patched the web page or Electron. Prune sends no telemetry. Proxy: HTTP(S)/SOCKS proxy setting |
