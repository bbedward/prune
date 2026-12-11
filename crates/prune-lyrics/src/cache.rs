//! The disk cache: one JSON file per track per provider, misses included. Ported from `cache.go`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::types::{Lyrics, Provider, Request};

pub(crate) const CACHE_VERSION: i64 = 7;
pub(crate) const NEGATIVE_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
pub(crate) const UPGRADE_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
const ENTRY_MAX_AGE: Duration = Duration::from_secs(90 * 24 * 3600);
const PRUNE_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const PRUNE_SENTINEL: &str = ".lastprune";

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct CacheEntry {
    #[serde(rename = "v", default)]
    pub version: i64,
    #[serde(default)]
    pub fetched: i64,
    #[serde(default, skip_serializing_if = "Provider::is_empty")]
    pub source: Provider,
    #[serde(default, skip_serializing_if = "is_false")]
    pub miss: bool,
    #[serde(flatten)]
    pub lyrics: Lyrics,
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Seconds since `fetched`, as Go's `time.Since(time.Unix(fetched, 0))`.
fn age(fetched: i64) -> Duration {
    Duration::from_secs(unix_now().saturating_sub(fetched).max(0) as u64)
}

impl CacheEntry {
    pub(crate) fn awaits_word_sync(&self) -> bool {
        !self.lyrics.synced.is_empty() && !self.lyrics.word_synced() && age(self.fetched) > UPGRADE_TTL
    }
}

fn fold(s: &str) -> String {
    s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn track_identity(req: &Request) -> String {
    format!("{}\n{}\n{}\n{}", fold(&req.artist), fold(&req.title), fold(&req.album), req.seconds())
}

pub(crate) fn sha256_hex(data: &str) -> String {
    hex::encode(Sha256::digest(data.as_bytes()))
}

pub(crate) fn cache_key(req: &Request) -> String {
    sha256_hex(&format!("lyrics/v{CACHE_VERSION}\n{}", track_identity(req)))
}

pub(crate) fn provider_cache_key(provider: &Provider, req: &Request) -> String {
    let key = cache_key(req);
    if *provider == Provider::LRCLIB {
        return key;
    }
    sha256_hex(&format!("{provider}\n{key}"))
}

pub(crate) fn cache_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(&key[..2]).join(format!("{key}.json"))
}

pub(crate) fn load_cache(dir: Option<&Path>, key: &str) -> Option<CacheEntry> {
    let data = std::fs::read(cache_path(dir?, key)).ok()?;
    let entry: CacheEntry = serde_json::from_slice(&data).ok()?;
    if entry.version != CACHE_VERSION {
        return None;
    }
    if entry.miss && age(entry.fetched) > NEGATIVE_TTL {
        return None;
    }
    Some(entry)
}

/// Writes atomically (temp file + rename), stamping the version and fetch time.
pub(crate) fn store_cache(dir: Option<&Path>, key: &str, entry: &mut CacheEntry) {
    let Some(dir) = dir else { return };
    entry.version = CACHE_VERSION;
    entry.fetched = unix_now();
    let Ok(data) = serde_json::to_vec(entry) else { return };
    let path = cache_path(dir, key);
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let tmp = temp_path(parent);
    if std::fs::write(&tmp, &data).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

pub(crate) fn temp_path(dir: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    dir.join(format!(".tmp-{}-{}-{}", std::process::id(), nanos, NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// Removes entries older than 90 days, in the background and at most once a day.
pub(crate) fn prune(dir: Option<&Path>) {
    let Some(root) = dir else { return };
    let sentinel = root.join(PRUNE_SENTINEL);
    if let Ok(meta) = std::fs::metadata(&sentinel)
        && let Ok(modified) = meta.modified()
        && SystemTime::now().duration_since(modified).unwrap_or_default() < PRUNE_INTERVAL
    {
        return;
    }
    if std::fs::create_dir_all(root).is_err() || std::fs::write(&sentinel, b"").is_err() {
        return;
    }
    let root = root.to_path_buf();
    let Some(cutoff) = SystemTime::now().checked_sub(ENTRY_MAX_AGE) else { return };
    std::thread::spawn(move || prune_older_than(&root, cutoff));
}

pub(crate) fn prune_older_than(root: &Path, cutoff: SystemTime) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            prune_older_than(&path, cutoff);
            continue;
        }
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && let Ok(modified) = meta.modified()
            && modified <= cutoff
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{isolate, stub, write_entry};
    use crate::types::Line;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn negative_cache_expires() {
        let client = isolate();
        let key = cache_key(&Request { artist: "Nobody".into(), title: "Unknown Song".into(), ..Default::default() });
        let dir = client.cache_dir();
        write_entry(
            &client,
            &key,
            &CacheEntry {
                version: CACHE_VERSION,
                miss: true,
                fetched: unix_now() - NEGATIVE_TTL.as_secs() as i64 - 3600,
                ..Default::default()
            },
        );
        assert!(load_cache(dir, &key).is_none(), "expired negative entry was served");
        write_entry(
            &client,
            &key,
            &CacheEntry { version: CACHE_VERSION, miss: true, fetched: unix_now(), ..Default::default() },
        );
        assert!(load_cache(dir, &key).is_some(), "fresh negative entry was not served");
    }

    #[tokio::test]
    async fn stale_line_synced_entry_upgrades_to_word_sync() {
        for upgraded in [true, false] {
            let client = isolate();
            let req = Request {
                artist: "Cynthia Harrell".into(),
                title: "Snake Eater".into(),
                providers: Some(vec![Provider::LRCLIB]),
                ..Default::default()
            };
            write_entry(
                &client,
                &provider_cache_key(&Provider::LRCLIB, &req),
                &CacheEntry {
                    version: CACHE_VERSION,
                    fetched: unix_now() - UPGRADE_TTL.as_secs() as i64 - 3600,
                    source: Provider::LRCLIB,
                    lyrics: Lyrics {
                        synced: vec![Line { text: "cached".into(), ..Default::default() }],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
            let calls = Arc::new(AtomicUsize::new(0));
            let counter = calls.clone();
            stub(
                &client,
                Arc::new(move |_, _| {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move {
                        let mut line = Line { text: "refetched".into(), ..Default::default() };
                        if upgraded {
                            line.words = vec![crate::types::Word { text: "refetched".into(), ..Default::default() }];
                        }
                        Ok(Lyrics { synced: vec![line], ..Default::default() })
                    })
                }),
            );
            let mut result = None;
            for _ in 0..2 {
                result = Some(client.lookup(&req).await.unwrap());
            }
            let want = if upgraded { "refetched" } else { "cached" };
            let result = result.unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 1, "upgraded={upgraded}");
            assert_eq!(result.synced[0].text, want, "upgraded={upgraded}");
        }
    }

    #[test]
    fn cache_key_folds_identity() {
        let req = |artist: &str, title: &str, album: &str| Request {
            artist: artist.into(),
            title: title.into(),
            album: album.into(),
            duration: Duration::from_secs(180),
            ..Default::default()
        };
        let base = cache_key(&req("Cynthia Harrell", "Snake Eater", "MGS3"));
        assert_eq!(
            cache_key(&req("  CYNTHIA   Harrell ", "snake eater", "mgs3")),
            base,
            "key changed under case and whitespace folding"
        );
        assert_ne!(cache_key(&req("Cynthia Harrell", "Way to Fall", "MGS3")), base, "different tracks share a key");
    }

    #[test]
    fn prune_removes_old_entries_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("ab").join("old.json");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "{}").unwrap();
        let fresh = dir.path().join("ab").join("fresh.json");
        std::fs::write(&fresh, "{}").unwrap();
        prune_older_than(dir.path(), SystemTime::now() + Duration::from_secs(1));
        assert!(!old.exists() && !fresh.exists());
        std::fs::write(&fresh, "{}").unwrap();
        prune_older_than(dir.path(), SystemTime::now() - Duration::from_secs(3600));
        assert!(fresh.exists());
    }
}
