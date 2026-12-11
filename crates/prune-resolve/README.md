# prune-resolve

Turns a YouTube video id into a playable audio stream URL. It caches each URL until shortly
before it expires, shares one extraction among concurrent callers, prefetches upcoming tracks and
falls back across extraction strategies. Extraction runs yt-dlp as a sidecar process, installed
into and kept updated in `data_dir/bin`, behind a `StreamBackend` trait so a native in-process
extractor can be added later.

## API

```rust
#[derive(Clone)] pub struct Resolver;
impl Resolver {
    pub fn new(cfg: ResolverConfig) -> Resolver;                       // yt-dlp backend
    pub fn with_backends(cfg: ResolverConfig, backends: Vec<Arc<dyn StreamBackend>>,
                         ytdlp: Option<Arc<YtDlpBackend>>) -> Resolver;  // tried in order
    pub async fn resolve(&self, video_id: &str) -> Result<ResolvedStream, ResolveError>;
    pub fn prefetch(&self, video_ids: &[&str]);
    pub fn invalidate(&self, video_id: &str);
    pub fn set_config(&self, cfg: ResolverConfig);
    pub fn config(&self) -> Arc<ResolverConfig>;
    pub async fn status(&self) -> ResolverStatus;
    pub async fn ensure_ytdlp(&self) -> Result<PathBuf, ResolveError>;
    pub async fn export_browser_cookies(&self, browser: &str, out: &Path) -> Result<(), ResolveError>;
}

pub struct ResolverConfig { pub data_dir: PathBuf, pub cookies_file: Option<PathBuf>, pub quality: Quality,
                            pub prefer: CodecPreference, pub proxy: Option<String>, pub js_runtime: Option<String> }
pub enum Quality { Best, High, Low, Custom(Vec<u32>) }
pub enum CodecPreference { Opus, Aac }

pub struct ResolvedStream { pub video_id: Arc<str>, pub url: String, pub itag: u32, pub mime: String, pub codec: Codec,
    pub bitrate: Option<u32> /* bits/s */, pub sample_rate: Option<u32>, pub content_length: Option<u64>,
    pub duration: Option<f64>, pub expires_at: SystemTime, pub headers: Vec<(String, String)>,
    pub loudness_db: Option<f32>, pub title: Option<String> }
impl ResolvedStream { pub fn range_url(&self, start: u64, end: u64) -> String; pub fn is_https(&self) -> bool; }
pub enum Codec { Opus, Aac, Other(String) }

pub trait StreamBackend: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    fn extract<'a>(&'a self, req: ExtractRequest<'a>) -> BoxFuture<'a, Vec<Result<StreamInfo, ResolveError>>>;
    fn url_rejected(&self, _info: &StreamInfo) {}
    fn config_changed(&self, _config: &ResolverConfig) {}
}
pub fn select_format<'a>(formats: &'a [AudioFormat], quality: &Quality, prefer: CodecPreference) -> Option<&'a AudioFormat>;
```

`ResolveError` has these variants: `InvalidId`, `Unavailable`, `LoginRequired`, `Blocked`,
`NoAudioFormat`, `Rejected(u16)`, `NotInstalled`, `Extractor`, `Timeout`, `Network` and `Io`.
`is_permanent()` is true for errors about the video itself, which retrying won't fix.

Behaviour:

- **Cache.** The resolver caches everything extracted for a video (all its audio formats). A
  quality or codec change re-picks from the cache. A cookies, proxy or data dir change drops the
  cache. URLs are served until 60 s before their `expire=`.
- **Dedupe.** Concurrent `resolve`s for one id share one extraction. The extraction runs as a
  detached task, so a caller that gives up doesn't cancel it for the others. Errors are shared but
  not cached.
- **Prefetch.** `prefetch` skips ids that are cached or in flight and batches the rest, up to 4
  per yt-dlp process (4 ids take 0.8 s in one process, against 0.42 s each on their own). At most
  2 run at once, and they re-check the cache once they get a slot. A foreground `resolve` never
  queues behind a prefetch: it joins a running job or starts its own.
- **`available_at`.** TV-client URLs answer 403 until a pre-roll ad would have finished. If only
  a TV fallback worked, `resolve` sleeps until the URL is live.
- **Fetching.** Use `stream.range_url(a, b)` (`&range=a-b`) and send `stream.headers`. A Range
  header gets 403.
- **Selection.** Audio-only formats; HTTPS before HLS, originals before `-drc` variants, the
  original language before dubs. Then the preferred codec if it is offered at all. `Best` takes
  the highest bitrate (774/141 with Premium, else 251/140), `High` the best at or under 192 kbps
  (251/140), `Low` the lowest (249/139). `Custom` takes the first listed itag that is offered, else
  falls back to `Best`.
- **Loudness.** yt-dlp's JSON has no loudness, so we run it with `--write-pages` in a scratch dir
  and read `loudnessDb` from the player response it dumps (6.84 dB for `LUjGtyYEi90`). This needs
  no extra request.

