//! Album, artist and playlist pages.

use crate::innertube::Auth;
use crate::parse::browse::{self, list, tracks_of};
use crate::{Error, Page, Result, Ytm};
use prune_core::{Album, Artist, Playlist, Track};

impl Ytm {
    /// An album (`MPREb_…` browse id) with its tracks.
    pub async fn album(&self, id: &str) -> Result<Album> {
        let v = self.browse_id(id, Auth::IfSignedIn).await?;
        browse::album(&v, id).ok_or_else(|| Error::NotFound(format!("album {id}")))
    }

    /// An artist page: top tracks, albums, singles/EPs, similar artists, radio/shuffle ids.
    pub async fn artist(&self, id: &str) -> Result<Artist> {
        let v = self.browse_id(id, Auth::IfSignedIn).await?;
        browse::artist(&v, id).ok_or_else(|| Error::NotFound(format!("artist {id}")))
    }

    /// A playlist's first page of tracks; `Playlist::continuation` fetches more through
    /// [`Ytm::playlist_more`]. Signed in, private playlists (and `LM`, liked songs) work too.
    pub async fn playlist(&self, id: &str) -> Result<Playlist> {
        let id = id.strip_prefix("VL").unwrap_or(id);
        let v = self.browse_id(&format!("VL{id}"), Auth::IfSignedIn).await?;
        browse::playlist(&v, id).ok_or_else(|| Error::NotFound(format!("playlist {id}")))
    }

    /// More tracks of a playlist, from a `Playlist::continuation` or a previous page.
    pub async fn playlist_more(&self, continuation: &str) -> Result<Page<Track>> {
        let (items, continuation) = list(
            &self
                .browse_continuation(continuation, Auth::IfSignedIn)
                .await?,
        );
        Ok(Page {
            items: tracks_of(items),
            continuation,
        })
    }

    /// All of a playlist's tracks, following continuations up to `limit` tracks.
    pub async fn playlist_all(&self, id: &str, limit: usize) -> Result<Playlist> {
        let mut p = self.playlist(id).await?;
        while p.tracks.len() < limit {
            let Some(c) = p.continuation.take() else {
                break;
            };
            let more = self.playlist_more(&c).await?;
            if more.items.is_empty() {
                break;
            }
            p.tracks.extend(more.items);
            p.continuation = more.continuation;
        }
        p.tracks.truncate(limit);
        Ok(p)
    }
}
