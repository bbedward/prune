//! Adapters from the real crates to the player's and UI's traits.

use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use prune_player::{BoxError, Playable, Resolve};
use prune_resolve::{Codec, Resolver};
use std::sync::{Arc, OnceLock};

pub struct ResolveAdapter(pub Resolver);

impl Resolve for ResolveAdapter {
    fn resolve(&self, video_id: Arc<str>) -> BoxFuture<'static, Result<Playable, BoxError>> {
        let r = self.0.clone();
        async move {
            let s = r.resolve(&video_id).await.map_err(|e| Box::new(e) as BoxError)?;
            Ok(Playable {
                video_id: s.video_id.clone(),
                url: s.url,
                headers: s.headers,
                content_length: s.content_length,
                codec: match s.codec {
                    Codec::Opus => "opus".into(),
                    Codec::Aac => "aac".into(),
                    Codec::Other(o) => o,
                },
                duration: s.duration,
                loudness_db: s.loudness_db,
            })
        }
        .boxed()
    }

    fn prefetch(&self, video_ids: Vec<Arc<str>>) {
        let ids: Vec<&str> = video_ids.iter().map(|s| &**s).collect();
        self.0.prefetch(&ids);
    }

    fn invalidate(&self, video_id: &str) {
        self.0.invalidate(video_id);
    }
}

static RESOLVER: OnceLock<Resolver> = OnceLock::new();

/// Changes the audio quality new streams resolve at (Pear's quality-changer), and remembers it.
pub fn set_quality(settings: &prune_core::Settings, q: &str) {
    settings.set_value("audio.quality", serde_json::Value::String(q.to_owned()));
    if let Some(r) = RESOLVER.get() {
        let mut cfg = (*r.config()).clone();
        cfg.quality = match q {
            "high" => prune_resolve::Quality::High,
            "low" => prune_resolve::Quality::Low,
            _ => prune_resolve::Quality::Best,
        };
        r.set_config(cfg);
    }
}

/// From now on the resolver signs in with this cookies.txt too (Premium formats, age-gated tracks).
pub fn use_cookies_file(path: Option<std::path::PathBuf>) {
    if let Some(r) = RESOLVER.get() {
        let mut cfg = (*r.config()).clone();
        cfg.cookies_file = path;
        r.set_config(cfg);
    }
}

pub fn set_resolver(r: Resolver) {
    let _ = RESOLVER.set(r);
}

// ---- YouTube Music ----

use crate::api::{Account, Api, ApiResult, LibraryPage, SearchPage};
use prune_core::{Album, Artist, Item, LikeStatus, Lyrics, Playlist, Shelf, Track};
use prune_ytm::Ytm;

pub struct YtmApi(pub Ytm);

fn err(e: prune_ytm::Error) -> String {
    e.to_string()
}

fn acct(a: prune_ytm::Account) -> Account {
    Account { name: a.name, handle: a.handle, avatar_url: a.avatar_url }
}

