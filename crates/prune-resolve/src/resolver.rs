//! The resolver: cache, in-flight dedupe, prefetch, backend fallback.

use crate::backend::{ExtractRequest, StreamBackend};
use crate::config::ResolverConfig;
use crate::native::NativeBackend;
use crate::select::{is_fresh, select_format, to_resolved};
use crate::stream::{ResolveError, ResolvedStream, ResolverStatus, StreamInfo, is_video_id};
#[cfg(feature = "ytdlp")]
use crate::ytdlp::YtDlpBackend;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
#[cfg(feature = "ytdlp")]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{Semaphore, watch};

/// Prefetches running at once.
pub const PREFETCH_CONCURRENCY: usize = 2;
/// Ids per prefetch batch (one yt-dlp process resolves 4 ids in ~0.85 s vs ~0.45 s each alone).
pub const PREFETCH_BATCH: usize = 4;
/// Cache entries kept at most (oldest-expiring go first).
const CACHE_CAP: usize = 512;

type Shared = Option<Result<Arc<StreamInfo>, ResolveError>>;
/// Video id → (config epoch, everything extracted for it).
type Cache = HashMap<Arc<str>, (u64, Arc<StreamInfo>)>;

/// Resolves video ids to playable audio URLs. Cheap to clone; all clones share one cache.
#[derive(Clone)]
pub struct Resolver {
    inner: Arc<Inner>,
}

struct Inner {
    config: RwLock<Arc<ResolverConfig>>,
    /// Bumped when cookies/proxy/data dir change; older cache entries and results are ignored.
    epoch: Mutex<u64>,
    backends: Vec<Arc<dyn StreamBackend>>,
    cache: Mutex<Cache>,
    inflight: Mutex<HashMap<Arc<str>, watch::Receiver<Shared>>>,
    prefetch_slots: Arc<Semaphore>,
    runtime: Option<tokio::runtime::Handle>,
    status: Mutex<StatusNotes>,
}

#[derive(Default)]
struct StatusNotes {
    last_error: Option<String>,
    last_source: Option<String>,
    last_resolve_time: Option<Duration>,
}

impl Resolver {
    /// A resolver that tries the native backend first (unless `cfg.native` is off) and, with the
    /// `ytdlp` feature, yt-dlp after it.
    pub fn new(cfg: ResolverConfig) -> Resolver {
        let backends: Vec<Arc<dyn StreamBackend>> = vec![
            NativeBackend::new(),
            #[cfg(feature = "ytdlp")]
            YtDlpBackend::new(),
        ];
        Self::with_backends(cfg, backends)
    }

    /// A resolver that tries `backends` in order, skipping the ones not
    /// [`enabled`](StreamBackend::enabled) and trying the ones that sign in first when there are
    /// cookies. yt-dlp management (`ensure_ytdlp`, cookie export) uses the first backend that is a
    /// `YtDlpBackend`.
    pub fn with_backends(cfg: ResolverConfig, backends: Vec<Arc<dyn StreamBackend>>) -> Resolver {
        Resolver {
            inner: Arc::new(Inner {
                config: RwLock::new(Arc::new(cfg)),
                epoch: Mutex::new(0),
                backends,
                cache: Mutex::new(HashMap::new()),
                inflight: Mutex::new(HashMap::new()),
                prefetch_slots: Arc::new(Semaphore::new(PREFETCH_CONCURRENCY)),
                runtime: tokio::runtime::Handle::try_current().ok(),
                status: Mutex::new(StatusNotes::default()),
            }),
        }
    }

    pub fn config(&self) -> Arc<ResolverConfig> {
        self.inner.config.read().clone()
    }

    #[cfg(feature = "ytdlp")]
    fn ytdlp(&self) -> Option<&YtDlpBackend> {
        self.inner.backends.iter().find_map(|b| b.ytdlp())
    }

