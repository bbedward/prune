//! Writes: likes and playlist edits (our InnerTube client, signed in only).

use crate::innertube::{Auth, ClientKind};
use crate::parse::pages;
use crate::{Error, Result, Ytm};
use prune_core::LikeStatus;
use serde_json::{Value, json};

/// Pages of a playlist to scan for items to remove.
const MAX_REMOVE_PAGES: usize = 50;

pub(crate) fn rate_request(video_id: &str, like: LikeStatus) -> (&'static str, Value) {
    let endpoint = match like {
        LikeStatus::Like => "like/like",
        LikeStatus::Dislike => "like/dislike",
        LikeStatus::Indifferent => "like/removelike",
    };
    (endpoint, json!({ "target": { "videoId": video_id } }))
}

pub(crate) fn add_body(playlist_id: &str, video_ids: &[&str]) -> Value {
    let actions: Vec<Value> = video_ids
        .iter()
        .map(|v| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": v, "dedupeOption": "DEDUPE_OPTION_SKIP" }))
        .collect();
    json!({ "playlistId": bare_playlist_id(playlist_id), "actions": actions })
}

pub(crate) fn remove_body(playlist_id: &str, items: &[(String, String)]) -> Value {
    let actions: Vec<Value> = items
        .iter()
        .map(|(vid, set)| json!({ "action": "ACTION_REMOVE_VIDEO", "removedVideoId": vid, "setVideoId": set }))
        .collect();
    json!({ "playlistId": bare_playlist_id(playlist_id), "actions": actions })
}

pub(crate) fn create_body(title: &str, video_ids: &[&str]) -> Value {
    let mut b = json!({ "title": title, "description": "", "privacyStatus": "PRIVATE" });
    if !video_ids.is_empty() {
        b["videoIds"] = json!(video_ids);
    }
    b
}

fn bare_playlist_id(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

impl Ytm {
    async fn write(&self, endpoint: &str, body: Value) -> Result<Value> {
        let v = self
            .it()
            .post(ClientKind::WebRemix, endpoint, body, Auth::Required)
            .await?;
        pages::write_ok(&v).map_err(|s| Error::Http {
            status: 200,
            message: format!("{endpoint}: {s}"),
        })?;
        Ok(v)
    }

    /// Like, dislike, or clear the rating of a video.
    pub async fn rate(&self, video_id: &str, like: LikeStatus) -> Result<()> {
        let (endpoint, body) = rate_request(video_id, like);
        self.write(endpoint, body).await.map(drop)
    }

    /// Appends videos to one of the user's playlists (videos already in it are skipped).
    pub async fn add_to_playlist(&self, playlist_id: &str, video_ids: &[&str]) -> Result<()> {
        if video_ids.is_empty() {
            return Ok(());
        }
        self.write("browse/edit_playlist", add_body(playlist_id, video_ids))
            .await
            .map(drop)
    }

    /// Removes every occurrence of the videos from one of the user's playlists. YTM removes by
    /// playlist item (`setVideoId`), so this reads the playlist first.
    pub async fn remove_from_playlist(&self, playlist_id: &str, video_ids: &[&str]) -> Result<()> {
        if video_ids.is_empty() {
            return Ok(());
        }
        let id = bare_playlist_id(playlist_id);
        let mut body = json!({ "browseId": format!("VL{id}") });
        let mut items = Vec::new();
        for _ in 0..MAX_REMOVE_PAGES {
            let v = self
                .it()
                .post(ClientKind::WebRemix, "browse", body, Auth::Required)
                .await?;
            let (pairs, next) = pages::set_video_ids(&v);
            items.extend(
                pairs
                    .into_iter()
                    .filter(|(vid, _)| video_ids.contains(&vid.as_str())),
            );
            match next {
                Some(c) => body = json!({ "continuation": c }),
                None => break,
            }
        }
        if items.is_empty() {
            return Err(Error::NotFound(format!(
                "none of the videos are in playlist {id} (or it isn't yours)"
            )));
        }
        self.write("browse/edit_playlist", remove_body(id, &items))
            .await
            .map(drop)
    }

    /// Creates a private playlist, optionally with videos, and returns its id.
    pub async fn create_playlist(&self, title: &str, video_ids: &[&str]) -> Result<String> {
        let v = self
            .write("playlist/create", create_body(title, video_ids))
            .await?;
        pages::created_playlist_id(&v)
            .ok_or_else(|| Error::Parse("playlist/create: no playlistId".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_shapes() {
        assert_eq!(
            rate_request("abc", LikeStatus::Like),
            ("like/like", json!({"target": {"videoId": "abc"}}))
        );
        assert_eq!(rate_request("abc", LikeStatus::Dislike).0, "like/dislike");
        assert_eq!(
            rate_request("abc", LikeStatus::Indifferent).0,
            "like/removelike"
        );
    }

    #[test]
    fn playlist_edit_shapes() {
        let b = add_body("VLPLx", &["a", "b"]);
        assert_eq!(b["playlistId"], "PLx");
        assert_eq!(
            b["actions"][1],
            json!({"action": "ACTION_ADD_VIDEO", "addedVideoId": "b", "dedupeOption": "DEDUPE_OPTION_SKIP"})
        );
        let r = remove_body("PLx", &[("a".into(), "SET1".into())]);
        assert_eq!(
            r["actions"][0],
            json!({"action": "ACTION_REMOVE_VIDEO", "removedVideoId": "a", "setVideoId": "SET1"})
        );
        let c = create_body("Mix", &["a"]);
        assert_eq!(
            c,
            json!({"title": "Mix", "description": "", "privacyStatus": "PRIVATE", "videoIds": ["a"]})
        );
        assert!(create_body("Empty", &[]).get("videoIds").is_none());
    }

    #[tokio::test]
    async fn writes_need_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let ytm = Ytm::new(dir.path());
        assert!(matches!(
            ytm.rate("x", LikeStatus::Like).await,
            Err(Error::NotSignedIn)
        ));
        assert!(matches!(
            ytm.add_to_playlist("PL", &["x"]).await,
            Err(Error::NotSignedIn)
        ));
        assert!(matches!(
            ytm.remove_from_playlist("PL", &["x"]).await,
            Err(Error::NotSignedIn)
        ));
        assert!(matches!(
            ytm.create_playlist("t", &[]).await,
            Err(Error::NotSignedIn)
        ));
        assert!(matches!(ytm.library_songs().await, Err(Error::NotSignedIn)));
        assert!(ytm.account().await.is_none());
        assert!(!ytm.is_signed_in().await);
    }
}
