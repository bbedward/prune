//! Explore: charts, new releases, moods and genres.

use crate::innertube::Auth;
use crate::parse::{browse, pages};
use crate::{Result, Ytm};
use prune_core::{AlbumSummary, Item, Shelf, Track};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Explore {
    /// The charts page for the client's country, as YTM shows it: video chart playlists,
    /// genre charts, top albums, top artists, top podcasts.
    pub charts: Vec<Shelf>,
    pub new_albums: Vec<AlbumSummary>,
    pub new_videos: Vec<Track>,
    pub moods: Vec<Mood>,
    pub genres: Vec<Mood>,
}

/// A mood or genre button; [`Ytm::mood`] opens it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mood {
    pub id: String,
    pub name: String,
    /// 0xAARRGGBB button color.
    pub color: u32,
}

impl Ytm {
    /// Charts, new releases and the moods/genres list, fetched together. A section that fails
    /// comes back empty; the call fails only if every section did.
    pub async fn explore(&self) -> Result<Explore> {
        let (charts, releases, moods) = tokio::join!(
            self.charts(),
            self.browse_id("FEmusic_new_releases", Auth::Never),
            self.browse_id("FEmusic_moods_and_genres", Auth::Never),
        );
        let mut out = Explore::default();
        let mut first_err = None;
        match charts {
            Ok(c) => out.charts = c,
            Err(e) => first_err = first_err.or(Some(e)),
        }
        match releases {
            Ok(v) => {
                for item in pages::feed(&v).shelves.into_iter().flat_map(|s| s.items) {
                    match item {
                        Item::Album(a) if !out.new_albums.iter().any(|x| x.id == a.id) => {
                            out.new_albums.push(a)
                        }
                        Item::Track(t) if !out.new_videos.iter().any(|x| x.id == t.id) => {
                            out.new_videos.push(t)
                        }
                        _ => {}
                    }
                }
            }
            Err(e) => first_err = first_err.or(Some(e)),
        }
        match moods {
            Ok(v) => (out.moods, out.genres) = browse::moods(&v),
            Err(e) => first_err = first_err.or(Some(e)),
        }
        let empty = out == Explore::default();
        match first_err {
            Some(e) if empty => Err(e),
            Some(e) => {
                tracing::warn!("ytm: explore partly failed: {e}");
                Ok(out)
            }
            None => Ok(out),
        }
    }

    /// The charts page for the client's country (see [`Explore::charts`]).
    pub async fn charts(&self) -> Result<Vec<Shelf>> {
        Ok(pages::feed(&self.browse_id("FEmusic_charts", Auth::Never).await?).shelves)
    }

    /// A mood/genre page: titled shelves of playlists.
    pub async fn mood(&self, id: &str) -> Result<Vec<Shelf>> {
        let body = json!({ "browseId": "FEmusic_moods_and_genres_category", "params": id });
        let v = self
            .it()
            .post(
                crate::innertube::ClientKind::WebRemix,
                "browse",
                body,
                Auth::Never,
            )
            .await?;
        Ok(pages::feed(&v).shelves)
    }
}