    /// A playable stream for `video_id`. Cached until 60 s before the URL expires; concurrent
    /// calls for one id share one extraction.
    pub async fn resolve(&self, video_id: &str) -> Result<ResolvedStream, ResolveError> {
        if !is_video_id(video_id) {
            return Err(ResolveError::InvalidId(video_id.to_owned()));
        }
        let cfg = self.config();
        if let Some(s) = self.cached_stream(video_id, &cfg) {
            return Ok(s);
        }
        let mut rx = {
            let mut inflight = self.inner.inflight.lock();
            match inflight.get(video_id) {
                Some(rx) => rx.clone(),
                None => {
                    let id: Arc<str> = Arc::from(video_id);
                    let (tx, rx) = watch::channel(None);
                    inflight.insert(id.clone(), rx.clone());
                    let me = self.clone();
                    // A detached task, so a caller giving up doesn't cancel it for everyone else.
                    tokio::spawn(async move { me.run_job(vec![(id, tx)], false).await });
                    rx
                }
            }
        };
        let info = match rx.wait_for(Option::is_some).await {
            Ok(v) => v.clone().expect("checked by wait_for"),
            Err(_) => Err(ResolveError::Extractor("resolve job ended without a result".into())),
        }?;
        let cfg = self.config();
        let fmt = select_format(&info.formats, &cfg.quality, cfg.prefer).ok_or(ResolveError::NoAudioFormat)?;
        // TV-client URLs answer 403 until a pre-roll ad would have finished.
        if let Some(wait) = fmt.available_at.and_then(|t| t.duration_since(SystemTime::now()).ok()) {
            tracing::debug!("{video_id}: URL is live in {wait:?}");
            tokio::time::sleep(wait + Duration::from_millis(200)).await;
        }
        Ok(to_resolved(&info, fmt))
    }

    /// Resolves `video_ids` in the background, at most [`PREFETCH_CONCURRENCY`] batches at
    /// once. Already cached or in-flight ids are skipped. Needs a tokio runtime (the
    /// current one, or the one `new` was called in).
    pub fn prefetch(&self, video_ids: &[&str]) {
        let cfg = self.config();
        let mut ids: Vec<Arc<str>> = Vec::new();
        for id in video_ids {
            if is_video_id(id) && !ids.iter().any(|x| &**x == *id) && !self.is_cached_or_inflight(id, &cfg) {
                ids.push(Arc::from(*id));
            }
        }
        if ids.is_empty() {
            return;
        }
        let Some(rt) = tokio::runtime::Handle::try_current().ok().or_else(|| self.inner.runtime.clone()) else {
            tracing::warn!("prefetch called outside a tokio runtime; skipped");
            return;
        };
        for chunk in ids.chunks(PREFETCH_BATCH) {
            let chunk = chunk.to_vec();
            let me = self.clone();
            rt.spawn(async move {
                let Ok(_permit) = me.inner.prefetch_slots.clone().acquire_owned().await else { return };
                // Things may have changed while we queued.
                let cfg = me.config();
                let mut jobs = Vec::new();
                {
                    let mut inflight = me.inner.inflight.lock();
                    for id in chunk {
                        if inflight.contains_key(&id) || me.cached_stream(&id, &cfg).is_some() {
                            continue;
                        }
                        let (tx, rx) = watch::channel(None);
                        inflight.insert(id.clone(), rx);
                        jobs.push((id, tx));
                    }
                }
                if !jobs.is_empty() {
                    me.run_job(jobs, true).await;
                }
            });
        }
    }

    /// Forgets the cached URL for `video_id` (call after a 403 mid-play); the next `resolve`
    /// extracts again. Backends may also drop the session that produced it.
    pub fn invalidate(&self, video_id: &str) {
        let removed = self.inner.cache.lock().remove(video_id);
        if let Some((_, info)) = removed {
            for b in &self.inner.backends {
                b.url_rejected(&info);
            }
        }
    }

