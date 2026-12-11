//! YouTube Music: the song's lyrics tab, timed per line through the mobile client.
//! Ported from `youtubemusic.go`. With [`Request::video_id`] set, the search is skipped.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Error;
use crate::lrc::MAX_LINES;
use crate::providers::{Http, decode_json, nullable};
use crate::script::{is_han, is_hangul, is_hiragana, is_katakana};
use crate::types::{Line, Lyrics, Request, milliseconds, sort_lines};

const YOUTUBE_MUSIC_API: &str = "https://music.youtube.com/youtubei/v1/";
const YOUTUBE_SONGS_ONLY: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
const YOUTUBE_LYRICS_TAB: &str = "MUSIC_PAGE_TYPE_TRACK_LYRICS";

const YOUTUBE_SONGS: &str = "contents.tabbedSearchResultsRenderer.tabs.tabRenderer.content.sectionListRenderer.contents.musicShelfRenderer.contents.musicResponsiveListItemRenderer";
const YOUTUBE_TABS: &str =
    "contents.singleColumnMusicWatchNextResultsRenderer.tabbedRenderer.watchNextTabbedResultsRenderer.tabs.tabRenderer";
const YOUTUBE_ROWS: &str =
    "contents.elementRenderer.newElement.type.componentType.model.timedLyricsModel.lyricsData.timedLyricsData";

const YOUTUBE_COLUMNS: &str = "flexColumns.musicResponsiveListItemFlexColumnRenderer";
const YOUTUBE_BROWSE: &str = "endpoint.browseEndpoint";

fn youtube_runs() -> String {
    format!("{YOUTUBE_COLUMNS}.text.runs.text")
}

fn youtube_page_type() -> String {
    format!("{YOUTUBE_BROWSE}.browseEndpointContextSupportedConfigs.browseEndpointContextMusicConfig.pageType")
}

#[derive(Serialize, Clone)]
struct YoutubeClient {
    #[serde(rename = "clientName")]
    name: String,
    #[serde(rename = "clientVersion")]
    version: String,
    hl: String,
}

#[derive(Serialize, Clone)]
struct YoutubeContext {
    client: YoutubeClient,
}

#[derive(Serialize)]
struct YoutubeRequest {
    context: YoutubeContext,
    #[serde(skip_serializing_if = "String::is_empty")]
    query: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    params: String,
    #[serde(rename = "videoId", skip_serializing_if = "String::is_empty")]
    video_id: String,
    #[serde(rename = "browseId", skip_serializing_if = "String::is_empty")]
    browse_id: String,
}

/// Only the mobile client gets timed lyrics.
fn youtube_mobile() -> YoutubeContext {
    YoutubeContext {
        client: YoutubeClient { name: "ANDROID_MUSIC".into(), version: "7.21.50".into(), hl: "en".into() },
    }
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct YoutubeLine {
    #[serde(rename = "lyricLine", default, deserialize_with = "nullable")]
    pub text: String,
    #[serde(rename = "cueRange", default)]
    pub cue: Option<YoutubeCue>,
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct YoutubeCue {
    #[serde(rename = "startTimeMilliseconds", default, deserialize_with = "nullable")]
    pub start: String,
    #[serde(rename = "endTimeMilliseconds", default, deserialize_with = "nullable")]
    pub end: String,
}

/// Today's UTC date as YYYYMMDD, for the web client's version.
fn utc_date() -> String {
    let days = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400) as i64;
    // Howard Hinnant's civil_from_days.
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}")
}

pub(crate) async fn fetch(http: &Http, req: &Request) -> Result<Lyrics, Error> {
    let web = YoutubeContext {
        client: YoutubeClient {
            name: "WEB_REMIX".into(),
            version: format!("1.{}.01.00", utc_date()),
            hl: youtube_language(req).into(),
        },
    };

    // Prune knows the video it is playing, so only a request without one searches.
    let (video_id, seconds) = if !req.video_id.is_empty() {
        (req.video_id.clone(), req.seconds())
    } else {
        let search = youtube(
            http,
            "search",
            &format!("{YOUTUBE_SONGS}(playlistItemData.videoId,{})", youtube_runs()),
            YoutubeRequest {
                context: web.clone(),
                query: format!("{} {}", req.title, req.artist),
                params: YOUTUBE_SONGS_ONLY.into(),
                video_id: String::new(),
                browse_id: String::new(),
            },
        )
        .await?;
        youtube_video_id(&search, req)
    };
    if video_id.is_empty() {
        return Err(Error::NotFound);
    }

    let next = youtube(
        http,
        "next",
        &format!("{YOUTUBE_TABS}(unselectable,{YOUTUBE_BROWSE}(browseId,browseEndpointContextSupportedConfigs))"),
        YoutubeRequest {
            context: web,
            query: String::new(),
            params: String::new(),
            video_id,
            browse_id: String::new(),
        },
    )
    .await?;
    let lyrics_id = youtube_lyrics_id(&next);
    if lyrics_id.is_empty() {
        return Err(Error::NotFound);
    }

    let page = youtube(
        http,
        "browse",
        YOUTUBE_ROWS,
        YoutubeRequest {
            context: youtube_mobile(),
            query: String::new(),
            params: String::new(),
            video_id: String::new(),
            browse_id: lyrics_id,
        },
    )
    .await?;
    let found = dig(&page, YOUTUBE_ROWS);
    let Some(first) = found.first() else { return Err(Error::NotFound) };
    let rows: Vec<YoutubeLine> =
        serde_json::from_value((*first).clone()).map_err(|e| Error::InvalidResponse(e.to_string()))?;
    let mut lyrics = decode_youtube_music(&rows)?;
    if lyrics.duration_ms == 0 {
        lyrics.duration_ms = seconds * 1000;
    }
    Ok(lyrics)
}

