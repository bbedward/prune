//! Tags for downloaded files (Vorbis comments in .opus, an ilst in .m4a), written with lofty.

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::Tag;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagInfo {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub cover: Option<Vec<u8>>,
}

/// The image type of cover bytes.
pub fn image_mime(data: &[u8]) -> Option<MimeType> {
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(MimeType::Jpeg)
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(MimeType::Png)
    } else if data.starts_with(b"GIF8") {
        Some(MimeType::Gif)
    } else if data.len() > 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some(MimeType::Unknown("image/webp".into()))
    } else {
        None
    }
}

/// Writes title, artist, album, track number and front cover into `path`.
pub fn write_tags(path: &Path, info: &TagInfo) -> Result<(), String> {
    let mut file = lofty::read_from_path(path).map_err(|e| format!("reading tags: {e}"))?;
    if file.primary_tag().is_none() {
        let kind = file.primary_tag_type();
        file.insert_tag(Tag::new(kind));
    }
    let tag = file.primary_tag_mut().ok_or("no tag")?;
    tag.set_title(info.title.clone());
    if !info.artist.is_empty() {
        tag.set_artist(info.artist.clone());
    }
    if let Some(album) = info.album.as_ref().filter(|a| !a.is_empty()) {
        tag.set_album(album.clone());
    }
    if let Some(n) = info.track_number {
        tag.set_track(n);
    }
    if let Some(cover) = &info.cover
        && let Some(mime) = image_mime(cover)
    {
        tag.remove_picture_type(PictureType::CoverFront);
        tag.push_picture(Picture::new_unchecked(
            PictureType::CoverFront,
            Some(mime),
            Some("thumbnail".into()),
            cover.clone(),
        ));
    }
    tag.save_to_path(path, WriteOptions::default()).map_err(|e| format!("writing tags: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mimes() {
        assert_eq!(image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(MimeType::Jpeg));
        assert_eq!(image_mime(b"\x89PNG\r\n\x1a\n...."), Some(MimeType::Png));
        assert_eq!(image_mime(b"RIFF\0\0\0\0WEBPVP8 "), Some(MimeType::Unknown("image/webp".into())));
        assert_eq!(image_mime(b"<html>"), None);
    }
}