    /// Replaces the configuration. A quality or codec change re-picks from cached formats; a
    /// cookies, proxy or data dir change drops the cache.
    pub fn set_config(&self, cfg: ResolverConfig) {
        let same = self.inner.config.read().same_session(&cfg);
        if !same {
            *self.inner.epoch.lock() += 1;
            self.inner.cache.lock().clear();
        }
        for b in &self.inner.backends {
            b.config_changed(&cfg);
        }
        *self.inner.config.write() = Arc::new(cfg);
    }

    pub async fn status(&self) -> ResolverStatus {
        let mut st = ResolverStatus::default();
        #[cfg(feature = "ytdlp")]
        if let Some(y) = self.ytdlp() {
            let cfg = self.config();
            if let Some(inst) = y.tool().current(&cfg.bin_dir()) {
                st.ytdlp_version = match inst.version {
                    Some(v) => Some(v),
                    None => crate::ytdlp::install::run_version(&inst.exe).await.ok(),
                };
                st.ytdlp_path = Some(inst.exe);
                st.ytdlp_managed = inst.managed;
                st.ytdlp_last_update_check = inst.checked_at;
            }
            st.js_runtime = y.js_runtime(&cfg);
        }
        {
            let notes = self.inner.status.lock();
            st.last_error = notes.last_error.clone();
            st.last_source = notes.last_source.clone();
            st.last_resolve_time = notes.last_resolve_time;
        }
        let epoch = *self.inner.epoch.lock();
        let now = SystemTime::now();
        st.cached = self
            .inner
            .cache
            .lock()
            .values()
            .filter(|(e, i)| *e == epoch && i.expires_at().is_some_and(|t| is_fresh(t, now)))
            .count();
        st.in_flight = self.inner.inflight.lock().len();
        st
    }

    /// Installs yt-dlp into `data_dir/bin` if missing; checks for a newer release at most once a day.
    #[cfg(feature = "ytdlp")]
    pub async fn ensure_ytdlp(&self) -> Result<PathBuf, ResolveError> {
        let y = self.ytdlp().ok_or_else(|| ResolveError::NotInstalled("no yt-dlp backend".into()))?;
        let r = y.ensure_ytdlp(&self.config()).await;
        if let Err(e) = &r {
            self.inner.status.lock().last_error = Some(e.to_string());
        }
        r
    }

    /// Exports the YouTube/Google cookies of a browser (`chrome`, `firefox`, `safari`, `edge`,
    /// `brave`, … with optional `:profile`) to a Netscape cookies file at `out`, for
    /// [`ResolverConfig::cookies_file`].
    #[cfg(feature = "ytdlp")]
    pub async fn export_browser_cookies(&self, browser: &str, out: &Path) -> Result<(), ResolveError> {
        let y = self.ytdlp().ok_or_else(|| ResolveError::NotInstalled("no yt-dlp backend".into()))?;
        y.export_browser_cookies(&self.config(), browser, out).await
    }

    fn cached_stream(&self, video_id: &str, cfg: &ResolverConfig) -> Option<ResolvedStream> {
        let epoch = *self.inner.epoch.lock();
        let info = {
            let cache = self.inner.cache.lock();
            let (e, info) = cache.get(video_id)?;
            (*e == epoch).then(|| info.clone())?
        };
        let fmt = select_format(&info.formats, &cfg.quality, cfg.prefer)?;
        let now = SystemTime::now();
        // Not yet live (ad-gated) counts as not cached, so `resolve` waits for it properly.
        if !is_fresh(fmt.expires_at, now) || fmt.available_at.is_some_and(|t| t > now) {
            return None;
        }
        Some(to_resolved(&info, fmt))
    }

    fn is_cached_or_inflight(&self, video_id: &str, cfg: &ResolverConfig) -> bool {
        self.inner.inflight.lock().contains_key(video_id) || self.cached_stream(video_id, cfg).is_some()
    }