async fn youtube(http: &Http, endpoint: &str, fields: &str, body: YoutubeRequest) -> Result<Value, Error> {
    let data = serde_json::to_vec(&body).map_err(|e| Error::InvalidResponse(e.to_string()))?;
    // The lyrics page alone is over MAX_SOURCE_BYTES without a field mask.
    let response = http
        .post_json(
            &format!("{YOUTUBE_MUSIC_API}{endpoint}?prettyPrint=false"),
            data,
            &[("X-Goog-FieldMask", fields)],
            Duration::from_secs(4),
        )
        .await?;
    decode_json(&response)
}

/// Search lists music videos with intro footage next to the album track, so the closest length wins.
pub(crate) fn youtube_video_id(search: &Value, req: &Request) -> (String, i64) {
    let (mut best_id, mut best_seconds) = (String::new(), 0);
    for song in dig(search, YOUTUBE_SONGS) {
        let columns = dig(song, YOUTUBE_COLUMNS);
        if columns.len() < 2 {
            continue;
        }
        let title = dig_strings(columns[0], "text.runs.text").concat();
        let details = dig_strings(columns[1], "text.runs.text");
        let video_id = dig_string(song, "playlistItemData.videoId");
        let seconds = youtube_seconds(&details);
        let artists = youtube_artists(&details);
        if video_id.is_empty() || !req.matches_duration(seconds) || !req.matches_track(&title, &artists) {
            continue;
        }
        if best_id.is_empty() || req.duration_gap(seconds) < req.duration_gap(best_seconds) {
            best_id = video_id;
            best_seconds = seconds;
        }
    }
    (best_id, best_seconds)
}

/// Search localizes names: with hl=en 米津玄師 comes back as "Kenshi Yonezu" and 아이유 as "IU".
fn youtube_language(req: &Request) -> &'static str {
    for c in req.artist.chars().chain(req.title.chars()) {
        if is_hangul(c) {
            return "ko";
        }
        if is_han(c) || is_hiragana(c) || is_katakana(c) {
            return "ja";
        }
    }
    "en"
}

/// A song's details read "Kygo", " & ", "Zak Abel", " • ", album, " • ", "3:19".
fn youtube_artists(details: &[String]) -> Vec<&str> {
    let end = details.iter().position(|d| d == " • ").unwrap_or(details.len());
    details[..end].iter().map(String::as_str).collect()
}

fn youtube_seconds(details: &[String]) -> i64 {
    details.last().and_then(|d| clock_seconds(d)).unwrap_or(0)
}

pub(crate) fn youtube_lyrics_id(next: &Value) -> String {
    for tab in dig(next, YOUTUBE_TABS) {
        if dig_string(tab, &youtube_page_type()) == YOUTUBE_LYRICS_TAB && dig(tab, "unselectable").is_empty() {
            return dig_string(tab, &format!("{YOUTUBE_BROWSE}.browseId"));
        }
    }
    String::new()
}

fn clock_seconds(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut total = 0i64;
    for part in parts {
        let value: i64 = part.parse().ok()?;
        if value < 0 {
            return None;
        }
        total = total * 60 + value;
    }
    Some(total)
}

pub(crate) fn decode_youtube_music(rows: &[YoutubeLine]) -> Result<Lyrics, Error> {
    if rows.len() > MAX_LINES {
        return Err(Error::TooLarge);
    }
    let plain: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
    let mut synced: Vec<Line> = rows.iter().filter_map(YoutubeLine::line).collect();
    let mut result = Lyrics { plain: plain.join("\n"), ..Default::default() };
    if synced.len() == rows.len() {
        sort_lines(&mut synced);
        result.synced = synced;
    }
    Ok(result)
}

