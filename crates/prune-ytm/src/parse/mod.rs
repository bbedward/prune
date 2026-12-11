//! Parsers for the raw InnerTube JSON. They are our own (ytmusicapi was the reference for shapes).
//! They are lenient: a renderer that doesn't look right is skipped, not an error.

pub mod browse;
pub mod items;
pub mod pages;

use prune_core::{ArtistRef, Thumbnail, TrackKind};
use serde_json::Value;

/// Text of a `{runs: [..]}` or `{simpleText}` object.
pub fn text(v: &Value) -> String {
    if let Some(s) = v["simpleText"].as_str() {
        return s.to_owned();
    }
    v["runs"]
        .as_array()
        .map(|runs| runs.iter().filter_map(|r| r["text"].as_str()).collect())
        .unwrap_or_default()
}

pub fn opt_text(v: &Value) -> Option<String> {
    let t = text(v);
    (!t.is_empty()).then_some(t)
}

pub fn runs(v: &Value) -> &[Value] {
    v["runs"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Thumbnails under any of the shapes YTM uses (`musicThumbnailRenderer`, `croppedSquareThumbnailRenderer`,
/// a bare `thumbnail`, or the `thumbnails` array itself).
pub fn thumbnails(v: &Value) -> Vec<Thumbnail> {
    let arr = find_key(v, "thumbnails").and_then(Value::as_array);
    arr.map(|a| {
        a.iter()
            .filter_map(|t| {
                Some(Thumbnail {
                    url: t["url"].as_str()?.to_owned(),
                    width: t["width"].as_u64().unwrap_or(0) as u32,
                    height: t["height"].as_u64().unwrap_or(0) as u32,
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The first value for `key`, depth first.
pub fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => {
            if let Some(x) = m.get(key) {
                return Some(x);
            }
            m.values().find_map(|x| find_key(x, key))
        }
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

/// Every value for `key`, depth first (not descending into matches).
pub fn find_all<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k == key {
                    out.push(x);
                } else {
                    find_all(x, key, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| find_all(x, key, out)),
        _ => {}
    }
}

/// A browse endpoint's id and page type (`MUSIC_PAGE_TYPE_ALBUM`…).
pub fn browse(endpoint: &Value) -> Option<(&str, &str)> {
    let b = &endpoint["browseEndpoint"];
    let id = b["browseId"].as_str()?;
    let page =
        b["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"]
            .as_str()
            .unwrap_or("");
    Some((id, page))
}

pub fn video_kind(music_video_type: Option<&str>) -> TrackKind {
    match music_video_type {
        Some(
            "MUSIC_VIDEO_TYPE_OMV"
            | "MUSIC_VIDEO_TYPE_UGC"
            | "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC",
        ) => TrackKind::Video,
        Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE") => TrackKind::Episode,
        _ => TrackKind::Song,
    }
}

/// `musicVideoType` of a watch endpoint.
pub fn watch_video_type(endpoint: &Value) -> Option<&str> {
    endpoint["watchEndpoint"]["watchEndpointMusicSupportedConfigs"]["watchEndpointMusicConfig"]["musicVideoType"].as_str()
}

/// `"5:19"` / `"1:02:03"` → seconds.
pub fn parse_duration(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() || !s.contains(':') {
        return None;
    }
    let mut total = 0u64;
    for part in s.split(':') {
        if part.is_empty() || part.len() > 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        total = total * 60 + part.parse::<u64>().ok()?;
    }
    Some(total as f64)
}

pub fn is_explicit(badges: &Value) -> bool {
    badges.as_array().is_some_and(|a| {
        a.iter().any(|b| {
            b["musicInlineBadgeRenderer"]["icon"]["iconType"].as_str()
                == Some("MUSIC_EXPLICIT_BADGE")
        })
    })
}

pub fn like_status(s: Option<&str>) -> prune_core::LikeStatus {
    match s {
        Some("LIKE") => prune_core::LikeStatus::Like,
        Some("DISLIKE") => prune_core::LikeStatus::Dislike,
        _ => prune_core::LikeStatus::Indifferent,
    }
}

/// What a subtitle/byline says, split on " • ".
#[derive(Debug, Default)]
pub struct Byline {
    pub artists: Vec<ArtistRef>,
    pub album: Option<prune_core::AlbumRef>,
    pub year: Option<u16>,
    pub duration: Option<f64>,
    /// The leading type word ("Song", "Album", "Single", "Playlist"…), when present.
    pub kind: Option<String>,
    /// Everything else, joined with " • " (play counts, song counts, authors).
    pub rest: Vec<String>,
}

const TYPE_WORDS: &[&str] = &[
    "Song",
    "Chart",
    "Video",
    "Album",
    "Single",
    "EP",
    "Playlist",
    "Episode",
    "Podcast",
    "Artist",
    "Profile",
    "Audiobook",
];

pub fn byline(v: &Value) -> Byline {
    let mut b = Byline::default();
    // Group runs into " • "-separated segments.
    let mut segments: Vec<Vec<&Value>> = vec![Vec::new()];
    for r in runs(v) {
        if r["text"].as_str().is_some_and(|t| t.trim() == "•") {
            segments.push(Vec::new());
        } else {
            segments.last_mut().unwrap().push(r);
        }
    }
    for (i, seg) in segments.iter().enumerate() {
        let seg_text: String = seg
            .iter()
            .filter_map(|r| r["text"].as_str())
            .collect::<String>()
            .trim()
            .to_owned();
        if seg_text.is_empty() {
            continue;
        }
        let mut linked_artist = false;
        for r in seg {
            match browse(&r["navigationEndpoint"]) {
                Some((id, "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL")) => {
                    b.artists.push(ArtistRef {
                        id: Some(id.to_owned()),
                        name: r["text"].as_str().unwrap_or("").to_owned(),
                    });
                    linked_artist = true;
                }
                Some((id, "MUSIC_PAGE_TYPE_ALBUM")) => {
                    b.album = Some(prune_core::AlbumRef {
                        id: id.to_owned(),
                        name: r["text"].as_str().unwrap_or("").to_owned(),
                    });
                }
                _ => {}
            }
        }
        if linked_artist || b.album.as_ref().is_some_and(|a| a.name == seg_text) {
            continue;
        }
        if i == 0 && TYPE_WORDS.contains(&seg_text.as_str()) {
            b.kind = Some(seg_text);
        } else if seg_text.len() == 4 && seg_text.bytes().all(|c| c.is_ascii_digit()) {
            b.year = seg_text.parse().ok();
        } else if let Some(d) = parse_duration(&seg_text) {
            b.duration = Some(d);
        } else {
            b.rest.push(seg_text);
        }
    }
    b
}

/// Unlinked artist names in a byline are the first "other" segment that isn't a count.
pub fn unlinked_artists(b: &mut Byline) {
    if !b.artists.is_empty() {
        return;
    }
    let idx = b.rest.iter().position(|s| !looks_like_count(s));
    if let Some(i) = idx {
        let name = b.rest.remove(i);
        b.artists.push(ArtistRef { id: None, name });
    }
}

pub fn looks_like_count(s: &str) -> bool {
    let first = s.chars().next().unwrap_or(' ');
    first.is_ascii_digit()
        && [
            "plays",
            "views",
            "songs",
            "tracks",
            "subscribers",
            "monthly",
            "episodes",
            "listeners",
            "audience",
            "song",
            "track",
        ]
        .iter()
        .any(|w| s.contains(w))
}

/// "50 songs" / "1,234 tracks" → 50 / 1234.
pub fn leading_count(s: &str) -> Option<u64> {
    let digits: String = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
        .filter(|c| c.is_ascii_digit())
        .collect();
    if s.contains("song") || s.contains("track") || s.contains("episode") || s.contains("video") {
        digits.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("5:19"), Some(319.0));
        assert_eq!(parse_duration("1:02:03"), Some(3723.0));
        assert_eq!(parse_duration("2007"), None);
        assert_eq!(parse_duration("a:b"), None);
    }

    #[test]
    fn byline_song() {
        let v = json!({"runs": [
            {"text": "Radiohead", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCr", "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ARTIST"}}}}},
            {"text": " • "},
            {"text": "In Rainbows", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_R6C9lU4QEg2", "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ALBUM"}}}}},
            {"text": " • "}, {"text": "2007"}, {"text": " • "}, {"text": "5:19"}
        ]});
        let b = byline(&v);
        assert_eq!(
            b.artists,
            vec![ArtistRef {
                id: Some("UCr".into()),
                name: "Radiohead".into()
            }]
        );
        assert_eq!(b.album.unwrap().id, "MPREb_R6C9lU4QEg2");
        assert_eq!(b.year, Some(2007));
        assert_eq!(b.duration, Some(319.0));
        assert!(b.rest.is_empty());
    }

    #[test]
    fn byline_unlinked() {
        let v = json!({"runs": [{"text": "Playlist"}, {"text": " • "}, {"text": "Topol, Barbra Streisand"}, {"text": " • "}, {"text": "50 songs"}]});
        let mut b = byline(&v);
        assert_eq!(b.kind.as_deref(), Some("Playlist"));
        unlinked_artists(&mut b);
        assert_eq!(b.artists[0].name, "Topol, Barbra Streisand");
        assert_eq!(b.rest, vec!["50 songs"]);
        assert_eq!(leading_count("1,234 songs"), Some(1234));
        assert_eq!(leading_count("2.5B plays"), None);
    }
}
