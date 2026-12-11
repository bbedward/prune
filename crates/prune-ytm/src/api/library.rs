//! The signed-in user's library.

use crate::innertube::Auth;
use crate::parse::browse::tracks_of;
use crate::{Result, Ytm};
use prune_core::{AlbumSummary, ArtistSummary, Item, Playlist, PlaylistSummary, Track};

/// How many items library lists fetch before stopping.
pub const LIBRARY_LIMIT: usize = 1000;
const HISTORY_LIMIT: usize = 200;

impl Ytm {
    async fn library(&self, browse_id: &str, limit: usize) -> Result<Vec<Item>> {
        self.browse_list(browse_id, Auth::Required, limit).await
    }

    /// Playlists saved to or made in the library.
    pub async fn library_playlists(&self) -> Result<Vec<PlaylistSummary>> {
        let items = self
            .library("FEmusic_liked_playlists", LIBRARY_LIMIT)
            .await?;
        Ok(items
            .into_iter()
            .filter_map(|i| {
                if let Item::Playlist(p) = i {
                    Some(p)
                } else {
                    None
                }
            })
            .collect())
    }

    pub async fn library_albums(&self) -> Result<Vec<AlbumSummary>> {
        let items = self.library("FEmusic_liked_albums", LIBRARY_LIMIT).await?;
        Ok(items
            .into_iter()
            .filter_map(|i| {
                if let Item::Album(a) = i {
                    Some(a)
                } else {
                    None
                }
            })
            .collect())
    }

    /// Artists the user saved songs of.
    pub async fn library_artists(&self) -> Result<Vec<ArtistSummary>> {
        let items = self
            .library("FEmusic_library_corpus_track_artists", LIBRARY_LIMIT)
            .await?;
        Ok(items
            .into_iter()
            .filter_map(|i| {
                if let Item::Artist(a) = i {
                    Some(a)
                } else {
                    None
                }
            })
            .collect())
    }

    /// Songs saved to the library.
    pub async fn library_songs(&self) -> Result<Vec<Track>> {
        Ok(tracks_of(
            self.library("FEmusic_liked_videos", LIBRARY_LIMIT).await?,
        ))
    }

    /// The "Liked music" playlist (`LM`); more with [`Ytm::playlist_more`].
    pub async fn liked_songs(&self) -> Result<Playlist> {
        if self.cookies().is_none() {
            return Err(crate::Error::NotSignedIn);
        }
        self.playlist("LM").await
    }

    /// Recently played, newest first.
    pub async fn history(&self) -> Result<Vec<Track>> {
        Ok(tracks_of(
            self.library("FEmusic_history", HISTORY_LIMIT).await?,
        ))
    }
}