## How extraction works (and why it's fast)

yt-dlp 2026.12.06 timings on this Mac (M-series, macOS 27, home broadband), measured with
`examples/bench.rs` and a shell harness. "Playable" means the last 64 KiB of the file fetched
with HTTP 200.

### 1. Use the onedir build (3.0 s → 0.13 s per call)

| build | `yt-dlp --version` |
|---|---|
| `yt-dlp_macos` (single file, PyInstaller onefile) | **3.0 s**, every run (it unpacks Python to a temp dir each time) |
| `yt-dlp_macos.zip` (onedir) | **0.13 s** (3.0 s on the very first run, while macOS checks the signatures) |

`ensure_ytdlp` installs the onedir zip (`yt-dlp_macos.zip`, `yt-dlp_linux.zip`,
`yt-dlp_linux_aarch64.zip`, `yt-dlp_win.zip`…). If that fails it falls back to the single binary
(`yt-dlp_macos`, `yt-dlp_linux`, `yt-dlp_linux_aarch64`, `yt-dlp.exe`). Both are checked against
the release's `SHA2-256SUMS`. Each install goes to `bin/yt-dlp-<tag>/`, with `bin/yt-dlp.json`
pointing at the current one, and installing runs it once to warm the signature check. A clean
install took **4.1 s** (54 MB). The onedir build takes 124 MB on disk, against 37 MB for the
single file.

Updates: at most once a day the resolver compares `tag_name` from the GitHub API (falling back to
the `/releases/latest` redirect) with the installed version, in the background. `PRUNE_YTDLP=/path`
overrides the binary. If nothing is installed and the download fails, it uses a `yt-dlp` on PATH.

### 2. Player clients

Each client was run alone with `--extractor-args youtube:player_client=<c>` on the onedir build;
times are for extraction only.

| client | time | result |
|---|---|---|
| default (`tv_samsung` + `visionos`) | 2.7 s | 251 comes from tv_samsung, which carries a "5 s skippable ad", so the URL 403s for ~5 s (`available_at`). This is the 5 s "Sleeping as required by the site". **7.0–8.0 s to playable.** With the onefile build, extraction alone was 4.9 s. |
| `tv_samsung` | 1.7 s | ad-gated as above |
| `tv_downgraded` | 2.2 s | ad-gated as above |
| `tv`, `tv_simply` | 1.2 s | error: "The page needs to be reloaded" |
| `web` | 1.2 s | error (yt-dlp `UnboundLocalError: new_player_ytcfg`) |
| `web_music`, `web_safari`, `web_embedded`, `mweb` | 1.8–2.5 s | no formats without a PO token |
| `android`, `android_vr`, `ios` | 1.2–1.6 s | no formats |
| `ios_producer` | 1.5 s | AAC only (139, 140), playable |
| **`visionos`** | **1.2–1.5 s** | all five audio formats, no ad, playable, no JS runtime needed |

`music.youtube.com` and `www.youtube.com` URLs make no difference: 1.18–1.35 s against
1.29–1.55 s for visionos, and 2.68 s against 2.65 s for the default clients. We use
`music.youtube.com`, which makes yt-dlp add `web_music` when signed in.

### 3. Skipping the watch page (1.3 s → 0.42 s)

visionos spends most of its time downloading the ~1.5 MB watch page, which it needs only for a
`visitorData` token:

| variant | time |
|---|---|
| `player_skip=webpage` alone | fails: "Sign in to confirm you're not a bot" (no visitor session) |
| `player_skip=configs` | fails: yt-dlp bug (`new_player_ytcfg` unbound) |
| `visitor_data=<token>;player_skip=webpage` | 0.86–1.83 s |
| **`visitor_data=<token>;player_skip=webpage,initial_data,js;skip=hls,dash`** | **0.38–0.48 s** |

We fetch the token from `https://www.youtube.com/sw.js_data` (2.8 KB, **0.085 s**; the watch page
takes 0.35–0.93 s), keep it in `data_dir/yt-dlp-visitor.json` and rotate it every 12 h.

**Capped sessions.** One visitor token out of about eight fresh ones got URLs that serve the
first ~1 MiB (`range=0-1048576` gives 200) and 403 after that, on every video. This is YouTube's
"no PO token" treatment, and it seems to be assigned per visitor. A 64 KiB test can't catch it.
So the backend **probes every URL's last byte** (`&range=len-1-len-1`, about 25 ms). If the probe
gets 403, it drops the token and falls through to the next strategy. `invalidate()` after a
mid-play 403 also rotates the token that produced the URL.

### 4. The strategy plan

| strategy | args | median to playable (6 runs, 4 videos) |
|---|---|---|
| `visionos-fast` | visionos + cached visitor, skip webpage/initial_data/js/hls/dash | **0.42 s** (0.36–0.43), 6/6 |
| `visionos` | visionos, yt-dlp fetches the watch page | 1.27 s (0.78–4.36), 6/6 |
| `default` | yt-dlp's defaults, `--js-runtimes` | 7.97 s (6.97–7.99, mostly the ad wait), 6/6 |
| `ios_producer` | AAC only | 1.35 s (1.22–1.88), 6/6 |

