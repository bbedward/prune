//! Library model: what a track, album, artist and playlist look like to the rest of Prune.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A YouTube video id (11 chars for tracks and music videos).
pub type VideoId = Arc<str>;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Thumbnail {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

/// Picks the smallest thumbnail at least `min` pixels wide, else the largest one.
pub fn best_thumbnail(thumbs: &[Thumbnail], min: u32) -> Option<&Thumbnail> {
    thumbs
        .iter()
        .filter(|t| t.width >= min)
        .min_by_key(|t| t.width)
        .or_else(|| thumbs.iter().max_by_key(|t| t.width))
}

/// YouTube Music serves `=wN-hN` sized images; ask for a square one of the given size.
pub fn resize_thumbnail_url(url: &str, size: u32) -> String {
    if let Some(i) = url.rfind("=w") {
        if url.contains("googleusercontent.com") || url.contains("ggpht.com") {
            return format!("{}=w{size}-h{size}-l90-rj", &url[..i]);
        }
    }
    url.to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistRef {
    pub id: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AlbumRef {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackKind {
    #[default]
    Song,
    Video,
    Episode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LikeStatus {
    Like,
    Dislike,
    #[default]
    Indifferent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: VideoId,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    /// Seconds, when YouTube told us.
    pub duration: Option<f64>,
    pub thumbnails: Vec<Thumbnail>,
    pub kind: TrackKind,
    pub explicit: bool,
    pub like: LikeStatus,
    pub view_count: Option<u64>,
    /// Loudness relative to YouTube's target, in dB, when the player response carries it.
    pub loudness_db: Option<f32>,
}

impl Track {
    pub fn new(id: impl Into<VideoId>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            artists: Vec::new(),
            album: None,
            duration: None,
            thumbnails: Vec::new(),
            kind: TrackKind::Song,
            explicit: false,
            like: LikeStatus::Indifferent,
            view_count: None,
            loudness_db: None,
        }
    }

    pub fn artist_line(&self) -> String {
        let mut s = String::new();
        for (i, a) in self.artists.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            s.push_str(&a.name);
        }
        s
    }

    pub fn watch_url(&self) -> String {
        format!("https://music.youtube.com/watch?v={}", self.id)
    }

    /// Square cover art URL at about `size` pixels.
    pub fn art_url(&self, size: u32) -> Option<String> {
        best_thumbnail(&self.thumbnails, size).map(|t| resize_thumbnail_url(&t.url, size))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub id: String,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    pub year: Option<u16>,
    pub thumbnails: Vec<Thumbnail>,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Album {
    pub summary: AlbumSummary,
    pub description: Option<String>,
    pub tracks: Vec<Track>,
    /// Playlist id that plays the album in order.
    pub playlist_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: String,
    pub name: String,
    pub thumbnails: Vec<Thumbnail>,
    pub subscribers: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artist {
    pub summary: ArtistSummary,
    pub description: Option<String>,
    pub top_tracks: Vec<Track>,
    pub albums: Vec<AlbumSummary>,
    pub singles: Vec<AlbumSummary>,
    pub related: Vec<ArtistSummary>,
    /// Radio / shuffle playlist ids, when present.
    pub radio_id: Option<String>,
    pub shuffle_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: String,
    pub name: String,
    pub author: Option<String>,
    pub track_count: Option<u64>,
    pub thumbnails: Vec<Thumbnail>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub summary: PlaylistSummary,
    pub description: Option<String>,
    pub tracks: Vec<Track>,
    /// More tracks can be fetched with this continuation.
    pub continuation: Option<String>,
}

/// One shelf on a home/explore page or one section of search results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Track(Track),
    Album(AlbumSummary),
    Artist(ArtistSummary),
    Playlist(PlaylistSummary),
}

impl Item {
    pub fn title(&self) -> &str {
        match self {
            Item::Track(t) => &t.title,
            Item::Album(a) => &a.name,
            Item::Artist(a) => &a.name,
            Item::Playlist(p) => &p.name,
        }
    }

    pub fn thumbnails(&self) -> &[Thumbnail] {
        match self {
            Item::Track(t) => &t.thumbnails,
            Item::Album(a) => &a.thumbnails,
            Item::Artist(a) => &a.thumbnails,
            Item::Playlist(p) => &p.thumbnails,
        }
    }
}

/// Lyrics for a track: synced lines when the provider has timing, else plain text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Lyrics {
    Synced(Vec<LyricLine>),
    Plain(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    /// Seconds from track start.
    pub start: f64,
    pub text: String,
}
