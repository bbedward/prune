//! Results from background work, drained by `poll` on the UI thread.

use crate::api::{Account, ApiResult, LibraryPage, SearchPage};
use crate::route::Route;
use crossbeam_channel::{Receiver, Sender, unbounded};
use prune_core::{Album, Artist, Lyrics, Playlist, Shelf};
use std::sync::Arc;

pub enum Page {
    Shelves(Vec<Shelf>),
    Search(SearchPage),
    Album(Album),
    Artist(Artist),
    Playlist(Playlist),
    Library(LibraryPage),
}

pub enum Msg {
    Page(Route, ApiResult<Page>),
    /// Image bytes, a picked colour, and a 64×64 RGBA thumbnail for lyric accents.
    Art(String, Option<Arc<[u8]>>, Option<[f32; 3]>, Option<Arc<Vec<u8>>>),
    LyricsResult(String, Result<prune_lyrics::LyricsResult, String>),
    LyricsChoices(String, Vec<prune_lyrics::Choice>, Option<prune_lyrics::Provider>),
    Lyrics(Arc<str>, ApiResult<Option<Lyrics>>),
    Suggestions(String, Vec<String>),
    Account(Option<Account>),
    Toast(String),
    /// The sign-in search finished, with a message to show.
    SignInDone(Option<String>),
    /// Something outside the UI changed (plugins, updater); just redraw.
    Refresh,
}

#[derive(Clone)]
pub struct Inbox {
    tx: Sender<Msg>,
    waker: rune::Waker,
}

impl Inbox {
    pub fn new(waker: rune::Waker) -> (Self, Receiver<Msg>) {
        let (tx, rx) = unbounded();
        (Self { tx, waker }, rx)
    }

    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        (self.waker)();
    }
}
