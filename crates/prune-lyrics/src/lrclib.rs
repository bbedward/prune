//! LRCLIB: the track's exact signature first, then a title search scored by match, sync and
//! length. Ported from `lrclib.go`.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::lrc::{MAX_LINES, parse_lrc};
use crate::lyricsfile::parse_lyricsfile;
use crate::providers::{Http, nullable, q};
use crate::types::{Lyrics, Request, to_ms};

const LRCLIB_GET_URL: &str = "https://lrclib.net/api/get";
const LRCLIB_SEARCH_URL: &str = "https://lrclib.net/api/search";

#[derive(Deserialize, Serialize, Default, Clone, Debug)]
pub(crate) struct LrclibRecord {
    #[serde(rename = "trackName", default, deserialize_with = "nullable")]
    pub track_name: String,
    #[serde(rename = "artistName", default, deserialize_with = "nullable")]
    pub artist_name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub duration: f64,
    #[serde(default, deserialize_with = "nullable")]
    pub instrumental: bool,
    #[serde(rename = "hasWordSync", default, deserialize_with = "nullable")]
    pub has_word_sync: bool,
    #[serde(rename = "plainLyrics", default, deserialize_with = "nullable")]
    pub plain_lyrics: String,
    #[serde(rename = "syncedLyrics", default, deserialize_with = "nullable")]
    pub synced_lyrics: String,
    #[serde(default, deserialize_with = "nullable")]
    pub lyricsfile: String,
}

/// /api/get prefers sync only among records with the track's exact signature, and the same song
/// is published under many. A plain or missing answer gets a title search instead.
pub(crate) async fn fetch(http: &Http, req: &Request) -> Result<Lyrics, Error> {
    let exact: Option<LrclibRecord> = match http
        .get_json(
            LRCLIB_GET_URL,
            &req.query("track_name", "artist_name", "album_name", "duration"),
            Duration::from_secs(8),
        )
        .await
    {
        Ok(record) => record,
        Err(e) if e.is_not_found() => None,
        Err(e) => return Err(e),
    };
    if let Some(exact) = &exact
        && (exact.instrumental || exact.tier() > 0)
    {
        return decode_lrclib(exact.clone());
    }
    // A failed search is an error even with a plain record in hand, a cached plain answer never upgrades.
    let records: Vec<LrclibRecord> =
        http.get_json(LRCLIB_SEARCH_URL, &q(&[("track_name", &req.title)]), Duration::from_secs(8)).await?;
    match (lrclib_best(&records, req), exact) {
        (Some(best), exact) if exact.is_none() || best.tier() > 0 => decode_lrclib(best.clone()),
        (_, Some(exact)) => decode_lrclib(exact),
        _ => Err(Error::NotFound),
    }
}

/// Search pads results with other songs, other artists and other cuts of the same recording.
pub(crate) fn lrclib_best<'a>(records: &'a [LrclibRecord], req: &Request) -> Option<&'a LrclibRecord> {
    let mut best: Option<&LrclibRecord> = None;
    for record in records {
        let artists = record.artists();
        if !req.matches_duration(record.seconds()) || !req.matches_track(&record.track_name, &artists) {
            continue;
        }
        if best.is_none_or(|b| record.outranks(b, req)) {
            best = Some(record);
        }
    }
    best
}

impl LrclibRecord {
    /// Within a sync tier the closest duration wins, a record timed for another cut drifts.
    fn outranks(&self, other: &LrclibRecord, req: &Request) -> bool {
        if self.tier() != other.tier() {
            return self.tier() > other.tier();
        }
        req.duration_gap(self.seconds()) < req.duration_gap(other.seconds())
    }

    fn tier(&self) -> i32 {
        if self.has_word_sync {
            2
        } else if !self.synced_lyrics.is_empty() {
            1
        } else {
            0
        }
    }

    fn seconds(&self) -> i64 {
        self.duration.round() as i64
    }