    /// Extracts `jobs` (already registered in `inflight`), caches and publishes the results.
    async fn run_job(&self, jobs: Vec<(Arc<str>, watch::Sender<Shared>)>, background: bool) {
        let cfg = self.config();
        let epoch = *self.inner.epoch.lock();
        let ids: Vec<Arc<str>> = jobs.iter().map(|(id, _)| id.clone()).collect();
        let started = Instant::now();
        let results = self.extract(&ids, &cfg, background).await;
        let elapsed = started.elapsed();

        // Lock order everywhere: inflight before cache; never epoch/status while holding either.
        let results: Vec<Result<Arc<StreamInfo>, ResolveError>> =
            results.into_iter().map(|r| r.map(Arc::new)).collect();
        let same_epoch = *self.inner.epoch.lock() == epoch;
        {
            let mut notes = self.inner.status.lock();
            notes.last_resolve_time = Some(elapsed);
            for ((id, _), r) in jobs.iter().zip(&results) {
                match r {
                    Ok(info) => notes.last_source = Some(info.source.clone()),
                    Err(e) => {
                        tracing::warn!("resolving {id} failed: {e}");
                        notes.last_error = Some(format!("{id}: {e}"));
                    }
                }
            }
        }
        let mut inflight = self.inner.inflight.lock();
        {
            let mut cache = self.inner.cache.lock();
            if same_epoch {
                for ((id, _), r) in jobs.iter().zip(&results) {
                    if let Ok(info) = r {
                        cache.insert(id.clone(), (epoch, info.clone()));
                    }
                }
            }
            prune_cache(&mut cache);
        }
        for ((id, tx), r) in jobs.into_iter().zip(results) {
            inflight.remove(&id);
            let _ = tx.send(Some(r));
        }
        drop(inflight);
        tracing::debug!("resolved {} id(s) in {elapsed:?}{}", ids.len(), if background { " (prefetch)" } else { "" });
    }

    /// Tries each backend in turn for the ids still failing.
    async fn extract(
        &self,
        ids: &[Arc<str>],
        cfg: &ResolverConfig,
        background: bool,
    ) -> Vec<Result<StreamInfo, ResolveError>> {
        let mut results: Vec<Option<Result<StreamInfo, ResolveError>>> = vec![None; ids.len()];
        let mut last: Vec<ResolveError> = vec![ResolveError::NotInstalled("no backend".into()); ids.len()];
        for backend in self.plan(cfg) {
            let pending: Vec<usize> = (0..ids.len()).filter(|&i| results[i].is_none()).collect();
            if pending.is_empty() {
                break;
            }
            let batch: Vec<Arc<str>> = pending.iter().map(|&i| ids[i].clone()).collect();
            let out = backend.extract(ExtractRequest { video_ids: &batch, config: cfg, background }).await;
            for (&i, r) in pending.iter().zip(out) {
                match r {
                    Ok(info) => results[i] = Some(Ok(info)),
                    Err(e) if e.is_permanent() => results[i] = Some(Err(e)),
                    Err(e) => {
                        tracing::debug!("{}: backend {} failed: {e}", ids[i], backend.name());
                        last[i] = e;
                    }
                }
            }
        }
        results.into_iter().zip(last).map(|(r, e)| r.unwrap_or(Err(e))).collect()
    }
}

impl Resolver {
    /// The enabled backends in the order to try them: the ones that sign in first, then the rest
    /// as given.
    fn plan(&self, cfg: &ResolverConfig) -> Vec<&Arc<dyn StreamBackend>> {
        let mut plan: Vec<_> = self.inner.backends.iter().filter(|b| b.enabled(cfg)).collect();
        plan.sort_by_key(|b| !b.signs_in(cfg));
        plan
    }
}

fn prune_cache(cache: &mut Cache) {
    let now = SystemTime::now();
    cache.retain(|_, (_, i)| i.expires_at().is_some_and(|t| is_fresh(t, now)));
    if cache.len() > CACHE_CAP {
        let mut by_expiry: Vec<(SystemTime, Arc<str>)> =
            cache.iter().map(|(k, (_, i))| (i.expires_at().unwrap_or(now), k.clone())).collect();
        by_expiry.sort();
        for (_, k) in by_expiry.into_iter().take(cache.len() - CACHE_CAP) {
            cache.remove(&k);
        }
    }
}