- Anonymous: `visionos-fast` → `visionos` → `default` (only with a JS runtime) → `ios_producer`.
- With `cookies_file`: `default` first, which signs in (yt-dlp then uses `tv_downgraded`, `web`
  and `web_music`, for Premium 774 and age-restricted tracks), then the anonymous ones.
  visionos and iOS don't take cookies.
- Errors about the video (unavailable, private, age-restricted…) stop the plan. The others
  ("not a bot", no formats, timeouts, a failed probe) move on to the next strategy, and "not a
  bot" also rotates the visitor token.

End to end through `Resolver::resolve` (`tests/live.rs`): a cold resolve takes **0.42 s**
(0.51 s when it also fetches a new visitor token), a cache hit takes **12 µs**, 10 concurrent
resolves of one id take 0.57 s with one yt-dlp run, and a prefetch of 4 ids takes 0.90 s.

Every run uses `--ignore-config -j --ignore-errors --no-playlist --no-warnings --write-pages
--socket-timeout 15 --extractor-retries 1 --cache-dir data_dir/yt-dlp-cache`. `--js-runtimes
name:path` is added only for strategies that need it, plus `--cookies` (a private copy per run,
because yt-dlp writes its cookie jar back on exit) and `--proxy`. Each run gets a timeout of 40 s
plus 10 s per id, and is killed if dropped.

## JS runtime

If `js_runtime` is unset, the resolver looks for deno, then bun, node and quickjs (`qjs`) in
`data_dir/bin`, on `PATH` and in the usual install dirs (`/opt/homebrew/bin`, `/usr/local/bin`,
`~/.deno/bin`, `~/.bun/bin`…). Apps started from Finder don't inherit the shell's PATH, hence the
extra dirs. The setting also accepts `node`, `node:/path/to/node`, a path, or `none`. The fast
path doesn't need a runtime; only the `default` fallback does.

## Signing in

`export_browser_cookies("chrome" | "firefox" | "safari" | "edge" | "brave" | …[:profile], out)` runs
`yt-dlp --cookies-from-browser <browser> --cookies <tmp> --skip-download <a music URL>`. It keeps
only the youtube.com and google.com lines, so the rest of the browser's cookies never land on
disk, and writes them to `out` with mode 0600. Point `cookies_file` at the result. On macOS,
reading Safari's cookies needs Full Disk Access for Prune, and Chrome asks for Keychain access.

## Tests

```sh
CARGO_TARGET_DIR=target-resolve cargo test -p prune-resolve                       # unit tests
CARGO_TARGET_DIR=target-resolve cargo test -p prune-resolve --test live -- --ignored --nocapture
CARGO_TARGET_DIR=target-resolve cargo run -p prune-resolve --example bench -- 6   # strategy timings
```

The unit tests cover:

- Format selection and expiry, against JSON captured from yt-dlp in `tests/fixtures/` (signatures
  and IPs trimmed): visionos, an ad-gated tv_samsung response with HLS, and AAC-only ios_producer.
- Error classification and the visitor/sw.js_data parsers.
- `SHA2-256SUMS` parsing, zip extraction (including a path-traversal entry) and cookie filtering.
- The resolver's cache, dedupe, expiry margin, invalidation, config changes and prefetch
  batching/concurrency, against a fake backend.

The live tests resolve `LUjGtyYEi90`, fetch `&range=0-65535` (HTTP 200, 65536 bytes) and the
last 64 KiB (HTTP 200), check the cache, and run concurrent resolves, prefetch and an
unavailable id.

## Open issues

- **Signed-in path not verified live.** No cookies were available, so `default` with cookies,
  Premium itag 774 and `export_browser_cookies` against a real browser are untested. Reading a
  browser's cookie store needs the user's consent. Non-Premium accounts may get the TV ad wait on
  that path.
- **visionos is the whole fast path.** If YouTube closes it or puts it behind a PO token, resolves
  fall back to `default`, which takes ~8 s. A native backend, or a PO token provider plugin for
  yt-dlp, would be the next step.
- **Capped visitor sessions are caught after the fact,** by the probe, which costs one extra yt-dlp
  run (`visionos`, ~1.3 s) for that resolve.
- **HLS** is returned only when nothing else exists, and the URL is a playlist; prune-audio must
  handle it or report it as unsupported.
- **Linux and Windows** asset names come from the 2026.12.06 release list and haven't been run.
  Musl distros would need the `_musllinux` assets.
- **Loudness** depends on yt-dlp's `--write-pages` dump format.
- **Disk.** The onedir build takes 124 MB against 37 MB. Old versions are deleted after an
  update; on Windows they stay until the running process exits.