impl YoutubeLine {
    fn line(&self) -> Option<Line> {
        let cue = self.cue.as_ref()?;
        let start: i64 = cue.start.parse().ok()?;
        let end: i64 = cue.end.parse().ok()?;
        Some(Line { start: milliseconds(start), end: milliseconds(end), text: self.text.clone(), ..Default::default() })
    }
}

/// Reads a path the way a field mask does, stepping into every element of an array on the way.
pub(crate) fn dig<'a>(data: &'a Value, path: &str) -> Vec<&'a Value> {
    let mut values = vec![data];
    for key in path.split('.') {
        let mut next = Vec::new();
        for value in values {
            let items: Vec<&Value> = match value {
                Value::Array(items) => items.iter().collect(),
                other => vec![other],
            };
            for item in items {
                if let Value::Object(object) = item
                    && let Some(found) = object.get(key)
                {
                    next.push(found);
                }
            }
        }
        values = next;
    }
    values
}

fn dig_strings(data: &Value, path: &str) -> Vec<String> {
    dig(data, path).into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
}

fn dig_string(data: &Value, path: &str) -> String {
    dig_strings(data, path).into_iter().next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_matching_song() {
        let song = |id: &str, title: &str, artist: &str, length: &str| {
            format!(
                r#"{{"musicResponsiveListItemRenderer":{{"playlistItemData":{{"videoId":"{id}"}},"flexColumns":[{{"musicResponsiveListItemFlexColumnRenderer":{{"text":{{"runs":[{{"text":{t}}}]}}}}}},{{"musicResponsiveListItemFlexColumnRenderer":{{"text":{{"runs":[{{"text":"{artist}"}},{{"text":" • "}},{{"text":{t}}},{{"text":" • "}},{{"text":"{length}"}}]}}}}}}]}}}}"#,
                t = serde_json::to_string(title).unwrap()
            )
        };
        let search: Value = serde_json::from_str(&format!(
            r#"{{"contents":{{"tabbedSearchResultsRenderer":{{"tabs":[{{"tabRenderer":{{"content":{{"sectionListRenderer":{{"contents":[{{"musicShelfRenderer":{{"contents":[{},{},{},{},{}]}}}}]}}}}}}}}]}}}}}}"#,
            song("", r#"Dat New "New""#, "Kid Cudi", "4:15"),
            song("cudizone", "Cudi Zone", "Kid Cudi", "4:20"),
            song("remix", "Dat new new (Remix)", "DCG", "4:15"),
            song("video", r#"Dat New "New""#, "Kid Cudi", "4:21"),
            song("original", r#"Dat New "New""#, "Kid Cudi", "4:15"),
        ))
        .unwrap();
        let req = Request {
            title: r#"Kid Cudi - Dat New "New" (Dirty)"#.into(),
            artist: "Fool's Gold Records".into(),
            duration: Duration::from_secs(255),
            ..Default::default()
        };
        assert_eq!(youtube_video_id(&search, &req), ("original".to_string(), 255));

        let next: Value = serde_json::from_str(r#"{"contents":{"singleColumnMusicWatchNextResultsRenderer":{"tabbedRenderer":{"watchNextTabbedResultsRenderer":{"tabs":[{"tabRenderer":{}},{"tabRenderer":{"unselectable":true,"endpoint":{"browseEndpoint":{"browseId":"MPLYt_none","browseEndpointContextSupportedConfigs":{"browseEndpointContextMusicConfig":{"pageType":"MUSIC_PAGE_TYPE_TRACK_LYRICS"}}}}}}]}}}}}"#).unwrap();
        assert_eq!(youtube_lyrics_id(&next), "", "followed an unavailable lyrics tab");
    }

    #[test]
    fn timing() {
        let mut rows: Vec<YoutubeLine> = serde_json::from_str(r#"[{"lyricLine":"Hello","cueRange":{"startTimeMilliseconds":"1500","endTimeMilliseconds":"3000"}},{"lyricLine":"world","cueRange":{"startTimeMilliseconds":"3000","endTimeMilliseconds":"4500"}}]"#).unwrap();
        let got = decode_youtube_music(&rows).unwrap();
        let want = vec![
            Line { start: 1.5, end: 3.0, text: "Hello".into(), ..Default::default() },
            Line { start: 3.0, end: 4.5, text: "world".into(), ..Default::default() },
        ];
        assert_eq!(got.synced, want);
        assert_eq!(got.plain, "Hello\nworld");
        rows[1].cue = None;
        let got = decode_youtube_music(&rows).unwrap();
        assert!(got.synced.is_empty() && got.plain == "Hello\nworld", "partly timed lyrics kept their timing");
    }

    #[test]
    fn date() {
        let d = utc_date();
        assert_eq!(d.len(), 8);
        assert!(d.starts_with("20"));
    }
}
