//! Unison: community-submitted TTML, LRC or plain lyrics, credited to the submitter.
//! Ported from `unison.go`.

use std::time::Duration;

use serde::Deserialize;

use crate::error::Error;
use crate::lrc::parse_lrc;
use crate::providers::{Http, nullable};
use crate::ttml::parse_ttml;
use crate::types::{Attribution, Lyrics, Request};

pub(crate) const UNISON_SITE: &str = "https://unison.betterlyrics.org";

#[derive(Deserialize, Default, Clone)]
pub(crate) struct UnisonSubmitter {
    #[serde(rename = "keyId", default, deserialize_with = "nullable")]
    pub key_id: String,
    #[serde(rename = "displayName", default, deserialize_with = "nullable")]
    pub display_name: String,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct UnisonLyric {
    #[serde(default, deserialize_with = "nullable")]
    pub lyrics: String,
    #[serde(default, deserialize_with = "nullable")]
    pub format: String,
    #[serde(rename = "videoId", default, deserialize_with = "nullable")]
    pub video_id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub submitter: UnisonSubmitter,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct UnisonResponse {
    #[serde(default, deserialize_with = "nullable")]
    pub data: UnisonLyric,
}

pub(crate) async fn fetch(http: &Http, req: &Request) -> Result<Lyrics, Error> {
    let query = req.query("song", "artist", "album", "duration");
    let payload: UnisonResponse =
        http.get_json(&format!("{UNISON_SITE}/lyrics"), &query, Duration::from_secs(8)).await?;
    decode_unison(payload)
}

pub(crate) fn decode_unison(payload: UnisonResponse) -> Result<Lyrics, Error> {
    let data = payload.data;
    let mut lyrics =
        if data.format == "ttml" { parse_ttml(data.lyrics.as_bytes())? } else { parse_lrc(data.lyrics.as_bytes())? };
    lyrics.credit = data.credit();
    Ok(lyrics)
}

/// Go's url.PathEscape.
fn path_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b'$'
            | b'&'
            | b'+'
            | b','
            | b':'
            | b'='
            | b'@' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl UnisonLyric {
    fn credit(&self) -> Attribution {
        let mut credit = Attribution::default();
        if !self.video_id.is_empty() {
            credit.url = format!("{UNISON_SITE}/song/{}", path_escape(&self.video_id));
        }
        if self.submitter.display_name.is_empty() {
            return credit;
        }
        credit.contributor = self.submitter.display_name.clone();
        if !self.submitter.key_id.is_empty() {
            credit.contributor_url = format!("{UNISON_SITE}/curator/{}", path_escape(&self.submitter.key_id));
        }
        credit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{isolate, stub};
    use crate::types::Provider;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn credits_submitter_fresh_and_cached() {
        let payload: UnisonResponse = serde_json::from_str(r#"{"success":true,"data":{"videoId":"J7p4bzqLvCw","lyrics":"[00:01.00]line","format":"lrc","submitter":{"keyId":"542d18","displayName":"omnyx<b>"}}}"#).unwrap();
        let client = isolate();
        let fetches = Arc::new(AtomicUsize::new(0));
        let counter = fetches.clone();
        stub(
            &client,
            Arc::new(move |_, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                let payload = payload.clone();
                Box::pin(async move { decode_unison(payload) })
            }),
        );
        let want = Attribution {
            name: "Unison".into(),
            url: "https://unison.betterlyrics.org/song/J7p4bzqLvCw".into(),
            text: "Lyrics from Unison".into(),
            contributor: "omnyx".into(),
            contributor_url: "https://unison.betterlyrics.org/curator/542d18".into(),
        };
        let req = Request {
            artist: "Artist".into(),
            title: "Track".into(),
            providers: Some(vec![Provider::UNISON]),
            ..Default::default()
        };
        for cached in [false, true] {
            let result = client.lookup(&req).await.unwrap();
            assert!(
                result.cached == cached && result.attribution == want,
                "cached={cached} attribution={:?}",
                result.attribution
            );
            let body = serde_json::to_string(&result).unwrap();
            assert_eq!(body.matches("\"attribution\"").count(), 1, "raw credit leaked into the result: {body}");
        }
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
    }
}
