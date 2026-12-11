//! Settings: one JSON file, a section per plugin plus the app's own. Reads are from memory; a
//! write marks the store dirty and a background thread saves it (never on the UI thread).

use parking_lot::RwLock;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone)]
pub struct Settings {
    inner: Arc<Inner>,
}

struct Inner {
    path: Option<PathBuf>,
    data: RwLock<Map<String, Value>>,
    dirty: AtomicBool,
}

impl Settings {
    /// Settings kept only in memory (tests, headless snapshots).
    pub fn in_memory() -> Self {
        Self { inner: Arc::new(Inner { path: None, data: RwLock::new(Map::new()), dirty: AtomicBool::new(false) }) }
    }

    /// Loads `path` (missing or broken files start empty) and saves changes there.
    pub fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let data = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        let s = Self {
            inner: Arc::new(Inner { path: Some(path), data: RwLock::new(data), dirty: AtomicBool::new(false) }),
        };
        let weak = Arc::downgrade(&s.inner);
        std::thread::Builder::new()
            .name("prune-settings".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    let Some(inner) = weak.upgrade() else { break };
                    if inner.dirty.swap(false, Ordering::AcqRel) {
                        save(&inner);
                    }
                }
            })
            .ok();
        s
    }

    /// A section deserialized as `T`; missing or mismatched fields fall back to `T::default()`.
    pub fn get<T: DeserializeOwned + Default>(&self, section: &str) -> T {
        let data = self.inner.data.read();
        data.get(section).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
    }

    pub fn get_value(&self, section: &str) -> Option<Value> {
        self.inner.data.read().get(section).cloned()
    }

    pub fn set<T: Serialize>(&self, section: &str, value: &T) {
        if let Ok(v) = serde_json::to_value(value) {
            self.set_value(section, v);
        }
    }

    pub fn set_value(&self, section: &str, value: Value) {
        self.inner.data.write().insert(section.to_owned(), value);
        self.inner.dirty.store(true, Ordering::Release);
    }

    /// Change one section in place.
    pub fn update<T: Serialize + DeserializeOwned + Default>(&self, section: &str, f: impl FnOnce(&mut T)) -> T {
        let mut v: T = self.get(section);
        f(&mut v);
        self.set(section, &v);
        v
    }

    pub fn flush(&self) {
        if self.inner.dirty.swap(false, Ordering::AcqRel) {
            save(&self.inner);
        }
    }
}

fn save(inner: &Inner) {
    let Some(path) = &inner.path else { return };
    let bytes = match serde_json::to_vec_pretty(&*inner.data.read()) {
        Ok(b) => b,
        Err(_) => return,
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Where Prune keeps its files.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("PRUNE_DATA_DIR") {
        return PathBuf::from(d);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Application Support/Prune");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("Prune");
        }
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(x).join("prune");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config/prune");
    }
    PathBuf::from(".prune")
}

pub fn cache_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("PRUNE_CACHE_DIR") {
        return PathBuf::from(d);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Caches/Prune");
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(x) = std::env::var_os("XDG_CACHE_HOME") {
            return PathBuf::from(x).join("prune");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".cache/prune");
        }
    }
    data_dir().join("cache")
}
