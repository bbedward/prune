# prune-audio

Prune's audio engine: streams YouTube audio, decodes it, runs it through a DSP chain and plays
it through Rune's `AudioOutput` (pull mode) on desktops or cpal on iOS and Android, with a
position clock taken from the frames the listener has actually heard.

```text
StreamSource ─► source/  HTTP `&range=a-b` chunks (1 MiB, never a Range header), retries,
                         restart-on-far-seek, disk cache (LRU by bytes)
             ─► decode/  symphonia (WebM, fragmented MP4, AAC) + opuscule (Opus), sample-accurate
                         seeks, encoder delay trimmed (Opus pre-skip, MP4 edit list), 44.1→48 kHz via rubato
             ─► deck ring (rtrb, lock-free, ~4 s of decoded audio per track)
             ─► render callback: mixer (gapless, crossfade, skip silence, loudness gain)
                 → rate (varispeed or WSOLA) → ProcessorChain → volume → safety limiter
             ─► output::OutputSink (48 kHz stereo f32): rune AudioOutput (pull mode) or cpal
```

## Outputs

The render callback plays through an `OutputSink` (start/pause, heard frame, latency, rate):

| Feature | Output | Where |
| --- | --- | --- |
| `rune-output` (default) | Rune's `AudioOutput`, pull mode | macOS, Windows, Linux |
| `cpal-output` | cpal: CoreAudio RemoteIO, AAudio | iOS, Android (always on there), or desktops without `rune-output` |

The mobile apps use `default-features = false, features = ["cpal-output"]`, which leaves Rune
out. `output::BACKEND` says which one a build plays through. `OutputMode::Silent` uses Rune's
silent output, or a clock-paced thread when Rune isn't built in.

- cpal on Android is plain AAudio through the `ndk` crate (API 26+): it links only the system's
  `libaaudio.so`, so there's no `libc++_shared.so` to package. cpal reads `aaudio.mixer_bursts`
  through JNI when it opens a stream, so the app must call
  `ndk_context::initialize_android_context(vm, context)` before `Engine::new`.
- HTTPS on Android is rustls (ring) trusting the system CA store (`/apex/com.android.conscrypt/
  cacerts`, then `/system/etc/security/cacerts`), as native-tls would be OpenSSL there. ring
  builds C, so even `cargo check` needs the NDK's clang (`cargo ndk`, or `CC_`/`AR_`/linker vars).
- iOS: the app sets up the `AVAudioSession` (category `.playback`, active). cpal stops and
  restarts its RemoteIO unit on an interruption; the engine listens for it too and pauses
  (`Paused`), then plays again (`Playing`) when iOS says it should resume.
- The cpal stream opens on the first play, not in `Engine::new`: right after boot Android's audio
  server can refuse it (`IllegalArgument`), and the engine has to start anyway.
- When a cpal stream breaks (AAudio disconnects it when Bluetooth comes or goes, a device
  vanishes, the media server resets), or the first open fails, the engine reopens the default
  device from the heard frame and replays the audio the old stream never played. While no device
  opens it retries every second and emits `Error { kind: Output }` once, with no track id
  (`LoadId(0)`): the player shows it without skipping the track. Pause stops the stream after its
  fade.

## Position

Every 512-frame block the render callback writes an anchor `(output frame, track position,
slope, load id + seek generation, live)` into a lock-free seqlock ring (`output::Timeline`).
`Engine::clock()` reads the output's latency-adjusted heard frame (Rune's
`AudioOutput::position()`; for cpal, the last callback's frame and when it is heard, from
`OutputCallbackInfo`'s playback minus callback instant, extrapolated at wall-clock speed up to
the frames written), looks it up, and returns a `prune_core::PositionClock`. Because every frame
carries its track position through the rate stage, the mapping stays exact across seeks, rate
changes, gapless switches and crossfades. Until a new track or seek target is heard, the clock shows the target
with rate 0. Rune can rewind its pull cursor (pause, partial writes, device handoff) and a rebuilt
cpal stream starts at the heard frame, so the last ~1.4 s of output is kept and replayed: output
is a pure function of the frame index.

## Threads

- control (`prune-audio-control`): owns decks and transport, emits events, ticks every 10 ms;
- one decode thread and one download thread per loaded track;
- the output's audio thread (Rune's worker, cpal's callback) runs the render callback: no locks
  (one uncontended `try_lock`), no allocation, commands in and garbage out through
  `crossbeam_queue::ArrayQueue`s.

## API

`Engine::{new, load, preload, play_preloaded, cancel_preload, play, pause, stop, seek, set_volume,
set_muted, set_rate, set_crossfade, set_skip_silence, set_loudness_normalization, update_url,
processors, clock, current, duration, is_playing, is_buffering, buffered, events, analyser,
output_latency, sample_rate, output_devices, set_output_device}`.

- Gapless is automatic: preload the next track and playback carries on into it at the end
  (`SwitchedToPreloaded`, no `Ended`). With crossfade on, it fades in `duration` seconds early.
- `Ended(id)` means the track ran out with nothing preloaded.
- An expired URL (401/403/410 after 3 retries) emits `Error { kind: Expired }`; the buffered audio
  keeps playing. Re-resolve and call `update_url(id, ..)` (seamless) or `load(src, pos, true)`.
- `ProcessorChain` (`add`, `insert`, `remove`, `replace`, `set_bypassed`, `ids`, `clear`) works
  from any thread; edits fade over 20 ms. Built-ins: `Equalizer` (10 bands, presets, preamp),
  `Compressor` (WebAudio defaults), `Limiter`. The engine also runs its own limiter last.
- `Analyser::{waveform, spectrum, spectrum_db}` reads the output aligned to what's heard.

## Limits

- Output device choice: both outputs only open the system default device (and follow it), so
  `output_devices()` lists just that and `set_output_device` logs a warning.
- cpal uses the device's default buffer; `EngineConfig::target_latency` is Rune's only. On
  desktops it plays at the device's own rate rather than switch it.
- WebM block timestamps are whole milliseconds, so Opus seeks land within ±1 ms.
- HTTPS goes through `native-tls` (ureq's rustls feature pulls `webpki-roots`, CDLA-licensed).

## Try it

```sh
cargo run -p prune-audio --example play -- /tmp/ydl.webm 5 --seek 60 --rate 1.25 --eq rock
cargo run -p prune-audio --example play -- "$(yt-dlp -f 251 -g URL)" 5
```

Tests: `cargo test -p prune-audio` (fixtures `/tmp/ydl.webm` and `/tmp/ydl.m4a` are used when
present: full decodes, seek accuracy, and engine behaviour over the silent output).
`cargo test -p prune-audio --no-default-features --features cpal-output` runs them without Rune
and plays through cpal on the real device for 5 s (`tests/cpal_output.rs`, the clock against the
wall clock, pause and resume).

```sh
cargo check -p prune-audio --no-default-features --features cpal-output --target aarch64-apple-ios
cargo ndk -t arm64-v8a -P 26 build -p prune-audio --no-default-features --features cpal-output
```
