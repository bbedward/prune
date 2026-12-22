//! What the UI asks YouTube Music for. `Api` is implemented by `prune-ytm` in the real app and
//! by fixtures for headless scenes.

use futures_util::future::BoxFuture;
use prune_core::{Album, Artist, Item, Lyrics, Playlist, Shelf, Track};

pub type ApiResult<T> = Result<T, String>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchPage {
    pub top: Option<Item>,
    pub shelves: Vec<Shelf>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryPage {
    pub playlists: Vec<Item>,
    pub albums: Vec<Item>,
    pub artists: Vec<Item>,
    pub liked: Vec<Track>,
    pub history: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
}

pub trait Api: Send + Sync + 'static {
    fn home(&self) -> BoxFuture<'static, ApiResult<Vec<Shelf>>>;
    fn explore(&self) -> BoxFuture<'static, ApiResult<Vec<Shelf>>>;
    fn search(&self, q: String) -> BoxFuture<'static, ApiResult<SearchPage>>;
    fn suggestions(&self, q: String) -> BoxFuture<'static, ApiResult<Vec<String>>>;
    fn album(&self, id: String) -> BoxFuture<'static, ApiResult<Album>>;
    fn artist(&self, id: String) -> BoxFuture<'static, ApiResult<Artist>>;
    fn playlist(&self, id: String) -> BoxFuture<'static, ApiResult<Playlist>>;
    fn library(&self) -> BoxFuture<'static, ApiResult<LibraryPage>>;
    fn lyrics(&self, video_id: String) -> BoxFuture<'static, ApiResult<Option<Lyrics>>>;
    fn radio(&self, video_id: String) -> BoxFuture<'static, ApiResult<Vec<Track>>>;
    /// The signed-in account, `None` when signed out. Waits out network errors.
    fn account(&self) -> BoxFuture<'static, Option<Account>>;
    /// Signs in with what was pasted: a cookies.txt or a Cookie header.
    fn sign_in_cookies(&self, pasted: String) -> BoxFuture<'static, ApiResult<Option<Account>>>;
    /// Signs in with a Cookie header for music.youtube.com.
    fn sign_in_header(&self, cookie_header: String) -> BoxFuture<'static, ApiResult<Option<Account>>>;
    fn sign_out(&self) -> BoxFuture<'static, ApiResult<()>>;
}
