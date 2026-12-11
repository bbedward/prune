//! Whole responses: the home feed, the `next` queue, the account menu, lyrics, and the
//! `setVideoId`s of a playlist (needed to remove items).

use super::items::{item, panel_video};
use super::{find_all, find_key, like_status, text, thumbnails};
use crate::{Account, Feed};
use prune_core::{LikeStatus, LyricLine, Lyrics, Shelf, Track};
use serde_json::Value;

/// A continuation token in any of the shapes YTM uses.
pub fn continuation(v: &Value) -> Option<String> {
    let c = &v["continuations"][0];
    c["nextContinuationData"]["continuation"]
        .as_str()
        .or_else(|| c["nextRadioContinuationData"]["continuation"].as_str())
        .map(str::to_owned)
}

/// A token from a trailing `continuationItemRenderer` (newer list pages).
pub fn item_continuation(items: &[Value]) -> Option<String> {
    items.iter().rev().find_map(|i| {
        let ep = &i["continuationItemRenderer"]["continuationEndpoint"];
        ep["continuationCommand"]["token"]
            .as_str()
            .map(str::to_owned)
    })
}

/// `browse FEmusic_home` (and its continuations): carousels of cards or rows.
pub fn feed(v: &Value) -> Feed {
    let list = if let Some(c) = v["continuationContents"].get("sectionListContinuation") {
        c
    } else {
        find_key(&v["contents"], "sectionListRenderer").unwrap_or(&Value::Null)
    };
    let sections = list["contents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let shelves = sections.iter().filter_map(shelf).collect();
    Feed {
        shelves,
        continuation: continuation(list).or_else(|| item_continuation(sections)),
    }
}

/// One carousel/shelf section; `None` for sections we don't show (tastebuilder, empty).
pub fn shelf(section: &Value) -> Option<Shelf> {
    let (r, header) = if let Some(r) = section.get("musicCarouselShelfRenderer") {
        (r, &r["header"]["musicCarouselShelfBasicHeaderRenderer"])
    } else if let Some(r) = section.get("musicImmersiveCarouselShelfRenderer") {
        (
            r,
            &r["header"]["musicImmersiveCarouselShelfBasicHeaderRenderer"],
        )
    } else if let Some(r) = section.get("gridRenderer") {
        (r, &r["header"]["gridHeaderRenderer"])
    } else {
        let r = section.get("musicShelfRenderer")?;
        (r, &r["title"])
    };
    let title = if header.get("title").is_some() {
        text(&header["title"])
    } else {
        text(header)
    };
    let list = r.get("contents").or_else(|| r.get("items"))?.as_array()?;
    let items: Vec<_> = list.iter().filter_map(item).collect();
    (!items.is_empty()).then_some(Shelf { title, items })
}

/// What `next` says about a video: the queue, its continuation, and the side tabs.
#[derive(Debug, Default)]
pub struct NextPage {
    pub tracks: Vec<Track>,
    pub continuation: Option<String>,
    /// The playlist the queue plays (`RDAMVM…` for a radio).
    pub playlist_id: Option<String>,
    /// The automix radio YTM queues after a lone track (playlist id, params).
    pub automix: Option<(String, Option<String>)>,
    /// The like status of the requested video (only meaningful when signed in).
    pub like: LikeStatus,
    pub lyrics_id: Option<String>,
    pub related_id: Option<String>,
}

pub fn next(v: &Value) -> NextPage {
    let mut p = NextPage::default();
    let panel = if let Some(c) = v["continuationContents"].get("playlistPanelContinuation") {
        c
    } else {
        find_key(&v["contents"], "playlistPanelRenderer").unwrap_or(&Value::Null)
    };
    if let Some(items) = panel["contents"].as_array() {
        for i in items {
            if let Some(t) = panel_video(i) {
                p.tracks.push(t);
            } else if let Some(a) =
                i["automixPreviewVideoRenderer"]["content"]["automixPlaylistVideoRenderer"]
                    .get("navigationEndpoint")
            {
                let ep = &a["watchPlaylistEndpoint"];
                if let Some(id) = ep["playlistId"].as_str() {
                    p.automix = Some((id.to_owned(), ep["params"].as_str().map(str::to_owned)));
                }
            }
        }
    }
    p.continuation = continuation(panel);
    p.playlist_id = panel["playlistId"].as_str().map(str::to_owned);
    let like = find_key(&v["playerOverlays"], "likeButtonRenderer");
    p.like = like_status(like.and_then(|l| l["likeStatus"].as_str()));
    let tabs = &v["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]["watchNextTabbedResultsRenderer"]
        ["tabs"];
    for tab in tabs.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let t = &tab["tabRenderer"];
        if t["unselectable"].as_bool() == Some(true) {
            continue;
        }
        let Some(id) = t["endpoint"]["browseEndpoint"]["browseId"].as_str() else {
            continue;
        };
        let page = t["endpoint"]["browseEndpoint"]["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"]
            .as_str()
            .unwrap_or("");
        if page == "MUSIC_PAGE_TYPE_TRACK_LYRICS" || id.starts_with("MPLY") {
            p.lyrics_id = Some(id.to_owned());
        } else if page == "MUSIC_PAGE_TYPE_TRACK_RELATED" || id.starts_with("MPTR") {
            p.related_id = Some(id.to_owned());
        }
    }
    p
}

/// `account/account_menu` → the active account's name, handle and avatar.
pub fn account(v: &Value) -> Option<Account> {
    let h = find_key(v, "activeAccountHeaderRenderer")?;
    let name = text(&h["accountName"]);
    if name.is_empty() {
        return None;
    }
    let handle = super::opt_text(&h["channelHandle"]);
    let avatar_url = thumbnails(&h["accountPhoto"])
        .into_iter()
        .max_by_key(|t| t.width)
        .map(|t| t.url);
    Some(Account {
        name,
        handle,
        avatar_url,
    })
}

/// Lyrics from a lyrics browse: timed lines (Android client) or the plain text shelf.
pub fn lyrics(v: &Value) -> Option<Lyrics> {
    if let Some(lines) = find_key(v, "timedLyricsData").and_then(Value::as_array) {
        let lines: Vec<LyricLine> = lines
            .iter()
            .filter_map(|l| {
                let ms: f64 = l["cueRange"]["startTimeMilliseconds"]
                    .as_str()?
                    .parse()
                    .ok()?;
                let text = l["lyricLine"].as_str()?.to_owned();
                Some(LyricLine {
                    start: ms / 1000.0,
                    text,
                })
            })
            .collect();
        if !lines.is_empty() {
            return Some(Lyrics::Synced(lines));
        }
    }
    let shelf = find_key(v, "musicDescriptionShelfRenderer")?;
    let body = text(&shelf["description"]).replace("\r\n", "\n");
    (!body.trim().is_empty()).then_some(Lyrics::Plain(body))
}

/// The lyrics' source line ("Source: LyricFind"), when the response has one.
pub fn lyrics_source(v: &Value) -> Option<String> {
    if let Some(s) = find_key(v, "sourceMessage").and_then(Value::as_str) {
        return Some(s.to_owned());
    }
    find_key(v, "musicDescriptionShelfRenderer").and_then(|s| super::opt_text(&s["footer"]))
}

/// `(videoId, setVideoId)` pairs of a playlist page or continuation, plus the token for the
/// playlist's next page (not the "related playlists" section's).
pub fn set_video_ids(v: &Value) -> (Vec<(String, String)>, Option<String>) {
    let scope = find_key(v, "musicPlaylistShelfRenderer")
        .or_else(|| v["continuationContents"].get("musicPlaylistShelfContinuation"))
        .or_else(|| v.get("onResponseReceivedActions"))
        .unwrap_or(&Value::Null);
    let mut found = Vec::new();
    find_all(scope, "playlistItemData", &mut found);
    let pairs = found
        .into_iter()
        .filter_map(|d| {
            Some((
                d["videoId"].as_str()?.to_owned(),
                d["playlistSetVideoId"].as_str()?.to_owned(),
            ))
        })
        .collect();
    let mut items = Vec::new();
    find_all(scope, "continuationItemRenderer", &mut items);
    let token = items
        .iter()
        .find_map(|c| {
            find_key(&c["continuationEndpoint"], "token")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| continuation(scope));
    (pairs, token)
}

/// `playlist/create` → the new playlist id.
pub fn created_playlist_id(v: &Value) -> Option<String> {
    v["playlistId"].as_str().map(str::to_owned)
}

/// Write calls answer `{"status": "STATUS_SUCCEEDED"}` (playlist edits) or an empty-ish object
/// with `actions` (likes). Anything with an `error` failed.
pub fn write_ok(v: &Value) -> Result<(), String> {
    if let Some(s) = v["status"].as_str() {
        return if s.contains("SUCCEEDED") {
            Ok(())
        } else {
            Err(s.to_owned())
        };
    }
    if v.get("error").is_some() {
        return Err(v["error"]["message"].as_str().unwrap_or("error").to_owned());
    }
    Ok(())
}