    /// YouTube's auto-generated channels are "<artist> - Topic", uploads scraped from them keep it.
    fn artists(&self) -> Vec<&str> {
        let name = self.artist_name.strip_suffix(" - Topic").unwrap_or(&self.artist_name);
        name.split([',', ';', '/', '&', '\0']).filter(|s| !s.is_empty()).collect()
    }

    fn stamp(&self, mut lyrics: Lyrics) -> Lyrics {
        if lyrics.duration_ms == 0 {
            lyrics.duration_ms = to_ms(self.duration);
        }
        lyrics
    }
}

pub(crate) fn decode_lrclib(record: LrclibRecord) -> Result<Lyrics, Error> {
    if record.instrumental {
        return Ok(Lyrics { instrumental: true, ..Default::default() });
    }
    let mut lyricsfile_err = None;
    if !record.lyricsfile.is_empty() {
        match parse_lyricsfile(record.lyricsfile.as_bytes()) {
            Ok(parsed) if !parsed.is_empty() => return Ok(record.stamp(parsed)),
            Ok(_) => {}
            Err(e) => lyricsfile_err = Some(e),
        }
    }
    let mut parsed = parse_lrc(record.synced_lyrics.as_bytes())?;
    if parsed.plain.is_empty() {
        if record.plain_lyrics.matches('\n').count() + 1 > MAX_LINES {
            return Err(Error::TooLarge);
        }
        parsed.plain = record.plain_lyrics.clone();
    }
    if parsed.is_empty()
        && let Some(e) = lyricsfile_err
    {
        return Err(e);
    }
    Ok(record.stamp(parsed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::tests::{Reply, serve};
    use parking_lot::Mutex;
    use std::sync::Arc;

    fn record(track: &str, artist: &str, duration: f64, synced: &str) -> LrclibRecord {
        LrclibRecord {
            track_name: track.into(),
            artist_name: artist.into(),
            duration,
            synced_lyrics: synced.into(),
            ..Default::default()
        }
    }

    async fn stub(
        exact: Option<LrclibRecord>,
        records: Vec<LrclibRecord>,
        search_status: u16,
    ) -> (Arc<Http>, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let origin = serve(Arc::new(move |s| {
            seen.lock().push(s.path.clone());
            if s.path == "/api/get" {
                return match &exact {
                    Some(exact) => Reply::ok(serde_json::to_vec(exact).unwrap()),
                    None => Reply { status: 404, headers: Vec::new(), body: b"null".to_vec() },
                };
            }
            Reply { status: search_status.max(200), headers: Vec::new(), body: serde_json::to_vec(&records).unwrap() }
        }))
        .await;
        let http = Arc::new(Http::new(""));
        *http.origin.lock() = Some(origin);
        (http, calls)
    }

    #[test]
    fn a_cover_only_matches_its_own_artist() {
        const ORIGINAL: &str = "Guns N' Roses";
        let title = "Knockin' On Heaven's Door";
        let cases = [
            ("Guns N' Roses Tribute Band", title, "", vec![ORIGINAL], None),
            (
                "Guns N' Roses Tribute Band",
                title,
                "",
                vec![ORIGINAL, "Guns N' Roses Tribute Band"],
                Some("Guns N' Roses Tribute Band"),
            ),
            ("bob riffle", "Guns N' Roses - Knockin' On Heaven's Door (Cover)", "", vec![ORIGINAL], None),
            ("bob riffle", "Guns N' Roses - Knockin' On Heaven's Door", "", vec![ORIGINAL], Some(ORIGINAL)),
            (
                "Pistols & Clovers",
                title,
                "A Tribute to Guns N' Roses",
                vec!["Pistols & Clovers"],
                Some("Pistols & Clovers"),
            ),
            (ORIGINAL, title, "", vec![ORIGINAL], Some(ORIGINAL)),
        ];
        for (artist, song, album, records, want) in cases {
            let req = Request { album: album.into(), duration: Duration::from_secs(336), ..Request::new(artist, song) };
            let records: Vec<_> = records.iter().map(|by| record(title, by, 336.0, "[00:31]Mama")).collect();
            let best = lrclib_best(&records, &req).map(|r| r.artist_name.as_str());
            assert_eq!(best, want, "{artist} - {song}");
        }
    }

    #[tokio::test]
    async fn searches_when_the_exact_signature_is_plain() {
        let req = Request {
            artist: "Anjan Dutta".into(),
            title: "2441139 (Bela Bose)".into(),
            album: "YouTube Music".into(),
            duration: Duration::from_secs(312),
            ..Default::default()
        };
        let plain = LrclibRecord {
            track_name: "2441139 (bela Bose)".into(),
            artist_name: "Anjan Dutta, Neel Dutta, Sovan Mukherjee".into(),
            duration: 312.0,
            plain_lyrics: "Chakrita ami peye gechi".into(),
            ..Default::default()
        };
        let records = vec![
            plain.clone(),
            record("Bela Bose", "Someone Else", 311.0, "[00:22.20]Other song"),
            record("2441139 (Bela Bose)", "Anjan Dutta", 318.0, "[00:22.20]Farther cut"),
            record("2441139 (bela Bose)", "Anjan Dutta; Neel Dutta; Sovan Mukherjee", 311.0, "[00:22.20]Closest cut"),
            record("2441139 (Bela Bose)", "Anjan Dutt", 303.0, "[00:22.20]Short cut"),
        ];
        for exact in [Some(plain.clone()), None] {
            let (http, calls) = stub(exact, records.clone(), 0).await;
            let got = fetch(&http, &req).await.unwrap();
            assert!(got.synced.len() == 1 && got.synced[0].text == "Closest cut", "got {got:?}");
            let calls = calls.lock();
            assert!(calls.len() == 2 && calls[1] == "/api/search", "calls = {calls:?}");
        }

        // A synced signature skips the search.
        let (http, calls) = stub(Some(records[3].clone()), records.clone(), 0).await;
        let got = fetch(&http, &req).await.unwrap();
        assert!(calls.lock().len() == 1 && got.synced[0].text == "Closest cut");

        // A plain signature outranks plain search results.
        let (http, _) = stub(Some(plain.clone()), records[..2].to_vec(), 0).await;
        assert_eq!(fetch(&http, &req).await.unwrap().plain, plain.plain_lyrics);

        // A failed search is not answered with the plain signature.
        let (http, _) = stub(Some(plain.clone()), Vec::new(), 503).await;
        assert_eq!(fetch(&http, &req).await.unwrap_err(), Error::Status(503));
    }

    #[test]
    fn best_ignores_topic_channel_suffix() {
        let req = Request {
            artist: "Alexandria".into(),
            title: "The Fool".into(),
            duration: Duration::from_secs(175),
            ..Default::default()
        };
        let records = vec![record("The Fool", "Alexandria - Topic", 175.0, "[00:00.81]line")];
        assert!(lrclib_best(&records, &req).is_some(), "topic channel upload was rejected");
    }

    #[test]
    fn best_prefers_word_sync_then_duration() {
        let mut req = Request {
            artist: "Artist".into(),
            title: "Track".into(),
            duration: Duration::from_secs(200),
            ..Default::default()
        };
        let records = vec![
            record("Track", "Artist", 200.0, "[00:01.00]line"),
            LrclibRecord { has_word_sync: true, ..record("Track", "Artist", 206.0, "[00:01.00]line") },
            LrclibRecord { has_word_sync: true, ..record("Track", "Artist", 204.0, "[00:01.00]line") },
        ];
        assert_eq!(lrclib_best(&records, &req).unwrap().duration, 204.0);
        req.duration = Duration::ZERO;
        assert_eq!(lrclib_best(&records, &req).unwrap().duration, 206.0);
    }

    #[test]
    fn plain_lyrics_line_limit() {
        let err = decode_lrclib(LrclibRecord { plain_lyrics: "line\n".repeat(MAX_LINES + 1), ..Default::default() })
            .unwrap_err();
        assert_eq!(err, Error::TooLarge);
    }
}
