## What is this?

Prune is YouTube Music as a real app: a native player for macOS, Windows and Linux, in Rust, drawn
with [Rune](https://github.com/anomalyco/rune). It is a rewrite of
[Pear Desktop](https://github.com/pear-devs/pear-desktop) without Electron or a web view: it talks
to YouTube Music's InnerTube API, gets the audio through yt-dlp, decodes and plays it itself and
draws its own window. Pear's plugins are built in. It is unofficial and MIT licensed.
`ARCHITECTURE.md` says how the crates fit together.

| Folder | What it is |
| --- | --- |
| `app` | The `prune` binary: the Rune UI, wiring, tray, menus, shortcuts. `app/assets` holds its icons |
| `crates/prune-core` | The model, the position clock, the Hub every part talks through, the settings |
| `crates/prune-ytm` | YouTube Music: search, home, albums, artists, playlists, radio, library, lyrics, sign-in |
| `crates/prune-resolve` | A video id to a playable audio URL, through yt-dlp, which it downloads and updates |
| `crates/prune-audio` | The audio engine: HTTP source, decode, the DSP chain, crossfade, played through Rune |
| `crates/prune-player` | The queue, shuffle, repeat and radio; drives resolve and audio, owns the Hub's snapshot |
| `crates/prune-session` | The systems' media sessions: MPRIS, macOS Now Playing, Windows' media controls |
| `crates/prune-plugins` | The plugins, Pear's |
| `crates/prune-update` | The self-updater: the latest GitHub release, verified with the release key |
| `crates/prune-mobile` | The phones' core: all of the above but the UI, behind a JSON C FFI (and JNI) |
| `apps/ios` | The iPhone app's Xcode project (XcodeGen), its UI test and its scripts |
| `packages/apple` | The iPhone app's Swift package: `CPruneCore` (the FFI) and `PruneUI` (SwiftUI) |
| `apps/android` | The Android app (Kotlin, Compose, a Media3 session); its core is `prune-mobile` |
| `apps/site` | prune.eat (Astro): the page, privacy and terms, and the install scripts in `public` |
| `scripts` | Versions, bundles for each system, signing and the install scripts' tests |

## Things that aren't obvious from the code

- `release.yml` makes a GitHub release on every push to main that touches the app, with the
  version `scripts/release-version.sh` gives the commit (the commit count is the last number).
  Its files are `Prune-macos-arm64.zip`, `Prune-macos-x86_64.zip`,
  `Prune-linux-x86_64.AppImage`, `Prune-linux-aarch64.AppImage`, `Prune-windows-x86_64.zip`,
  `Prune.ipa`, `Prune.apk` and `latest.json`. Renaming one breaks the updates of every copy already
  installed, the install scripts (`apps/site/public/install`, `install.ps1`) and the site's download buttons. A release
  is made with every file or not at all, because the install scripts download from the latest.
- The updater installs only what the release key signed. `latest.json` holds each file's SHA-256
  and the key's Ed25519 signature of `prune-update\n<version>\n<file>\n<sha256>`
  (`scripts/sign-release.sh`); the public half is `PUBLIC_KEY` in `crates/prune-update/src/lib.rs`
  and the private half is the `PRUNE_UPDATE_KEY` secret. Losing the key, or changing it, leaves
  installed copies unable to update: they have to be installed again.
- The Android app also checks that an update is signed with its own key: the keystore in the
  `ANDROID_KEYSTORE` secret (base64), with `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and
  `ANDROID_KEY_PASSWORD`. Another key can't replace the copies already installed.
- The Android app plays through the core (cpal on AAudio), not ExoPlayer: its Media3 `Player` only
  mirrors the core's `state` events and forwards commands. The commands it sends are pinned in
  `crates/prune-mobile/tests/fixtures/commands.json`, which the Rust and the Kotlin tests both read.
- An update replaces the whole copy: `Prune.app` is swapped with `renamex_np(RENAME_SWAP)` on
  macOS, the AppImage (`$APPIMAGE`) is renamed over on Linux, and on Windows the running
  `prune.exe` is renamed to `prune.exe.old` and removed at the next launch. A copy that isn't an
  app bundle or an AppImage (`cargo run`) doesn't update.
- The Mac app is signed with the Developer ID certificate and notarized when the Apple secrets
  are set, and signed ad hoc otherwise. curl doesn't quarantine what it downloads, so the install
  script's copy opens either way; a zip downloaded in a browser needs the notarized one.
- Rune loads libxkbcommon, libwayland-client (or X11) and fontconfig at run time, Vulkan when there
  is a driver (it draws on the CPU otherwise), and the sound goes out through PulseAudio or ALSA.
  The AppImage carries none of them; the install script says which a system lacks and how to
  install them on apt, dnf, pacman, zypper and apk systems. The AppImage needs the glibc of
  Ubuntu 22.04 or later, which CI builds on.
- Without FUSE an AppImage can't mount itself, so the install script's `.desktop` file starts it
  with `APPIMAGE_EXTRACT_AND_RUN=1`, which unpacks it on each start.
- yt-dlp needs a JavaScript runtime (Deno, Node, Bun or QuickJS). Prune looks for one on the PATH
  and in `~/.deno/bin`, `~/.bun/bin`, `~/.local/bin`; the install scripts offer to install Deno.
- The iPhone app runs the Rust core (`crates/prune-mobile`) from
  `packages/apple/PruneCore.xcframework`, which `apps/ios/scripts/build-core.sh` builds; the app
  draws the UI and owns the audio session and the lock screen. `Prune.ipa` is unsigned, for
  AltStore and SideStore; with the App Store secrets set, release.yml also sends it to TestFlight.
  The Swift models are tested against JSON the core writes (`cargo test -p prune-mobile`
  regenerates `packages/apple/Tests/ModelTests/Fixtures`).
- The site is static files: `pnpm build` writes `apps/site/dist`, which static-web-server serves
  (`Dockerfile`, `server.toml`) or Cloudflare does (`public/_headers`). `public/install` is the
  one script for Macs and Linux; the build copies it to `/linux`, `/mac` and `/install.sh`.
- The player on the site is a still picture in HTML (`apps/site/src/components/player.astro`),
  with made-up music. Never put real artwork, artists or YouTube's marks on the site.
- Rune is a git dependency at a pinned `rev`, with the `[patch.crates-io]` entries of its
  README, all at the same `rev`. Building needs github.com.

## General Rules:

- Keep it simple. Do not overcomplicate things.
- Nothing slow runs on the UI thread. Network, decoding and updates run on their own threads.
- Everything goes through the Hub; only `prune-player` updates the snapshot.
- Prune sends no telemetry. It talks to YouTube, to GitHub for updates and yt-dlp, and to the
  services the user turns on.
- Do not leave paragraphs of comments on top of the code. Prefer clear names; keep the comments
  that are needed concise. Comments move with the code.
- Use guard statement patterns in any code you write.
- Do not edit generated code: `Cargo.lock`, the icons in `app/assets` and `apps/site/public`
  (change `apps/site/scripts/icons.mjs` and run `pnpm icons`), `apps/site/public/preview.png`
  (`pnpm preview-image`).
- Do not write useless tests; tests cover input/output behaviour.
- Reinvent the wheel but do not reinvent the car. A simple problem gets no new library; a
  complex but common one probably has a modern library already.
- Never commit the update key or any other secret.
- Do not insert yourself into our code, commits or PRs in any way.
- Never commit or push unless asked to.
- After you make code changes, run the checks below and fix what they raise.

## Development

Needs Rust stable, and for the site Node 24 and pnpm. On Linux, `pkg-config libxkbcommon-dev
libwayland-dev libfontconfig-dev` (Debian and Ubuntu names) to build.

    cargo run -p prune                            # the app
    cd apps/site && pnpm install && pnpm dev      # the site
    scripts/bundle-macos.sh arm64 --open          # Prune.app and its zip, in target/dist
    scripts/bundle-linux.sh                       # the AppImage, in target/dist
    pwsh scripts/bundle-windows.ps1               # the Windows zip, in target/dist
    apps/ios/scripts/build-core.sh && (cd apps/ios && xcodegen generate)  # then open Prune.xcodeproj (Xcode)
    PRUNE_RELEASES=file:///path/to/release cargo run -p prune  # try an update from a folder (debug builds)
    cd apps/android && ./gradlew installDebug     # the Android app: needs cargo-ndk, the NDK and JDK 21

Checks:

    cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
    cd apps/site && pnpm check && pnpm build
    shellcheck -s sh apps/site/public/install && scripts/test-install.sh
    cd apps/android && ./gradlew lint testDebugUnitTest assembleDebug

## Commit Messages

Commit messages start with the part of the system they touched, followed by a short imperative
sentence describing the change:

    audio: Crossfade into a track that was resolved late
    ytm | player: Start radio from the album's last track
    site: Offer the ARM AppImage

The parts are the crates without `prune-` (`core`, `ytm`, `resolve`, `audio`, `player`,
`session`, `plugins`, `update`), `app` and `site`. Use `ci` for the workflows and `scripts`, and
`docs` for README.md, ARCHITECTURE.md and AGENTS.md.

The title should be concise. The description explains the work in more detail (only if
required) while still being concise. Use simple language, do not try to sound smart.

## The Mac mini runner

A self-hosted GitHub Actions runner on the owner's Mac mini (label `macmini`, in
`~/actions-runner/prune` as a launchd agent) is preferred when it's free, and GitHub's runners
are used otherwise. `scripts/macmini-heartbeat.sh` runs every minute on the Mac mini and sets the
repo variable `MACMINI` to "<unix time> <online|offline> <busy>"; a tiny job in each workflow
reads it and picks `[self-hosted, macmini]` only if it's fresh (under 3 minutes), online and idle.

- Release: the Apple silicon build prefers the Mac mini; the Intel build always cross-compiles on
  GitHub's `macos-26`, so the Mac mini isn't tied up with a second full build.
- CI: the macOS leg prefers the Mac mini on pushes to main. Pull requests always use GitHub's Mac,
  so code from a pull request never runs on the Mac mini; fork PRs also need approval to run.
- The Mac mini keeps its target dir between runs, so its jobs skip rust-cache and never update the
  machine's Rust toolchain.

## Commits

Conventional Commits, for commit messages and PR titles alike: `type(scope): summary`, lowercase,
no period. Types: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`.
Scopes are the crate or area: `audio`, `resolve`, `ytm`, `player`, `session`, `lyrics`,
`plugins`, `update`, `mobile`, `app`, `site`, `android`, `ios`. For example
`feat(audio): cpal output for ios and android` or `fix(site): remove a committed node_modules symlink`.

