//! Search and suggestions.

use crate::innertube::{Auth, ClientKind};
use crate::parse::browse::{list, search, suggestions};
use crate::{Result, Ytm};
use prune_core::{AlbumSummary, ArtistSummary, Item, PlaylistSummary, Track, TrackKind};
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
    /// The main search page, bucketed by kind (episodes and podcasts are left out).
    pub async fn search(&self, q: &str) -> Result<SearchResults> {
        let v = self
            .it()
            .post(
                ClientKind::WebRemix,
                "search",
                json!({ "query": q }),
                Auth::IfSignedIn,
            )
            .await?;
        let page = search(&v);
        let mut out = SearchResults {
            top: page.top,
            corrected_query: page.corrected_query,
            ..Default::default()
        };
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
        Ok(out)
    }

    /// One kind of result, a full page (about 20).
    pub async fn search_filtered(&self, q: &str, kind: SearchKind) -> Result<Vec<Item>> {
        let body = json!({ "query": q, "params": kind.params() });
        let v = self
            .it()
            .post(ClientKind::WebRemix, "search", body, Auth::IfSignedIn)
            .await?;
        Ok(list(&v).0)
    }

    /// Completions for a partial query.
    pub async fn suggestions(&self, q: &str) -> Result<Vec<String>> {
        let v = self
            .it()
            .post(
                ClientKind::WebRemix,
                "music/get_search_suggestions",
                json!({ "input": q }),
                Auth::Never,
            )
            .await?;
        Ok(suggestions(&v))
    }
}

/// The top-result card repeats a row further down; keep one.
fn push_track(v: &mut Vec<Track>, t: Track) {
    if !v.iter().any(|x| x.id == t.id) {
        v.push(t);
    }
}
