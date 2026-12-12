//! Item renderers: the cards (`musicTwoRowItemRenderer`), rows (`musicResponsiveListItemRenderer`)
//! and queue entries (`playlistPanelVideoRenderer`) YTM builds its pages from.

use super::{
    Byline, browse, byline, find_key, is_explicit, leading_count, opt_text, parse_duration, text, thumbnails,
    unlinked_artists, video_kind, watch_video_type,
};
use prune_core::{AlbumSummary, ArtistSummary, Item, LikeStatus, PlaylistSummary, Track};
use serde_json::Value;

/// Any item renderer we know, by its wrapper key.
pub fn item(v: &Value) -> Option<Item> {
    if let Some(r) = v.get("musicTwoRowItemRenderer") {
        two_row(r)
    } else if let Some(r) = v.get("musicResponsiveListItemRenderer") {
        responsive(r)
    } else if let Some(r) = v.get("musicMultiRowListItemRenderer") {
        multi_row(r).map(Item::Track)
    } else {
        None
    }
}

/// YTM playlist browse ids carry a `VL` prefix; podcast shows are `MPSP` + the playlist id.
pub fn playlist_id(browse_id: &str) -> String {
    browse_id.strip_prefix("VL").or_else(|| browse_id.strip_prefix("MPSP")).unwrap_or(browse_id).to_owned()
}

/// An item that opens a browse page (album, playlist, artist, podcast) from its id, page type,
/// title, byline and art.
pub(crate) fn browse_item(
    id: &str,
    page: &str,
    title: String,
    sub: &Value,
    thumbs: Vec<prune_core::Thumbnail>,
) -> Option<Item> {
    let mut b = byline(sub);
    match page {
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => {
            unlinked_artists(&mut b);
            Some(Item::Album(AlbumSummary {
                id: id.to_owned(),
                name: title,
                artists: b.artists,
                year: b.year,
                thumbnails: thumbs,
                kind: b.kind.unwrap_or_else(|| "Album".into()),
            }))
        }
        "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" | "MUSIC_PAGE_TYPE_LIBRARY_ARTIST" => {
            let subscribers = b.rest.into_iter().find(|s| s.chars().next().is_some_and(|c| c.is_ascii_digit()));
            Some(Item::Artist(ArtistSummary {
                // Library artist pages are "MPLA" + the channel id.
                id: id.strip_prefix("MPLA").unwrap_or(id).to_owned(),
                name: title,
                thumbnails: thumbs,
                subscribers,
            }))
        }
        "MUSIC_PAGE_TYPE_PLAYLIST" | "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE" => {
            let track_count = b.rest.iter().find_map(|s| leading_count(s));
            let mut authors: Vec<String> = b.artists.iter().map(|a| a.name.clone()).collect();
            authors
                .extend(b.rest.iter().filter(|s| leading_count(s).is_none() && !super::looks_like_count(s)).cloned());
            Some(Item::Playlist(PlaylistSummary {
                id: playlist_id(id),
                name: title,
                author: (!authors.is_empty()).then(|| authors.join(", ")),
                track_count,
                thumbnails: thumbs,
            }))
        }
        _ => None,
    }
}

fn track_from(
    id: &str,
    title: String,
    b: Byline,
    thumbs: Vec<prune_core::Thumbnail>,
    video_type: Option<&str>,
    explicit: bool,
) -> Track {
    let mut t = Track::new(id, title);
    t.artists = b.artists;
    t.album = b.album;
    t.duration = b.duration;
    t.thumbnails = thumbs;
    t.kind = video_kind(video_type);
    if t.kind == prune_core::TrackKind::Song && b.kind.as_deref() == Some("Video") {
        t.kind = prune_core::TrackKind::Video;
    }
    t.explicit = explicit;
    t.view_count = b.rest.iter().find_map(|s| parse_count(s));
    t
}

/// "2.5B plays" / "84M views" / "908K plays" → approximate count.
pub fn parse_count(s: &str) -> Option<u64> {
    let s = s.trim();
    let num = s.split_whitespace().next()?;
    let word = s.split_whitespace().nth(1)?;
    if !(word.starts_with("play") || word.starts_with("view")) {
        return None;
    }
    let (digits, mult) = match num.chars().last()? {
        'K' => (&num[..num.len() - 1], 1e3),
        'M' => (&num[..num.len() - 1], 1e6),
        'B' => (&num[..num.len() - 1], 1e9),
        _ => (num, 1.0),
    };
    let n: f64 = digits.replace(',', "").parse().ok()?;
    Some((n * mult).round() as u64)
}

/// The search page's top-result card (`musicCardShelfRenderer`).
pub fn card(r: &Value) -> Option<Item> {
    let title = text(&r["title"]);
    let thumbs = thumbnails(&r["thumbnail"]);
    let nav = match &r["title"]["runs"][0]["navigationEndpoint"] {
        Value::Null => &r["onTap"],
        n => n,
    };
    if let Some(vid) = nav["watchEndpoint"]["videoId"].as_str() {
        let mut b = byline(&r["subtitle"]);
        unlinked_artists(&mut b);
        let explicit = is_explicit(&r["subtitleBadges"]);
        return Some(Item::Track(track_from(vid, title, b, thumbs, watch_video_type(nav), explicit)));
    }
    let (id, page) = browse(nav)?;
    browse_item(id, page, title, &r["subtitle"], thumbs)
}

