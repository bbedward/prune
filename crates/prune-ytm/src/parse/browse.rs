//! Browse pages: albums, artists, playlists, search results, suggestions, moods, and the
//! generic lists (library, filtered search) with their continuations.

use super::items::{card, item};
use super::pages::{continuation, item_continuation};
use super::{
    byline, find_all, find_key, leading_count, opt_text, text, thumbnails, unlinked_artists,
};
use crate::Mood;
use prune_core::{
    Album, AlbumRef, AlbumSummary, Artist, ArtistRef, ArtistSummary, Item, Playlist,
    PlaylistSummary, Track,
};
use serde_json::Value;

/// Containers whose `contents`/`items` are a list of items, first pages and continuations.
const LIST_KEYS: &[&str] = &[
    "musicShelfRenderer",
    "musicPlaylistShelfRenderer",
    "gridRenderer",
    "musicShelfContinuation",
    "musicPlaylistShelfContinuation",
    "gridContinuation",
    "appendContinuationItemsAction",
];

/// Every list item on a page (in order) and the token for the next page.
/// Carousels are not lists; use [`super::pages::feed`] for those.
pub fn list(v: &Value) -> (Vec<Item>, Option<String>) {
    let mut items = Vec::new();
    let mut token = None;
    let mut containers = Vec::new();
    collect_lists(v, &mut containers);
    for c in containers {
        let entries = ["contents", "items", "continuationItems"]
            .iter()
            .find_map(|k| c[*k].as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        items.extend(entries.iter().filter_map(item));
        token = token
            .or_else(|| continuation(c))
            .or_else(|| item_continuation(entries));
    }
    (items, token)
}

fn collect_lists<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if LIST_KEYS.contains(&k.as_str()) {
                    out.push(x);
                } else {
                    collect_lists(x, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_lists(x, out)),
        _ => {}
    }
}

