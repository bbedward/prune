//! The offline queue: scrobbles that couldn't be sent, kept in `scrobbler-queue.json` under the
//! data dir and retried in batches.

use super::{Listen, SubmitError};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "scrobbler-queue.json";
/// Last.fm rejects scrobbles older than 14 days.
pub const LASTFM_MAX_AGE: u64 = 14 * 24 * 3600;
/// Don't grow without bound if a service is down for months.
pub const MAX_PER_SERVICE: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    LastFm,
    ListenBrainz,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    #[serde(default)]
    pub lastfm: Vec<Listen>,
    #[serde(default)]
    pub listenbrainz: Vec<Listen>,
}

impl Pending {
    pub fn list(&self, s: Service) -> &Vec<Listen> {
        match s {
            Service::LastFm => &self.lastfm,
            Service::ListenBrainz => &self.listenbrainz,
        }
    }

    pub fn list_mut(&mut self, s: Service) -> &mut Vec<Listen> {
        match s {
            Service::LastFm => &mut self.lastfm,
            Service::ListenBrainz => &mut self.listenbrainz,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lastfm.is_empty() && self.listenbrainz.is_empty()
    }
}

/// The queue and the file it lives in.
pub struct Queue {
    pub path: PathBuf,
    pub pending: Pending,
}

impl Queue {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let pending = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { path, pending }
    }

    pub fn save(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if self.pending.is_empty() {
            let _ = std::fs::remove_file(&self.path);
            return;
        }
        let Ok(bytes) = serde_json::to_vec_pretty(&self.pending) else { return };
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    pub fn push(&mut self, s: Service, l: Listen) {
        let list = self.pending.list_mut(s);
        if !list.contains(&l) {
            list.push(l);
        }
        let over = list.len().saturating_sub(MAX_PER_SERVICE);
        list.drain(..over);
        self.save();
    }

    /// Drop Last.fm entries it would reject as too old.
    pub fn prune(&mut self, now: u64) {
        let before = self.pending.lastfm.len();
        self.pending.lastfm.retain(|l| l.timestamp + LASTFM_MAX_AGE > now);
        if self.pending.lastfm.len() != before {
            self.save();
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Flush {
    /// Nothing left for this service.
    Done,
    /// Stopped on a retryable error (or a bad session); the rest stays queued.
    Stopped,
}

/// Send `s`'s queued listens in batches of `batch` through `send`. Accepted and permanently
/// rejected batches leave the queue; a retryable failure stops the flush.
pub async fn flush<F, Fut>(queue: &parking_lot::Mutex<Queue>, s: Service, batch: usize, mut send: F) -> Flush
where
    F: FnMut(Vec<Listen>) -> Fut,
    Fut: Future<Output = Result<(), SubmitError>>,
{
    loop {
        let chunk: Vec<Listen> = {
            let q = queue.lock();
            q.pending.list(s).iter().take(batch).cloned().collect()
        };
        if chunk.is_empty() {
            return Flush::Done;
        }
        match send(chunk.clone()).await {
            Ok(()) | Err(SubmitError::Drop(_)) => {
                let mut q = queue.lock();
                let list = q.pending.list_mut(s);
                // Only the flusher removes, and only from the front, so the chunk is still there.
                if list.len() >= chunk.len() && list[..chunk.len()] == chunk[..] {
                    list.drain(..chunk.len());
                } else {
                    list.retain(|l| !chunk.contains(l));
                }
                q.save();
            }
            Err(SubmitError::Retry(_) | SubmitError::BadSession) => return Flush::Stopped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    fn l(ts: u64) -> Listen {
        Listen {
            track: format!("T{ts}"),
            artist: "A".into(),
            album: None,
            duration: Some(200),
            timestamp: ts,
            url: String::new(),
        }
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "prune-scrobbler-q-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn persists_and_reloads() {
        let dir = tmp();
        let mut q = Queue::load(&dir);
        assert!(q.pending.is_empty());
        q.push(Service::LastFm, l(1));
        q.push(Service::LastFm, l(1));
        q.push(Service::ListenBrainz, l(2));
        let back = Queue::load(&dir);
        assert_eq!(back.pending.lastfm, vec![l(1)], "duplicates are ignored");
        assert_eq!(back.pending.listenbrainz, vec![l(2)]);
        assert!(dir.join(FILE_NAME).exists());
    }

    #[test]
    fn prunes_old_lastfm_entries() {
        let dir = tmp();
        let mut q = Queue::load(&dir);
        q.push(Service::LastFm, l(100));
        q.push(Service::LastFm, l(LASTFM_MAX_AGE + 500));
        q.prune(LASTFM_MAX_AGE + 200);
        assert_eq!(q.pending.lastfm, vec![l(LASTFM_MAX_AGE + 500)]);
    }

    #[tokio::test]
    async fn flushes_in_batches_and_stops_on_retry() {
        let dir = tmp().join("flush");
        let mut q = Queue::load(&dir);
        for i in 0..120 {
            q.push(Service::LastFm, l(i));
        }
        let q = Mutex::new(q);
        let mut sizes = Vec::new();
        let mut calls = 0;
        let r = flush(&q, Service::LastFm, 50, |chunk| {
            sizes.push(chunk.len());
            calls += 1;
            let fail = calls == 3;
            async move { if fail { Err(SubmitError::Retry("offline".into())) } else { Ok(()) } }
        })
        .await;
        assert_eq!(r, Flush::Stopped);
        assert_eq!(sizes, vec![50, 50, 20]);
        assert_eq!(q.lock().pending.lastfm.len(), 20);
        assert_eq!(Queue::load(&dir).pending.lastfm.len(), 20, "saved after each batch");

        let r = flush(&q, Service::LastFm, 50, |_| async { Err(SubmitError::Drop("bad".into())) }).await;
        assert_eq!(r, Flush::Done, "permanently rejected scrobbles are dropped");
        assert!(q.lock().pending.is_empty());
        assert!(!dir.join(FILE_NAME).exists());
    }
}
