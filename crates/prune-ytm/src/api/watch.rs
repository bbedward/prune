//! A playing track: its metadata and like status, radio and "up next", lyrics and related items.

use crate::innertube::{Auth, ClientKind};
use crate::parse::pages::{self, NextPage};
use crate::{Error, Page, Result, Ytm};
use prune_core::{Lyrics, Shelf, Track};
use serde_json::json;

/// `params` the web app sends to start a radio.
const RADIO_PARAMS: &str = "wAEB";
const RADIO_LEN: usize = 50;

/// The first track, then a random pick of the rest: the nearer the start, the likelier.
fn mix(tracks: Vec<Track>, len: usize, rng: &mut fastrand::Rng) -> Vec<Track> {
    let mut seen = std::collections::HashSet::new();
    let mut tracks = tracks.into_iter().filter(|t| seen.insert(t.id.clone()));
    let Some(first) = tracks.next() else { return Vec::new() };
    let rest: Vec<Track> = tracks.collect();
    let count = rest.len() as f64;
    // Weighted sampling: the lowest -ln(u) / weight first, the weights falling from 3 to 1.
    let mut keyed: Vec<(f64, Track)> = rest
        .into_iter()
        .enumerate()
        .map(|(i, t)| (-(1.0 - rng.f64()).ln() / (3.0 - 2.0 * i as f64 / count), t))
        .collect();
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    std::iter::once(first).chain(keyed.into_iter().map(|(_, t)| t)).take(len).collect()
}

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
        let v = self.it().post(ClientKind::WebRemix, "next", body, Auth::IfSignedIn).await?;
        Ok(pages::next(&v))
    }

    /// A radio for a seed track, seed first: 50 of the first 100 or so YTM has (`RDAMVM<id>`).
    /// YTM answers a seed with the same tracks every time, so the pick is what makes it vary.
    pub async fn radio(&self, video_id: &str) -> Result<Vec<Track>> {
        let radio = format!("RDAMVM{video_id}");
        let page = self.next_raw(Some(video_id), Some(&radio), Some(RADIO_PARAMS)).await?;
        let mut tracks = page.tracks;
        if let Some(continuation) = page.continuation {
            match self.up_next_more(&continuation).await {
                Ok(more) => tracks.extend(more.items),
                Err(e) => tracing::debug!("ytm: more of the radio for {video_id}: {e}"),
            }
        }
        Ok(mix(tracks, RADIO_LEN, &mut fastrand::Rng::new()))
    }

    /// A radio for a playlist or an album's playlist (`RDAMPL<id>`).
    pub async fn playlist_radio(&self, playlist_id: &str) -> Result<Vec<Track>> {
        let radio = format!("RDAMPL{playlist_id}");
        Ok(self.next_raw(None, Some(&radio), Some(RADIO_PARAMS)).await?.tracks)
    }

    /// Any radio/mix playlist id (an artist's `radio_id`, a home-feed mix…).
    pub async fn radio_id(&self, radio_id: &str) -> Result<Vec<Track>> {
        Ok(self.next_raw(None, Some(radio_id), Some(RADIO_PARAMS)).await?.tracks)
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
            p = self.next_raw(Some(video_id), Some(&automix), params.as_deref()).await?;
        }
        Ok(Page { items: p.tracks, continuation: p.continuation })
    }

    pub async fn up_next_more(&self, continuation: &str) -> Result<Page<Track>> {
        let body = json!({ "continuation": continuation, "isAudioOnly": true, "enablePersistentPlaylistPanel": true });
        let v = self.it().post(ClientKind::WebRemix, "next", body, Auth::IfSignedIn).await?;
        let p = pages::next(&v);
        Ok(Page { items: p.tracks, continuation: p.continuation })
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

    /// Full metadata for several videos in one request (`music/get_queue`).
    pub async fn tracks(&self, video_ids: &[&str]) -> Result<Vec<Track>> {
        if video_ids.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({ "videoIds": video_ids });
        let v = self.it().post(ClientKind::WebRemix, "music/get_queue", body, Auth::IfSignedIn).await?;
        Ok(pages::queue(&v))
    }

    /// YTM's own lyrics: synced lines when YTM has timed lyrics (they come from the Android
    /// app's client), else plain text. `None` when YTM has no lyrics for the track.
    pub async fn lyrics(&self, video_id: &str) -> Result<Option<Lyrics>> {
        let p = self.next_raw(Some(video_id), None, None).await?;
        let Some(id) = p.lyrics_id else {
            return Ok(None);
        };
        let body = json!({ "browseId": id });
        match self.it().post(ClientKind::AndroidMusic, "browse", body.clone(), Auth::Never).await {
            Ok(v) => {
                if let Some(l) = pages::lyrics(&v) {
                    return Ok(Some(l));
                }
            }
            Err(e) => tracing::debug!("ytm: timed lyrics for {video_id}: {e}"),
        }
        let v = self.it().post(ClientKind::WebRemix, "browse", body, Auth::Never).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_radio_differs_each_time_and_keeps_its_seed_first() {
        let pool: Vec<Track> = (0..100).chain(0..5).map(|i| Track::new(format!("id{i}"), "")).collect();
        let ids = |seed| -> Vec<String> {
            mix(pool.clone(), 50, &mut fastrand::Rng::with_seed(seed)).iter().map(|t| t.id.to_string()).collect()
        };
        let (a, b) = (ids(1), ids(2));
        for radio in [&a, &b] {
            assert_eq!(radio.len(), 50);
            assert_eq!(radio[0], "id0");
            assert_eq!(radio.iter().collect::<std::collections::HashSet<_>>().len(), 50, "a track repeats");
        }
        assert_ne!(a[1..11], b[1..11]);
        assert!(a.iter().any(|id| !b.contains(id)), "the same tracks in another order");
        assert!(mix(Vec::new(), 50, &mut fastrand::Rng::with_seed(1)).is_empty());
    }
}
