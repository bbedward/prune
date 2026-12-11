//! Local lyrics files next to the track. Ported from `sidecar.go`.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::lrc::{MAX_SIDECAR_BYTES, parse_lrc};
use crate::lyricsfile::parse_lyricsfile;
use crate::ttml::parse_ttml;
use crate::types::{Lyrics, LyricsResult, Provider};

type Parser = fn(&[u8]) -> Result<Lyrics, Error>;

/// Tried in this order, first one with lyrics wins. A new format is a parser plus a row here.
const SIDECAR_FORMATS: &[(&str, Parser)] = &[
    (".lyricsfile.yaml", parse_lyricsfile),
    (".ttml", parse_ttml),
    (".lrc", parse_lrc),
    (".LRC", parse_lrc),
];

pub(crate) fn from_sidecar(file_url: &str) -> Option<LyricsResult> {
    let path = local_path(file_url)?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    // Go's filepath.Ext: from the last dot of the last element.
    let stem = match name.rfind('.') {
        Some(dot) => &name[..dot],
        None => name.as_str(),
    };
    let base = path.with_file_name(stem);
    for (suffix, parse) in SIDECAR_FORMATS {
        let mut candidate = base.clone().into_os_string();
        candidate.push(suffix);
        let Some(data) = read_sidecar(Path::new(&candidate)) else { continue };
        let Ok(parsed) = parse(&data) else { continue };
        if parsed.is_empty() {
            continue;
        }
        return Some(LyricsResult { found: true, source: Provider::SIDECAR, lyrics: parsed, ..Default::default() });
    }
    None
}

fn local_path(file_url: &str) -> Option<PathBuf> {
    if !file_url.starts_with("file://") {
        return None;
    }
    let parsed = reqwest::Url::parse(file_url).ok()?;
    match parsed.host_str() {
        None | Some("") | Some("localhost") => {}
        Some(_) => return None,
    }
    let path = parsed.to_file_path().ok()?;
    path.is_absolute().then_some(path)
}

fn read_sidecar(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SIDECAR_BYTES {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(MAX_SIDECAR_BYTES + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX_SIDECAR_BYTES {
        return None;
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{deny_network, isolate};
    use crate::types::Request;

    #[tokio::test]
    async fn lookup_prefers_sidecar_over_network() {
        let client = isolate();
        deny_network(&client);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("track.lrc"), "[00:11.82]What a thrill").unwrap();
        let req = Request { file_url: format!("file://{}", dir.path().join("track.flac").display()), ..Default::default() };
        let result = client.lookup(&req).await.unwrap();
        assert_eq!(result.source, Provider::SIDECAR);
        assert_eq!(result.synced.len(), 1);
    }

    #[test]
    fn local_paths() {
        assert!(local_path("file:///music/a.flac").is_some());
        assert!(local_path("file://localhost/music/a.flac").is_some());
        assert!(local_path("file://elsewhere/music/a.flac").is_none());
        assert!(local_path("https://example.com/a.flac").is_none());
        assert_eq!(local_path("file:///music/a%20b.flac").unwrap(), PathBuf::from("/music/a b.flac"));
    }
}
