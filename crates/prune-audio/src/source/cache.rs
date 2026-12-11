//! Bounded on-disk cache of finished downloads, least recently used evicted first (by bytes).

use parking_lot::Mutex;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct DiskCache {
    dir: PathBuf,
    max_bytes: u64,
    lock: Mutex<()>,
}

impl DiskCache {
    pub fn new(dir: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            dir: dir.into(),
            max_bytes,
            lock: Mutex::new(()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, key: &str) -> PathBuf {
        let safe: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(120)
            .collect();
        // Different keys that sanitize the same still get different files.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in key.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        self.dir.join(format!("{safe}-{h:016x}.bin"))
    }

    /// The cached bytes for `key`, marking them recently used.
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let _g = self.lock.lock();
        let path = self.path(key);
        let data = fs::read(&path).ok()?;
        if let Ok(f) = fs::File::options().append(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        Some(data)
    }

    pub fn put(&self, key: &str, data: &[u8]) {
        if data.len() as u64 > self.max_bytes {
            return;
        }
        let _g = self.lock.lock();
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let path = self.path(key);
        let tmp = path.with_extension("part");
        if fs::write(&tmp, data).is_err() || fs::rename(&tmp, &path).is_err() {
            let _ = fs::remove_file(&tmp);
            return;
        }
        self.evict();
    }

    fn evict(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((
                    m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    m.len(),
                    e.path(),
                ))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        files.sort_by_key(|f| f.0);
        for (_, len, path) in files {
            if total <= self.max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total -= len;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_by_bytes() {
        let dir = std::env::temp_dir().join(format!("prune-audio-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = DiskCache::new(&dir, 250);
        cache.put("a", &[1; 100]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        cache.put("b", &[2; 100]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(cache.get("a").unwrap().len(), 100); // touch a: b is now the oldest
        std::thread::sleep(std::time::Duration::from_millis(20));
        cache.put("c/d?", &[3; 100]);
        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none());
        assert_eq!(cache.get("c/d?").unwrap()[0], 3);
        let _ = fs::remove_dir_all(&dir);
    }
}