pub fn tracks_of(items: Vec<Item>) -> Vec<Track> {
    items
        .into_iter()
        .filter_map(|i| match i {
            Item::Track(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// The header of an album or playlist page, in its current and older shapes.
fn header(v: &Value) -> &Value {
    find_key(v, "musicResponsiveHeaderRenderer")
        .or_else(|| find_key(v, "musicDetailHeaderRenderer"))
        .unwrap_or(&Value::Null)
}

fn description(h: &Value) -> Option<String> {
    let d = &h["description"];
    opt_text(&d["musicDescriptionShelfRenderer"]["description"]).or_else(|| opt_text(d))
}

/// `browse MPREb_…`.
pub fn album(v: &Value, id: &str) -> Option<Album> {
    let h = header(v);
    let name = opt_text(&h["title"])?;
    let mut sub = byline(&h["subtitle"]);
    let mut strap = byline(&h["straplineTextOne"]);
    unlinked_artists(&mut strap);
    let artists = if strap.artists.is_empty() {
        unlinked_artists(&mut sub);
        sub.artists.clone()
    } else {
        strap.artists
    };
    let summary = AlbumSummary {
        id: id.to_owned(),
        name,
        artists,
        year: sub.year,
        thumbnails: thumbnails(&h["thumbnail"]),
        kind: sub.kind.clone().unwrap_or_else(|| "Album".into()),
    };
    let playlist_id = find_key(&h["buttons"], "watchPlaylistEndpoint")
        .and_then(|e| e["playlistId"].as_str())
        .map(str::to_owned)
        .or_else(|| {
            let url = v["microformat"]["microformatDataRenderer"]["urlCanonical"].as_str()?;
            Some(url.split("list=").nth(1)?.split('&').next()?.to_owned())
        });
    let album_ref = AlbumRef {
        id: summary.id.clone(),
        name: summary.name.clone(),
    };
    let tracks = tracks_of(list(v).0)
        .into_iter()
        .map(|mut t| {
            // Album rows leave out what the header says: artist, art, album.
            if t.artists.is_empty() {
                t.artists = summary.artists.clone();
            }
            if t.thumbnails.is_empty() {
                t.thumbnails = summary.thumbnails.clone();
            }
            t.album.get_or_insert_with(|| album_ref.clone());
            t
        })
        .collect();
    Some(Album {
        description: description(h),
        summary,
        tracks,
        playlist_id,
    })
}

/// `browse VL…`: the header, the first tracks and the token for more.
pub fn playlist(v: &Value, id: &str) -> Option<Playlist> {
    let h = header(v);
    let name = opt_text(&h["title"])?;
    let mut strap = byline(&h["straplineTextOne"]);
    unlinked_artists(&mut strap);
    let author = find_key(&h["facepile"], "content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| strap.artists.first().map(|a| a.name.clone()));
    let second = byline(&h["secondSubtitle"]);
    let track_count = second.rest.iter().find_map(|s| leading_count(s));
    let (items, continuation) = list(v);
    let shelf_id = find_key(v, "musicPlaylistShelfRenderer").and_then(|s| s["playlistId"].as_str());
    Some(Playlist {
        summary: PlaylistSummary {
            id: shelf_id.unwrap_or(id).to_owned(),
            name,
            author,
            track_count,
            thumbnails: thumbnails(&h["thumbnail"]),
        },
        description: description(h),
        tracks: tracks_of(items),
        continuation,
    })
}

/// `browse UC…`.
pub fn artist(v: &Value, id: &str) -> Option<Artist> {
    let h = find_key(&v["header"], "musicImmersiveHeaderRenderer")
        .or_else(|| find_key(&v["header"], "musicVisualHeaderRenderer"))
        .unwrap_or(&Value::Null);
    let name = opt_text(&h["title"])?;
    let me = ArtistRef {
        id: Some(id.to_owned()),
        name: name.clone(),
    };
    let subscribers = find_key(&h["subscriptionButton"], "subscriberCountText")
        .and_then(opt_text)
        .map(|s| format!("{s} subscribers"))
        .or_else(|| opt_text(&h["monthlyListenerCount"]));
    let playlist_of = |b: &Value| {
        let ep = &b["buttonRenderer"]["navigationEndpoint"];
        ep["watchEndpoint"]["playlistId"]
            .as_str()
            .or_else(|| ep["watchPlaylistEndpoint"]["playlistId"].as_str())
            .map(str::to_owned)
    };
    let mut a = Artist {
        summary: ArtistSummary {
            id: id.to_owned(),
            name,
            thumbnails: thumbnails(&h["thumbnail"]),
            subscribers,
        },
        description: opt_text(&h["description"]),
        top_tracks: Vec::new(),
        albums: Vec::new(),
        singles: Vec::new(),
        related: Vec::new(),
        radio_id: playlist_of(&h["startRadioButton"]),
        shuffle_id: playlist_of(&h["playButton"]),
    };
    let sections = find_key(&v["contents"], "sectionListRenderer")
        .and_then(|s| s["contents"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for s in sections {
        if let Some(shelf) = s.get("musicShelfRenderer") {
            let rows = shelf["contents"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            a.top_tracks
                .extend(tracks_of(rows.iter().filter_map(item).collect()));
        } else if let Some(c) = s.get("musicCarouselShelfRenderer") {
            for i in c["contents"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(item)
            {
                match i {
                    Item::Album(mut al) => {
                        if al.artists.is_empty() {
                            al.artists.push(me.clone());
                        }
                        if al.kind == "Single" || al.kind == "EP" {
                            a.singles.push(al);
                        } else {
                            a.albums.push(al);
                        }
                    }
                    Item::Artist(r) if r.id != id => a.related.push(r),
                    _ => {}
                }
            }
        } else if a.description.is_none() {
            a.description = s
                .get("musicDescriptionShelfRenderer")
                .and_then(|d| opt_text(&d["description"]));
        }
    }
    for t in &mut a.top_tracks {
        if t.artists.is_empty() {
            t.artists.push(me.clone());
        }
    }
    Some(a)
}

/// What the main search page holds, in page order.
#[derive(Debug, Default)]
pub struct SearchPage {
    pub top: Option<Item>,
    pub items: Vec<Item>,
    pub corrected_query: Option<String>,
}

/// `search`: the top-result card first, then every row (YTM serves both one shelf per kind and
/// one flat list of single-item sections; both work).
pub fn search(v: &Value) -> SearchPage {
    let mut p = SearchPage::default();
    let sections = find_key(&v["contents"], "sectionListRenderer")
        .and_then(|s| s["contents"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for s in sections {
        if let Some(c) = s.get("musicCardShelfRenderer") {
            if let Some(top) = card(c) {
                p.top.get_or_insert(top.clone());
                p.items.push(top);
            }
            let more = c["contents"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            p.items.extend(more.iter().filter_map(item));
        } else if let Some(r) = s
            .get("musicShelfRenderer")
            .or_else(|| s.get("itemSectionRenderer"))
        {
            for i in r["contents"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                if let Some(c) = i
                    .get("showingResultsForRenderer")
                    .or_else(|| i.get("didYouMeanRenderer"))
                {
                    p.corrected_query = opt_text(&c["correctedQuery"]);
                } else if let Some(it) = item(i) {
                    p.items.push(it);
                }
            }
        }
    }
    if p.top.is_none() {
        p.top = p.items.first().cloned();
    }
    p
}

/// `music/get_search_suggestions`: the completions (not the item suggestions).
pub fn suggestions(v: &Value) -> Vec<String> {
    let mut found = Vec::new();
    find_all(v, "searchSuggestionRenderer", &mut found);
    found
        .into_iter()
        .filter_map(|s| {
            s["navigationEndpoint"]["searchEndpoint"]["query"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| opt_text(&s["suggestion"]))
        })
        .collect()
}

/// `browse FEmusic_moods_and_genres`: (moods, genres). The first grid is "Moods & moments".
pub fn moods(v: &Value) -> (Vec<Mood>, Vec<Mood>) {
    let mut grids = Vec::new();
    find_all(&v["contents"], "gridRenderer", &mut grids);
    let mut out = (Vec::new(), Vec::new());
    for (i, g) in grids.iter().enumerate() {
        for b in g["items"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let b = &b["musicNavigationButtonRenderer"];
            let Some(id) = b["clickCommand"]["browseEndpoint"]["params"].as_str() else {
                continue;
            };
            let m = Mood {
                id: id.to_owned(),
                name: text(&b["buttonText"]),
                color: b["solid"]["leftStripeColor"].as_u64().unwrap_or(0) as u32,
            };
            if i == 0 { out.0.push(m) } else { out.1.push(m) }
        }
    }
    out
}
