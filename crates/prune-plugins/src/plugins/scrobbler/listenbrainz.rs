//! ListenBrainz `submit-listens`: <https://listenbrainz.readthedocs.io/en/latest/users/api/core.html>

use super::{Listen, SubmitError};
use serde_json::{Value, json};
use std::time::Duration;

pub const DEFAULT_API_ROOT: &str = "https://api.listenbrainz.org/1/";
pub const MAX_BATCH: usize = 50;
/// Pear: `${APPLICATION_NAME} Desktop App`.
pub const MEDIA_PLAYER: &str = "Prune Desktop App";
pub const SUBMISSION_CLIENT: &str = "Prune Desktop App - Scrobbler Plugin";

/// Pear's `track_metadata`, with `additional_info` as Pear sends it.
pub fn track_metadata(l: &Listen) -> Value {
    let mut info = serde_json::Map::new();
    info.insert("media_player".into(), MEDIA_PLAYER.into());
    info.insert("submission_client".into(), SUBMISSION_CLIENT.into());
    info.insert("origin_url".into(), l.url.clone().into());
    if let Some(d) = l.duration {
        info.insert("duration".into(), d.into());
    }
    let mut m = serde_json::Map::new();
    m.insert("artist_name".into(), l.artist.clone().into());
    m.insert("track_name".into(), l.track.clone().into());
    if let Some(a) = l.album.as_ref().filter(|a| !a.is_empty()) {
        m.insert("release_name".into(), a.clone().into());
    }
    m.insert("additional_info".into(), Value::Object(info));
    Value::Object(m)
}

/// `playing_now`: one listen, no `listened_at`.
pub fn playing_now_body(l: &Listen) -> Value {
    json!({ "listen_type": "playing_now", "payload": [{ "track_metadata": track_metadata(l) }] })
}

/// `single` for one listen, `import` for a batch from the offline queue.
pub fn listens_body(listens: &[Listen]) -> Value {
    let kind = if listens.len() == 1 { "single" } else { "import" };
    let payload: Vec<Value> =
        listens.iter().map(|l| json!({ "listened_at": l.timestamp, "track_metadata": track_metadata(l) })).collect();
    json!({ "listen_type": kind, "payload": payload })
}

#[derive(Clone)]
pub struct ListenBrainz {
    pub http: reqwest::Client,
    pub root: String,
    pub token: String,
}

impl ListenBrainz {
    async fn submit(&self, body: Value) -> Result<(), SubmitError> {
        let mut url = self.root.clone();
        if !url.ends_with('/') {
            url.push('/');
        }
        url.push_str("submit-listens");
        let resp = self
            .http
            .post(url)
            .header("Authorization", format!("Token {}", self.token))
            .json(&body)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| SubmitError::Retry(e.to_string()))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let text = resp.text().await.unwrap_or_default();
        let msg = format!("ListenBrainz HTTP {status}: {text}");
        if status.is_server_error() || status.as_u16() == 429 {
            Err(SubmitError::Retry(msg))
        } else {
            Err(SubmitError::Drop(msg))
        }
    }

    pub async fn playing_now(&self, l: &Listen) -> Result<(), SubmitError> {
        self.submit(playing_now_body(l)).await
    }

    pub async fn listens(&self, listens: &[Listen]) -> Result<(), SubmitError> {
        if listens.is_empty() {
            return Ok(());
        }
        self.submit(listens_body(listens)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l() -> Listen {
        Listen {
            track: "Fade".into(),
            artist: "Kanye West".into(),
            album: Some("The Life of Pablo".into()),
            duration: Some(193),
            timestamp: 1443521965,
            url: "https://music.youtube.com/watch?v=abc".into(),
        }
    }

    #[test]
    fn single_matches_docs() {
        // The "single" example from the ListenBrainz API docs, plus Pear's additional_info.
        assert_eq!(
            listens_body(&[l()]),
            json!({
                "listen_type": "single",
                "payload": [{
                    "listened_at": 1443521965,
                    "track_metadata": {
                        "artist_name": "Kanye West",
                        "track_name": "Fade",
                        "release_name": "The Life of Pablo",
                        "additional_info": {
                            "media_player": "Prune Desktop App",
                            "submission_client": "Prune Desktop App - Scrobbler Plugin",
                            "origin_url": "https://music.youtube.com/watch?v=abc",
                            "duration": 193
                        }
                    }
                }]
            })
        );
    }

    #[test]
    fn playing_now_has_no_timestamp() {
        let b = playing_now_body(&Listen { album: None, duration: None, ..l() });
        assert_eq!(b["listen_type"], "playing_now");
        assert!(b["payload"][0].get("listened_at").is_none());
        assert!(b["payload"][0]["track_metadata"].get("release_name").is_none());
        assert!(b["payload"][0]["track_metadata"]["additional_info"].get("duration").is_none());
    }

    #[test]
    fn batches_are_imports() {
        let b = listens_body(&[l(), Listen { timestamp: 1443522000, ..l() }]);
        assert_eq!(b["listen_type"], "import");
        assert_eq!(b["payload"].as_array().unwrap().len(), 2);
        assert_eq!(b["payload"][1]["listened_at"], 1443522000);
    }
}