/// A card: album, playlist, artist, podcast or a single song/video.
pub fn two_row(r: &Value) -> Option<Item> {
    let title = text(&r["title"]);
    let thumbs = thumbnails(&r["thumbnailRenderer"]);
    let nav = &r["navigationEndpoint"];
    if let Some(vid) = nav["watchEndpoint"]["videoId"].as_str() {
        let mut b = byline(&r["subtitle"]);
        unlinked_artists(&mut b);
        return Some(Item::Track(track_from(
            vid,
            title,
            b,
            thumbs,
            watch_video_type(nav),
            is_explicit(&r["subtitleBadges"]),
        )));
    }
    let (id, page) = browse(nav)?;
    browse_item(id, page, title, &r["subtitle"], thumbs)
}

fn flex(r: &Value, i: usize) -> &Value {
    &r["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]
}

/// A list row: a song/video (search results, quick picks, playlists) or a browse item.
pub fn responsive(r: &Value) -> Option<Item> {
    let title = text(flex(r, 0));
    let thumbs = thumbnails(&r["thumbnail"]);
    let first_nav = &flex(r, 0)["runs"][0]["navigationEndpoint"];
    let play_nav = find_key(&r["overlay"], "playNavigationEndpoint").unwrap_or(&Value::Null);
    let video_id = r["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| first_nav["watchEndpoint"]["videoId"].as_str())
        .or_else(|| play_nav["watchEndpoint"]["videoId"].as_str());
    if let Some(vid) = video_id {
        // Column 1 is the byline; later columns hold the album (or plays) on some pages.
        let mut runs = Vec::new();
        let n = r["flexColumns"].as_array().map_or(0, Vec::len);
        for i in 1..n {
            let col = flex(r, i)["runs"].as_array().cloned().unwrap_or_default();
            if col.is_empty() {
                continue;
            }
            if !runs.is_empty() {
                runs.push(serde_json::json!({"text": " • "}));
            }
            runs.extend(col);
        }
        let mut b = byline(&serde_json::json!({ "runs": runs }));
        unlinked_artists(&mut b);
        if b.duration.is_none() {
            b.duration =
                parse_duration(&text(&r["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]["text"]));
        }
        let vtype = watch_video_type(first_nav).or_else(|| watch_video_type(play_nav));
        return Some(Item::Track(track_from(vid, title, b, thumbs, vtype, is_explicit(&r["badges"]))));
    }
    let (id, page) = browse(&r["navigationEndpoint"])?;
    browse_item(id, page, title, flex(r, 1), thumbs)
}

/// Podcast episode rows on the home page.
pub fn multi_row(r: &Value) -> Option<Track> {
    let nav = &r["onTap"];
    let vid = nav["watchEndpoint"]["videoId"].as_str().or_else(|| find_key(r, "videoId").and_then(Value::as_str))?;
    let mut t = Track::new(vid, text(&r["title"]));
    t.thumbnails = thumbnails(&r["thumbnail"]);
    t.kind = prune_core::TrackKind::Episode;
    let mut b = byline(&r["subtitle"]);
    unlinked_artists(&mut b);
    t.artists = b.artists;
    t.duration = b.duration;
    Some(t)
}

/// A queue entry from `next`. Wrapped entries (song/video pairs) give their primary renderer.
pub fn panel_video(v: &Value) -> Option<Track> {
    let r = match v.get("playlistPanelVideoWrapperRenderer") {
        Some(w) => &w["primaryRenderer"]["playlistPanelVideoRenderer"],
        None => v.get("playlistPanelVideoRenderer")?,
    };
    let id = r["videoId"].as_str()?;
    let mut b = byline(&r["longBylineText"]);
    unlinked_artists(&mut b);
    if b.artists.is_empty() {
        b = byline(&r["shortBylineText"]);
        unlinked_artists(&mut b);
    }
    b.duration = opt_text(&r["lengthText"]).and_then(|s| parse_duration(&s));
    let mut t = track_from(
        id,
        text(&r["title"]),
        b,
        thumbnails(&r["thumbnail"]),
        watch_video_type(&r["navigationEndpoint"]),
        is_explicit(&r["badges"]),
    );
    t.view_count = None;
    t.like = LikeStatus::Indifferent;
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts() {
        assert_eq!(parse_count("2.5B plays"), Some(2_500_000_000));
        assert_eq!(parse_count("908K plays"), Some(908_000));
        assert_eq!(parse_count("1,234 views"), Some(1234));
        assert_eq!(parse_count("50 songs"), None);
    }

    #[test]
    fn panel_video_unlinked_artist_keeps_album() {
        let v = serde_json::json!({"playlistPanelVideoRenderer": {
            "videoId": "-E0cRZkPviY",
            "title": {"runs": [{"text": "Get Lucky"}]},
            "longBylineText": {"runs": [
                {"text": "Flash Mob Jazz"}, {"text": " • "},
                {"text": "Around The World - A Daft Punk Tribute", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_x", "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ALBUM"}}}}},
                {"text": " • "}, {"text": "2022"}
            ]},
            "shortBylineText": {"runs": [{"text": "Flash Mob Jazz"}]},
            "lengthText": {"runs": [{"text": "4:08"}]}
        }});
        let t = panel_video(&v).unwrap();
        assert_eq!(t.artists[0].name, "Flash Mob Jazz");
        assert_eq!(t.album.unwrap().name, "Around The World - A Daft Punk Tribute");
        assert_eq!(t.duration, Some(248.0));
    }

    #[test]
    fn playlist_ids() {
        assert_eq!(playlist_id("VLRDCLAK5uy_x"), "RDCLAK5uy_x");
        assert_eq!(playlist_id("MPSPPL6Nmn"), "PL6Nmn");
        assert_eq!(playlist_id("PLabc"), "PLabc");
    }
}
