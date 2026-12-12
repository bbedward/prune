<p align="center">
  <img src="app/assets/icon.png" alt="" width="112">
</p>

<h1 align="center">Prune</h1>

<p align="center">
  YouTube Music as a real app, for macOS, Windows, Linux, iOS and Android.<br>
  Native, fast, no browser inside. Open source, under the MIT license.<br>
  <a href="https://prune.eat"><b>prune.eat</b></a>
</p>

![Prune playing In Rainbows, with word-synced lyrics in the album's colours](docs/screenshots/lyrics.png)

| | |
| --- | --- |
| ![An album](docs/screenshots/album.png) | ![An artist](docs/screenshots/artist.png) |
| ![Search](docs/screenshots/search.png) | ![The plugins](docs/screenshots/plugins.png) |

- **No browser inside.** Prune is a rewrite of [Pear Desktop](https://github.com/pear-devs/pear-desktop) without Electron. It talks to YouTube Music's API itself, plays the audio with its own engine and draws every pixel with [Rune](https://github.com/anomalyco/rune), on the GPU. It opens instantly and sits at a fraction of a browser tab's memory.
- **Dank lyrics.** Word-synced lyrics from BetterLyrics, LyricsPlus, KuGou, LRCLIB and YouTube Music, raced for the best sync and cached. Words fill in as they're sung, in the cover's colours, with duet voices and backing vocals.
- **A real audio engine.** Gapless playback, crossfade, a 10-band equalizer, a compressor, speed changes that keep the pitch, and silence skipping. Its clock comes from the audio hardware, so lyrics, the lock screen and MPRIS are exact to the millisecond.
- **Every Pear plugin you liked, built in.** Discord Rich Presence, Last.fm and ListenBrainz scrobbling, SponsorBlock, notifications, a downloader, an API server that existing Pear clients keep working with, music-together with Pear users, and more. Each one is a switch.
- **Your library.** Sign in, and your home, playlists, likes and radio are all there.
- **Fits in.** Media keys, Now Playing and Control Center on macOS and iOS, MPRIS on Linux, the media overlay on Windows, notification controls on Android, a menu bar and tray icon, native menus.

These are its programs:

| Program | Where it runs | What it is |
| --- | --- | --- |
| Prune (`app`) | macOS, Windows, Linux | The desktop app, drawn with Rune |
| Prune for iOS (`apps/ios`) | iPhone and iPad | SwiftUI, over the Rust core |
| Prune for Android (`apps/android`) | Android phones and tablets | Jetpack Compose, over the Rust core |
| [prune.eat](https://prune.eat) (`apps/site`) | The web | The landing page, the downloads and the install scripts |

Every app shares the same Rust crates: the YouTube Music client (`crates/prune-ytm`), the stream resolver (`crates/prune-resolve`), the audio engine (`crates/prune-audio`), the player and queue (`crates/prune-player`) and the lyrics (`crates/prune-lyrics`). The phones reach them through `crates/prune-mobile`.

## Install

On a Mac or Linux:

```sh
curl -fsSL https://prune.eat/install | sh
```

On Windows, in PowerShell:

```powershell
irm https://prune.eat/install.ps1 | iex
```

The script picks the build for your system and processor:
- **Mac:** puts `Prune.app` in `/Applications`.
- **Linux:** puts the AppImage in `~/.local/bin/prune` with an entry in your apps, and says which libraries your distribution is missing.
- **Windows:** installs to `%LOCALAPPDATA%\Programs\Prune` with a Start menu shortcut.

From then on Prune updates itself, and only installs updates signed with its release key.

Prune isn't notarized by Apple yet, so macOS blocks a zip downloaded through a browser ("Apple could not verify Prune.app"). The install command avoids that. If you used the zip, run `xattr -cr /Applications/Prune.app` once, or allow it under System Settings → Privacy & Security → Open Anyway.

On Android, download **Prune.apk** from the [latest release](https://github.com/bbedward/prune/releases/latest) and open it; it updates itself too. On iPhone, **Prune.ipa** is in the same release, for sideloading with AltStore or SideStore until Prune is on TestFlight.

Or pick a file from the [latest release](https://github.com/bbedward/prune/releases/latest): `Prune-macos-arm64.zip`, `Prune-macos-x86_64.zip`, `Prune-windows-x86_64.zip`, `Prune-linux-x86_64.AppImage`, `Prune-linux-aarch64.AppImage`, `Prune.apk` or `Prune.ipa`.

## Build

```sh
cargo run -p prune             # the desktop app
cargo run -p prune -- --demo   # with made-up music, no network
```

On Linux, install `pkg-config libxkbcommon-dev libwayland-dev libfontconfig-dev` first (Debian and Ubuntu names). The phone apps build from `apps/ios` (Xcode and XcodeGen) and `apps/android` (JDK 21, the Android SDK and NDK, and cargo-ndk). `ARCHITECTURE.md` says how Prune is put together, and `AGENTS.md` how it's built, released and updated.

## License

MIT. Prune is unofficial: it is not made, endorsed or supported by Google or YouTube, and is not affiliated with them. YouTube and YouTube Music are trademarks of Google LLC.
