//! A playing track: its metadata and like status, radio and "up next", lyrics and related items.

use crate::innertube::{Auth, ClientKind};
use crate::parse::pages::{self, NextPage};
use crate::{Error, Page, Result, Ytm};
use prune_core::{Lyrics, Shelf, Track};
use serde_json::json;

/// `params` the web app sends to start a radio.
const RADIO_PARAMS: &str = "wAEB";

impl Ytm {
    async fn next_raw(
        &self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
        params: Option<&str>,
    ) -> Result<NextPage> {
        let mut body = json!({
            "isAudioOnly": true,
            "enablePersistentPlaylistPanel": true,
            "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
        });
        if let Some(v) = video_id {
            body["videoId"] = json!(v);
        }
        if let Some(p) = playlist_id {
            body["playlistId"] = json!(p);
        }
        if let Some(p) = params {
            body["params"] = json!(p);
        }
        let v = self
            .it()
            .post(ClientKind::WebRemix, "next", body, Auth::IfSignedIn)
            .await?;
        Ok(pages::next(&v))
    }

    /// The radio YTM plays for a seed track (`RDAMVM<id>`): about 50 tracks, seed first.
    pub async fn radio(&self, video_id: &str) -> Result<Vec<Track>> {
        let radio = format!("RDAMVM{video_id}");
        Ok(self
            .next_raw(Some(video_id), Some(&radio), Some(RADIO_PARAMS))
            .await?
            .tracks)
    }

    /// A radio for a playlist or an album's playlist (`RDAMPL<id>`).
    pub async fn playlist_radio(&self, playlist_id: &str) -> Result<Vec<Track>> {
        let radio = format!("RDAMPL{playlist_id}");
        Ok(self
            .next_raw(None, Some(&radio), Some(RADIO_PARAMS))
            .await?
            .tracks)
    }

    /// Any radio/mix playlist id (an artist's `radio_id`, a home-feed mix…).
    pub async fn radio_id(&self, radio_id: &str) -> Result<Vec<Track>> {
        Ok(self
            .next_raw(None, Some(radio_id), Some(RADIO_PARAMS))
            .await?
            .tracks)
    }

    /// The web player's "Up next" for a video: with a playlist id, that playlist's queue from
    /// the video on; without one, the automix YTM starts after a lone track.
    /// `continuation` goes to [`Ytm::up_next_more`].
    pub async fn up_next(&self, video_id: &str, playlist_id: Option<&str>) -> Result<Page<Track>> {
        let mut p = self.next_raw(Some(video_id), playlist_id, None).await?;
        if playlist_id.is_none()
            && p.continuation.is_none()
            && let Some((automix, params)) = p.automix.take()
        {
            p = self
                .next_raw(Some(video_id), Some(&automix), params.as_deref())
                .await?;
        }
        Ok(Page {
            items: p.tracks,
            continuation: p.continuation,
        })
    }

    pub async fn up_next_more(&self, continuation: &str) -> Result<Page<Track>> {
        let body = json!({ "continuation": continuation, "isAudioOnly": true, "enablePersistentPlaylistPanel": true });
        let v = self
            .it()
            .post(ClientKind::WebRemix, "next", body, Auth::IfSignedIn)
            .await?;
        let p = pages::next(&v);
        Ok(Page {
            items: p.tracks,
            continuation: p.continuation,
        })
    }

    /// Full metadata for one video: artists with ids, album, duration, art, kind, explicit flag,
    /// and the like status when signed in.
    pub async fn track(&self, video_id: &str) -> Result<Track> {
        let p = self.next_raw(Some(video_id), None, None).await?;
        let mut t = p
            .tracks
            .into_iter()
            .find(|t| &*t.id == video_id)
            .ok_or_else(|| Error::NotFound(format!("video {video_id}")))?;
        t.like = p.like;
        Ok(t)
    }

    /// YTM's own lyrics: synced lines when YTM has timed lyrics (they come from the Android
    /// app's client), else plain text. `None` when YTM has no lyrics for the track.
    pub async fn lyrics(&self, video_id: &str) -> Result<Option<Lyrics>> {
        let p = self.next_raw(Some(video_id), None, None).await?;
        let Some(id) = p.lyrics_id else {
            return Ok(None);
        };
        let body = json!({ "browseId": id });
        match self
            .it()
            .post(
                ClientKind::AndroidMusic,
                "browse",
                body.clone(),
                Auth::Never,
            )
            .await
        {
            Ok(v) => {
                if let Some(l) = pages::lyrics(&v) {
                    return Ok(Some(l));
                }
            }
            Err(e) => tracing::debug!("ytm: timed lyrics for {video_id}: {e}"),
        }
        let v = self
            .it()
            .post(ClientKind::WebRemix, "browse", body, Auth::Never)
            .await?;
        Ok(pages::lyrics(&v))
    }

    /// The "Related" tab: similar tracks, recommended playlists, other performances, similar
    /// artists, more by the artist.
    pub async fn related(&self, video_id: &str) -> Result<Vec<Shelf>> {
        let p = self.next_raw(Some(video_id), None, None).await?;
        let Some(id) = p.related_id else {
            return Ok(Vec::new());
        };
        Ok(pages::feed(&self.browse_id(&id, Auth::IfSignedIn).await?).shelves)
    }
}
