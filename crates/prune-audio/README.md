# prune-audio

Prune's audio engine: streams YouTube audio, decodes it, runs it through a DSP chain and plays
it through Rune's `AudioOutput` (pull mode), with a position clock taken from the frames the
listener has actually heard.

```text
StreamSource ─► source/  HTTP `&range=a-b` chunks (1 MiB, never a Range header), retries,
                         restart-on-far-seek, disk cache (LRU by bytes)
             ─► decode/  symphonia (WebM, fragmented MP4, AAC) + opuscule (Opus), sample-accurate
                         seeks, encoder delay trimmed (Opus pre-skip, MP4 edit list), 44.1→48 kHz via rubato
             ─► deck ring (rtrb, lock-free, ~4 s of decoded audio per track)
             ─► render callback: mixer (gapless, crossfade, skip silence, loudness gain)
                 → rate (varispeed or WSOLA) → ProcessorChain → volume → safety limiter
             ─► rune AudioOutput (pull mode, 48 kHz stereo f32)
```

## Position

Every 512-frame block the render callback writes an anchor `(output frame, track position,
slope, load id + seek generation, live)` into a lock-free seqlock ring (`output::Timeline`).
`Engine::clock()` reads the output's latency-adjusted heard frame (`AudioOutput::position()`),
looks it up, and returns a `prune_core::PositionClock`. Because every frame carries its track
position through the rate stage, the mapping stays exact across seeks, rate changes, gapless
switches and crossfades. Until a new track or seek target is heard, the clock shows the target
with rate 0. Rune can rewind its pull cursor (pause, partial writes, device handoff), so the last
~1.4 s of output is kept and replayed: output is a pure function of the frame index.

## Threads

- control (`prune-audio-control`): owns decks and transport, emits events, ticks every 10 ms;
- one decode thread and one download thread per loaded track;
- Rune's audio worker runs the render callback: no locks (one uncontended `try_lock`), no
  allocation, commands in and garbage out through `crossbeam_queue::ArrayQueue`s.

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

- Output device choice: Rune's `AudioOutput` only opens the system default device (and follows
  it), so `output_devices()` lists just that and `set_output_device` logs a warning.
- WebM block timestamps are whole milliseconds, so Opus seeks land within ±1 ms.
- HTTPS goes through `native-tls` (ureq's rustls feature pulls `webpki-roots`, CDLA-licensed).

## Try it

```sh
cargo run -p prune-audio --example play -- /tmp/ydl.webm 5 --seek 60 --rate 1.25 --eq rock
cargo run -p prune-audio --example play -- "$(yt-dlp -f 251 -g URL)" 5
```

Tests: `cargo test -p prune-audio` (fixtures `/tmp/ydl.webm` and `/tmp/ydl.m4a` are used when
present: full decodes, seek accuracy, and engine behaviour over the silent output).
