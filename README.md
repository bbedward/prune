# Prune

YouTube Music as a real app. Prune is a native YouTube Music player for macOS, Windows and Linux:
fast, light, no browser inside, and every [Pear Desktop](https://github.com/pear-devs/pear-desktop)
plugin you liked built in: synced lyrics, Discord, Last.fm and ListenBrainz scrobbling,
SponsorBlock, an equalizer, crossfade, the API server and more. It is written in Rust and drawn
with [Rune](https://github.com/anomalyco/rune).

[prune.eat](https://prune.eat)

## Install

macOS and Linux:

    curl -fsSL https://prune.eat/install | sh

Windows, in PowerShell:

    irm https://prune.eat/install.ps1 | iex

The script picks the build for your system and processor. On a Mac it puts `Prune.app` in
`/Applications` (or `~/Applications`); on Linux the AppImage goes to `~/.local/bin/prune`, with an
entry in your apps, and the script says which libraries your distribution is missing; on Windows
Prune goes to `%LOCALAPPDATA%\Programs\Prune`, with a Start menu shortcut. Prune then updates
itself, and installs only updates signed with its release key.

Prune plays music through [yt-dlp](https://github.com/yt-dlp/yt-dlp), which it downloads and keeps
up to date itself. yt-dlp needs a JavaScript runtime (Deno, Node, Bun or QuickJS); the install
scripts offer to install [Deno](https://deno.com) when there is none.

Or download a file from the [latest release](https://github.com/bbedward/prune/releases/latest):
`Prune-macos-arm64.zip`, `Prune-macos-x86_64.zip`, `Prune-windows-x86_64.zip`,
`Prune-linux-x86_64.AppImage` or `Prune-linux-aarch64.AppImage`.

## Build

    cargo run -p prune

On Linux, install `pkg-config libxkbcommon-dev libwayland-dev libfontconfig-dev` first (Debian and
Ubuntu names). `ARCHITECTURE.md` says how Prune is put together, and `AGENTS.md` how it is built,
released and updated.

## License

MIT. Prune is unofficial: it is not made, endorsed or supported by Google or YouTube, and is not
affiliated with them. YouTube and YouTube Music are trademarks of Google LLC.
