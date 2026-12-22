# prune-ytm

The YouTube Music API client for Prune. It returns `prune_core` models (`Track`, `Album`, `Artist`,
`Playlist`, `Shelf`, `Item`, `Lyrics`…).

Everything goes through one small InnerTube client (`innertube.rs`) that talks to
`https://music.youtube.com/youtubei/v1/…` as the web app does (client `WEB_REMIX`), plus the
Android app's client (`ANDROID_MUSIC`) for timed lyrics, the only client that returns them. The
parsers in `parse/` are our own. ytmusicapi (MIT) was the reference for request shapes.
The crate has no GPL dependencies: reqwest, serde, tokio, sha1, parking_lot, thiserror and tracing.

## Use

```rust
let ytm = prune_ytm::Ytm::new(&prune_core::data_dir());           // en / US
let ytm = prune_ytm::Ytm::with_options(dir, YtmOptions { lang: "de".into(), country: "DE".into() });

let feed = ytm.home().await?;                         // Feed { shelves, continuation }
let more = ytm.home_more(feed.continuation.as_deref().unwrap()).await?;
let r = ytm.search("radiohead weird fishes").await?;  // SearchResults { top, tracks, videos, albums, artists, playlists, corrected_query }
let queue = ytm.radio("LUjGtyYEi90").await?;          // Vec<Track>
let lyrics = ytm.lyrics("LUjGtyYEi90").await?;        // Some(Lyrics::Synced(..)) when YTM has timing
```

`Ytm` is a cheap `Clone` handle; every call is async and runs on tokio. It can be constructed
outside a runtime.

## API

| Area | Methods (InnerTube endpoint) |
|---|---|
| Construction | `new(data_dir)`, `with_options(data_dir, YtmOptions { lang, country })`, `data_dir()` |
| Home | `home() -> Feed`, `home_more(continuation) -> Feed` (`browse FEmusic_home`) |
| Search | `search(q) -> SearchResults`, `search_filtered(q, SearchKind) -> Vec<Item>` (`search` + filter params), `suggestions(q) -> Vec<String>` (`music/get_search_suggestions`) |
| Pages | `album(id) -> Album` (`browse MPREb_…`), `artist(id) -> Artist` (`browse UC…`), `playlist(id) -> Playlist`, `playlist_more(continuation) -> Page<Track>`, `playlist_all(id, limit) -> Playlist` (`browse VL…`) |
| Playing | `track(video_id) -> Track`, `radio(video_id)`, `playlist_radio(playlist_id)`, `radio_id(radio_id) -> Vec<Track>`, `up_next(video_id, Option<playlist_id>) -> Page<Track>`, `up_next_more(continuation)` (all `next`), `lyrics(video_id) -> Option<Lyrics>`, `related(video_id) -> Vec<Shelf>` (`next` tab ids, then `browse`) |
| Explore | `explore() -> Explore { charts, new_albums, new_videos, moods, genres }`, `charts() -> Vec<Shelf>` (`FEmusic_charts`), `mood(id) -> Vec<Shelf>` (`FEmusic_moods_and_genres_category`) |
| Library (signed in) | `library_playlists` (`FEmusic_liked_playlists`), `library_albums` (`FEmusic_liked_albums`), `library_artists` (`FEmusic_library_corpus_track_artists`), `library_songs` (`FEmusic_liked_videos`), `liked_songs -> Playlist` (`VLLM`), `history` (`FEmusic_history`) |
| Writes (signed in) | `rate(video_id, LikeStatus)` (`like/like`, `like/dislike`, `like/removelike`), `add_to_playlist(id, &[video_id])`, `remove_from_playlist(id, &[video_id])` (`browse/edit_playlist`), `create_playlist(title, &[video_id]) -> String` (`playlist/create`) |
| Auth | `set_pasted_cookies(text)`, `set_cookie_header(header)`, `sign_out()`, `is_signed_in()`, `account() -> Option<Account { name, handle, avatar_url }>` (`account/account_menu`) |

Continuation strings are opaque; pass them back unchanged.

## Signing in

YouTube Music needs browser cookies (Google blocks password sign-in for third-party clients). Give
`set_pasted_cookies` a Netscape `cookies.txt` (from a "Get cookies.txt" browser extension or
`yt-dlp --cookies-from-browser … --cookies out.txt`) or the `Cookie:` header
from the dev tools' network tab on music.youtube.com (`set_cookie_header` takes only the header). Tip: sign in in a private window, copy
the cookies and close the window, since YouTube rotates the cookies of open sessions.

The cookies are checked against music.youtube.com (the page's `ytcfg` must say `LOGGED_IN`), then
saved to `<data_dir>/ytm-cookies.txt` with mode 0600. Bad cookies are refused and the previous
session stays.

Authenticated requests send `Cookie`, `Authorization: SAPISIDHASH <ts>_<sha1(ts SAPISID origin)>`
plus the `SAPISID1PHASH` / `SAPISID3PHASH` variants when the `__Secure-1PAPISID` /
`__Secure-3PAPISID` cookies exist, `Origin`/`X-Origin: https://music.youtube.com`,
`X-Goog-AuthUser` (the page's `SESSION_INDEX`, default 0) and, for brand accounts, `X-Goog-PageId`
and `context.user.onBehalfOfUser`.

There is no OAuth sign-in: the TV-client device-code flow still issues codes, but it only
authenticates the TV client, not YouTube Music's web API.

## Notes

- The client version, visitor id and session index come from the music.youtube.com page, fetched
  once (and again after a cookie change). If that fails, a built-in client version
  (`innertube::FALLBACK_CLIENT_VERSION`) is used. All requests share one visitor id, which
  continuations need.
- Tracks carry explicit flags and kinds (`Video` for music videos and user videos, `Episode` for
  podcast episodes) from every page. `track()` also carries the like status when signed in. List
  pages don't carry like status.
- Album pages link a track's music video when one exists, so some album tracks are
  `TrackKind::Video`. That is the id YouTube Music itself plays there.
- Artist pages list five top songs. The full list is the playlist behind "Show all", which isn't
  fetched. Albums and singles are told apart by the card's type word, not the localized shelf title.
- `remove_from_playlist` reads the playlist first to find each item's `setVideoId`, since YTM
  removes playlist items, not video ids.

## Tests

```sh
CARGO_TARGET_DIR=target-ytm cargo test -p prune-ytm                              # unit + fixture tests
CARGO_TARGET_DIR=target-ytm cargo test -p prune-ytm --test live -- --ignored     # live, needs network
```

Fixtures in `tests/fixtures/` are trimmed responses captured on 2026-12-11, except
`account_menu_signed_in.json`, `ytcfg_signed_in.html` and `cookies.txt`, which are hand-written
because no signed-in session was available.
