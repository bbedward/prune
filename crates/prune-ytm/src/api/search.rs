//! Search and suggestions.

use crate::innertube::{Auth, ClientKind};
use crate::parse::browse::{SearchPage, list, search, suggestions};
use crate::{Result, Ytm};
use prune_core::{AlbumSummary, ArtistSummary, Item, PlaylistSummary, Track, TrackKind, VideoId};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The main search page: YTM's top result and a few of each kind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchResults {
    pub top: Option<Item>,
    pub tracks: Vec<Track>,
    pub videos: Vec<Track>,
    pub albums: Vec<AlbumSummary>,
    pub artists: Vec<ArtistSummary>,
    pub playlists: Vec<PlaylistSummary>,
    /// Set when YTM searched for a corrected spelling instead.
    pub corrected_query: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SearchKind {
    Tracks,
    Videos,
    Albums,
    Artists,
    /// Playlists made by YouTube Music.
    Playlists,
    /// Playlists made by users.
    CommunityPlaylists,
}

impl SearchKind {
    /// The `params` the web app sends for each filter chip.
    pub fn params(self) -> &'static str {
        match self {
            SearchKind::Tracks => "EgWKAQIIAWoMEA4QChADEAQQCRAF",
            SearchKind::Videos => "EgWKAQIQAWoMEA4QChADEAQQCRAF",
            SearchKind::Albums => "EgWKAQIYAWoMEA4QChADEAQQCRAF",
            SearchKind::Artists => "EgWKAQIgAWoMEA4QChADEAQQCRAF",
            SearchKind::Playlists => "EgeKAQQoADgBagwQDhAKEAMQBBAJEAU%3D",
            SearchKind::CommunityPlaylists => "EgeKAQQoAEABagwQDhAKEAMQBBAJEAU%3D",
        }
    }
}

impl Ytm {
    /// The main search page, bucketed by kind (episodes and podcasts are left out). Its rows
    /// leave out the album and most durations, so they are filled in from `music/get_queue`.
    pub async fn search(&self, q: &str) -> Result<SearchResults> {
        let v = self.it().post(ClientKind::WebRemix, "search", json!({ "query": q }), Auth::IfSignedIn).await?;
        let mut out = SearchResults::from(search(&v));
        let missing = out.incomplete();
        if missing.is_empty() {
            return Ok(out);
        }
        let ids: Vec<&str> = missing.iter().map(|id| &**id).collect();
        match self.tracks(&ids).await {
            Ok(full) => out.fill_in(&full),
            Err(e) => tracing::warn!("ytm: could not fill in the search rows: {e}"),
        }
        Ok(out)
    }

    /// One kind of result, a full page (about 20).
    pub async fn search_filtered(&self, q: &str, kind: SearchKind) -> Result<Vec<Item>> {
        let body = json!({ "query": q, "params": kind.params() });
        let v = self.it().post(ClientKind::WebRemix, "search", body, Auth::IfSignedIn).await?;
        Ok(list(&v).0)
    }

    /// Completions for a partial query.
    pub async fn suggestions(&self, q: &str) -> Result<Vec<String>> {
        let v = self
            .it()
            .post(ClientKind::WebRemix, "music/get_search_suggestions", json!({ "input": q }), Auth::Never)
            .await?;
        Ok(suggestions(&v))
    }
}

impl From<SearchPage> for SearchResults {
    fn from(page: SearchPage) -> Self {
        let mut out = SearchResults { top: page.top, corrected_query: page.corrected_query, ..Default::default() };
        for item in page.items {
            match item {
                Item::Track(t) if t.kind == TrackKind::Song => push_track(&mut out.tracks, t),
                Item::Track(t) if t.kind == TrackKind::Video => push_track(&mut out.videos, t),
                Item::Track(_) => {}
                Item::Album(a) => out.albums.push(a),
                Item::Artist(a) => out.artists.push(a),
                Item::Playlist(p) => out.playlists.push(p),
            }
        }
        out
    }
}

impl SearchResults {
    fn rows(&self) -> impl Iterator<Item = &Track> {
        let top = match &self.top {
            Some(Item::Track(t)) => Some(t),
            _ => None,
        };
        top.into_iter().chain(&self.tracks).chain(&self.videos)
    }

    fn rows_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        let top = match &mut self.top {
            Some(Item::Track(t)) => Some(t),
            _ => None,
        };
        top.into_iter().chain(self.tracks.iter_mut()).chain(self.videos.iter_mut())
    }

    /// The songs and videos missing their artists, a song's album or a duration.
    pub fn incomplete(&self) -> Vec<VideoId> {
        let mut ids: Vec<VideoId> = Vec::new();
        for t in self.rows() {
            let missing =
                t.artists.is_empty() || t.duration.is_none() || (t.kind == TrackKind::Song && t.album.is_none());
            if missing && !ids.contains(&t.id) {
                ids.push(t.id.clone());
            }
        }
        ids
    }

    /// Fills what the rows left out from the full tracks (`music/get_queue`).
    pub fn fill_in(&mut self, full: &[Track]) {
        for t in self.rows_mut() {
            let Some(f) = full.iter().find(|f| f.id == t.id) else {
                continue;
            };
            if t.artists.is_empty() {
                t.artists = f.artists.clone();
            }
            if t.album.is_none() {
                t.album = f.album.clone();
            }
            if t.duration.is_none() {
                t.duration = f.duration;
            }
        }
    }
}

/// The top-result card repeats a row further down; keep one.
fn push_track(v: &mut Vec<Track>, t: Track) {
    if !v.iter().any(|x| x.id == t.id) {
        v.push(t);
    }
}