impl Api for YtmApi {
    fn home(&self) -> BoxFuture<'static, ApiResult<Vec<Shelf>>> {
        let y = self.0.clone();
        async move { y.home().await.map(|f| f.shelves).map_err(err) }.boxed()
    }
    fn explore(&self) -> BoxFuture<'static, ApiResult<Vec<Shelf>>> {
        let y = self.0.clone();
        async move {
            let e = y.explore().await.map_err(err)?;
            let mut shelves = Vec::new();
            if !e.new_albums.is_empty() {
                shelves.push(Shelf {
                    title: "New albums & singles".into(),
                    items: e.new_albums.into_iter().map(Item::Album).collect(),
                });
            }
            if !e.new_videos.is_empty() {
                shelves.push(Shelf {
                    title: "New music videos".into(),
                    items: e.new_videos.into_iter().map(Item::Track).collect(),
                });
            }
            shelves.extend(e.charts);
            Ok(shelves)
        }
        .boxed()
    }
    fn search(&self, q: String) -> BoxFuture<'static, ApiResult<SearchPage>> {
        let y = self.0.clone();
        async move {
            let r = y.search(&q).await.map_err(err)?;
            let mut shelves = Vec::new();
            let mut push = |title: &str, items: Vec<Item>| {
                if !items.is_empty() {
                    shelves.push(Shelf { title: title.into(), items });
                }
            };
            push("Songs", r.tracks.into_iter().map(Item::Track).collect());
            push("Albums", r.albums.into_iter().map(Item::Album).collect());
            push("Artists", r.artists.into_iter().map(Item::Artist).collect());
            push("Playlists", r.playlists.into_iter().map(Item::Playlist).collect());
            push("Videos", r.videos.into_iter().map(Item::Track).collect());
            Ok(SearchPage { top: r.top, shelves })
        }
        .boxed()
    }
    fn suggestions(&self, q: String) -> BoxFuture<'static, ApiResult<Vec<String>>> {
        let y = self.0.clone();
        async move { y.suggestions(&q).await.map_err(err) }.boxed()
    }
    fn album(&self, id: String) -> BoxFuture<'static, ApiResult<Album>> {
        let y = self.0.clone();
        async move { y.album(&id).await.map_err(err) }.boxed()
    }
    fn artist(&self, id: String) -> BoxFuture<'static, ApiResult<Artist>> {
        let y = self.0.clone();
        async move { y.artist(&id).await.map_err(err) }.boxed()
    }
    fn playlist(&self, id: String) -> BoxFuture<'static, ApiResult<Playlist>> {
        let y = self.0.clone();
        async move { y.playlist_all(&id, 500).await.map_err(err) }.boxed()
    }
    fn library(&self) -> BoxFuture<'static, ApiResult<LibraryPage>> {
        let y = self.0.clone();
        async move {
            if !y.is_signed_in().await {
                return Ok(LibraryPage::default());
            }
            let (pl, al, ar, liked, hist) = tokio::join!(
                y.library_playlists(),
                y.library_albums(),
                y.library_artists(),
                y.liked_songs(),
                y.history()
            );
            Ok(LibraryPage {
                playlists: pl.unwrap_or_default().into_iter().map(Item::Playlist).collect(),
                albums: al.unwrap_or_default().into_iter().map(Item::Album).collect(),
                artists: ar.unwrap_or_default().into_iter().map(Item::Artist).collect(),
                liked: liked.map(|p| p.tracks).unwrap_or_default(),
                history: hist.unwrap_or_default(),
            })
        }
        .boxed()
    }
    fn lyrics(&self, video_id: String) -> BoxFuture<'static, ApiResult<Option<Lyrics>>> {
        let y = self.0.clone();
        async move { y.lyrics(&video_id).await.map_err(err) }.boxed()
    }
    fn radio(&self, video_id: String) -> BoxFuture<'static, ApiResult<Vec<Track>>> {
        let y = self.0.clone();
        async move { y.radio(&video_id).await.map_err(err) }.boxed()
    }
    fn account(&self) -> BoxFuture<'static, Option<Account>> {
        let y = self.0.clone();
        async move {
            let mut wait = std::time::Duration::from_secs(2);
            loop {
                match y.account_checked().await {
                    Ok(a) => return a.map(acct),
                    Err(e) if e.is_transient() => {
                        tokio::time::sleep(wait).await;
                        wait = (wait * 2).min(std::time::Duration::from_secs(60));
                    }
                    Err(_) => return None,
                }
            }
        }
        .boxed()
    }
    fn sign_in_cookies(&self, cookies_txt: String) -> BoxFuture<'static, ApiResult<Option<Account>>> {
        let y = self.0.clone();
        async move {
            y.set_cookies_txt(&cookies_txt).await.map_err(err)?;
            Ok(y.account().await.map(acct))
        }
        .boxed()
    }
    fn sign_in_header(&self, cookie_header: String) -> BoxFuture<'static, ApiResult<Option<Account>>> {
        let y = self.0.clone();
        async move {
            y.set_cookie_header(&cookie_header).await.map_err(err)?;
            Ok(y.account().await.map(acct))
        }
        .boxed()
    }
    fn sign_out(&self) -> BoxFuture<'static, ApiResult<()>> {
        let y = self.0.clone();
        async move { y.sign_out().await.map_err(err) }.boxed()
    }
}

/// The player's catalog over prune-ytm, with ratings that reach YouTube Music.
pub struct YtmCatalog(pub Ytm);

impl prune_player::Catalog for YtmCatalog {
    fn radio(&self, seed: Arc<Track>) -> BoxFuture<'static, Result<Vec<Track>, BoxError>> {
        let y = self.0.clone();
        async move { y.radio(&seed.id).await.map_err(|e| Box::new(e) as BoxError) }.boxed()
    }
    fn rate(&self, video_id: Arc<str>, like: LikeStatus) -> BoxFuture<'static, Result<(), BoxError>> {
        let y = self.0.clone();
        async move {
            if !y.is_signed_in().await {
                return Ok(());
            }
            y.rate(&video_id, like).await.map_err(|e| Box::new(e) as BoxError)
        }
        .boxed()
    }
}
