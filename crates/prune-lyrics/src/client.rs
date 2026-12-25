//! The [`Client`]: sidecars, the chosen source, the cache and the provider race.
//! Ported from `lyrics.go` and the Client half of `choice.go`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use parking_lot::{Mutex, RwLock};
use tokio::task::JoinSet;

use crate::cache::{CacheEntry, cache_key, load_cache, provider_cache_key, store_cache};
use crate::choice::{choice_of, choice_path};
use crate::error::Error;
use crate::providers::{Http, Options, Resolve, Source, builtins};
use crate::score::{pick, problem_with};
use crate::sidecar::from_sidecar;
use crate::types::{Attribution, Choice, LyricsResult, Provider, Request, default_providers};

const RATE_BURST: f64 = 10.0;
const RATE_REFILL: f64 = 0.5;
const SYNC_GRACE: Duration = Duration::from_secs(2);
// Times the sync grace the rest get while no answer has words timed to their ends.
const WORD_ENDS_WAIT: u32 = 3;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(12);

struct RateBucket {
    tokens: f64,
    last: Instant,
}

type Flight = Shared<BoxFuture<'static, Result<LyricsResult, Error>>>;

/// Safe to share between tasks (it is an `Arc`). Rate limits and request coalescing are per
/// Client, so make one and keep it.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").field("cache_dir", &self.inner.cache_dir).finish_non_exhaustive()
    }
}

struct Inner {
    cache_dir: Option<PathBuf>,
    upgrade: bool,
    sync_grace: Mutex<Duration>,
    sources: RwLock<HashMap<Provider, Source>>,
    resolve: Option<Resolve>,
    flights: Mutex<HashMap<String, Flight>>,
    rate: Mutex<HashMap<Provider, RateBucket>>,
}

type Named = (Provider, Source);

impl Client {
    pub fn new(opts: Options) -> Self {
        let http = Arc::new(Http::new(&opts.user_agent));
        let sources = builtins(&http);
        Client {
            inner: Arc::new(Inner {
                cache_dir: opts.cache_dir,
                upgrade: !opts.disable_upgrade,
                sync_grace: Mutex::new(SYNC_GRACE),
                sources: RwLock::new(sources),
                resolve: opts.resolve,
                flights: Mutex::new(HashMap::new()),
                rate: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Where the cache and choices live, if anywhere.
    pub fn cache_dir(&self) -> Option<&Path> {
        self.inner.cache_dir.as_deref()
    }

    /// The source picked with [`Self::choose`] when it has lyrics, else a sidecar file, else the
    /// best of the cache and the providers. No lyrics is `found: false`, not an error. No
    /// returned text can open an html tag.
    ///
    /// Needs a tokio runtime. Dropping the future stops waiting; a lookup already racing the
    /// providers finishes in the background for whoever asks next (and the cache).
    pub async fn lookup(&self, req: &Request) -> Result<LyricsResult, Error> {
        let chosen = self.chosen(req);
        let sidecar = from_sidecar(&req.file_url);
        if let Some(sidecar) = &sidecar
            && chosen.as_ref().is_none_or(|c| *c == Provider::SIDECAR)
        {
            return Ok(sidecar.without_markup());
        }
        let providers = self.inner.requested(req)?;
        if let Some(chosen) = &chosen
            && let Some(result) = self.inner.clone().lookup_chosen(&providers, chosen, req).await
        {
            return Ok(result.without_markup());
        }
        if let Some(sidecar) = sidecar {
            return Ok(sidecar.without_markup());
        }
        if providers.is_empty() {
            return Ok(LyricsResult::default());
        }
        let names: Vec<&str> = providers.iter().map(|(id, _)| id.as_str()).collect();
        let key = format!("{}/{}/{}", cache_key(req), req.cache_only, names.join(","));
        let flight = {
            let mut flights = self.inner.flights.lock();
            match flights.get(&key) {
                Some(flight) => flight.clone(),
                None => {
                    let inner = self.inner.clone();
                    let req = req.clone();
                    let flight_key = key.clone();
                    let handle = tokio::spawn(async move {
                        let result = inner.clone().lookup_providers(providers, req).await;
                        inner.flights.lock().remove(&flight_key);
                        result
                    });
                    let flight: Flight =
                        async move { handle.await.unwrap_or_else(|e| Err(Error::Io(e.to_string()))) }.boxed().shared();
                    flights.insert(key, flight.clone());
                    flight
                }
            }
        };
        flight.await.map(|result| result.without_markup())
    }

    /// Every source that has lyrics for the track: the sidecar file, then the providers in
    /// request order. Waits for each provider (up to 12 seconds), where [`Self::lookup`] stops
    /// early.
    pub async fn choices(&self, req: &Request) -> Result<Vec<Choice>, Error> {
        let providers = self.inner.requested(req)?;
        let mut choices = Vec::with_capacity(providers.len() + 1);
        if let Some(sidecar) = from_sidecar(&req.file_url) {
            choices.push(choice_of(&sidecar));
        }
        let deadline = tokio::time::Instant::now() + LOOKUP_TIMEOUT;
        let mut set = self.inner.ask(&providers, req);
        let mut results: Vec<Option<LyricsResult>> = vec![None; providers.len()];
        for _ in 0..providers.len() {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                joined = set.join_next() => {
                    let Some(Ok((index, result))) = joined else { break };
                    results[index] = result.ok();
                }
            }
        }
        for result in results.into_iter().flatten() {
            if !result.found {
                continue;
            }
            let mut choice = choice_of(&result);
            choice.problem = problem_with(req, &result.lyrics);
            choices.push(choice);
        }
        Ok(choices)
    }

    /// Makes [`Self::lookup`] return `source`'s lyrics for the track whenever `source` has them,
    /// ahead of a sidecar file and the ranking. [`Provider::SIDECAR`] is a valid source; an empty
    /// provider forgets the choice.
    pub fn choose(&self, req: &Request, source: &Provider) -> Result<(), Error> {
        let path = choice_path(self.cache_dir(), req).ok_or(Error::NoChoicePath)?;
        if source.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, source.as_str())?;
        Ok(())
    }

    /// The source stored by [`Self::choose`], if any.
    pub fn chosen(&self, req: &Request) -> Option<Provider> {
        let path = choice_path(self.cache_dir(), req)?;
        let data = std::fs::read_to_string(path).ok()?;
        let id = data.trim();
        (!id.is_empty()).then(|| Provider::new(id))
    }

    /// Removes cache entries older than 90 days, on a background thread, at most once a day.
    pub fn prune(&self) {
        crate::cache::prune(self.cache_dir());
    }

    /// The attribution a provider id credits, built in or resolved.
    pub fn source_attribution(&self, provider: &Provider) -> Attribution {
        self.inner.source(provider).map(|s| s.attribution).unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn sync_grace(&self) -> Duration {
        *self.inner.sync_grace.lock()
    }

    #[cfg(test)]
    pub(crate) fn set_sync_grace(&self, grace: Duration) {
        *self.inner.sync_grace.lock() = grace;
    }
}

impl Inner {
    fn source(&self, provider: &Provider) -> Option<Source> {
        if let Some(source) = self.sources.read().get(provider) {
            return Some(source.clone());
        }
        self.resolve.as_ref().and_then(|resolve| resolve(provider))
    }

    /// The request's providers in order, once each. A track without an artist or title has none.
    fn requested(&self, req: &Request) -> Result<Vec<Named>, Error> {
        if req.artist.is_empty() || req.title.is_empty() {
            return Ok(Vec::new());
        }
        let providers = req.providers.clone().unwrap_or_else(default_providers);
        let mut seen = HashSet::with_capacity(providers.len());
        let mut ordered = Vec::with_capacity(providers.len());
        for provider in providers {
            if seen.contains(&provider) {
                continue;
            }
            let source = self.source(&provider).ok_or_else(|| Error::UnknownProvider(provider.to_string()))?;
            seen.insert(provider.clone());
            ordered.push((provider, source));
        }
        Ok(ordered)
    }

    /// Starts every provider at once. Dropping the set cancels the ones still out.
    fn ask(self: &Arc<Self>, providers: &[Named], req: &Request) -> JoinSet<(usize, Result<LyricsResult, Error>)> {
        let mut set = JoinSet::new();
        for (index, (id, source)) in providers.iter().enumerate() {
            let inner = self.clone();
            let (id, source, req) = (id.clone(), source.clone(), req.clone());
            set.spawn(async move {
                let result = std::panic::AssertUnwindSafe(inner.lookup_provider(id, source, req))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| Err(Error::Io("lyrics provider panicked".into())));
                (index, result)
            });
        }
        set
    }

    /// Races all providers; once one has lyrics with words timed to their ends, the rest get at
    /// most the sync grace, and three times that while the lyrics found are timed more coarsely.
    async fn lookup_providers(self: Arc<Self>, providers: Vec<Named>, req: Request) -> Result<LyricsResult, Error> {
        let deadline = tokio::time::Instant::now() + LOOKUP_TIMEOUT;
        let sync_grace = *self.sync_grace.lock();
        let mut set = self.ask(&providers, &req);
        let mut results: Vec<Option<Result<LyricsResult, Error>>> = vec![None; providers.len()];
        let mut grace: Option<tokio::time::Instant> = None;
        let mut remaining = providers.len();
        while remaining > 0 {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    return pick(&req, &found(&results)).ok_or_else(|| Error::Timeout("lyrics lookup: context deadline exceeded".into()));
                }
                _ = tokio::time::sleep_until(grace.unwrap_or(deadline)), if grace.is_some() => {
                    return Ok(pick(&req, &found(&results)).unwrap_or_default());
                }
                joined = set.join_next() => {
                    let Some(joined) = joined else { break };
                    if let Ok((index, result)) = joined {
                        results[index] = Some(result);
                    }
                    remaining -= 1;
                }
            }
            let found = found(&results);
            let wait = if found.iter().any(|r| r.is_some_and(|r| r.found && r.lyrics.word_ends())) {
                sync_grace
            } else if found.iter().any(|r| r.is_some_and(|r| r.found)) {
                sync_grace * WORD_ENDS_WAIT
            } else {
                continue;
            };
            let until = tokio::time::Instant::now() + wait;
            grace = Some(grace.map_or(until, |g| g.min(until)));
        }
        drop(set);
        if let Some(best) = pick(&req, &found(&results)) {
            return Ok(best);
        }
        // A provider that says "no lyrics" outranks one that merely failed to answer.
        let mut lookup_err = Error::NotFound;
        for response in results.into_iter().flatten() {
            match response {
                Ok(_) => return Ok(LyricsResult::default()),
                Err(e) => lookup_err = e,
            }
        }
        Err(lookup_err)
    }

    async fn lookup_chosen(
        self: Arc<Self>,
        providers: &[Named],
        chosen: &Provider,
        req: &Request,
    ) -> Option<LyricsResult> {
        let (id, source) = providers.iter().find(|(id, _)| id == chosen)?.clone();
        let result =
            tokio::time::timeout(LOOKUP_TIMEOUT, self.lookup_provider(id, source, req.clone())).await.ok()?.ok()?;
        result.found.then_some(result)
    }

    async fn lookup_provider(
        self: Arc<Self>,
        id: Provider,
        source: Source,
        req: Request,
    ) -> Result<LyricsResult, Error> {
        let key = provider_cache_key(&id, &req);
        let dir = self.cache_dir.as_deref();
        if let Some(mut entry) = load_cache(dir, &key) {
            if self.upgrade && !req.cache_only && entry.awaits_word_sync() {
                self.upgrade_cache(&key, &id, &source, &req, &mut entry).await;
            }
            return Ok(from_cache(entry, &source.attribution));
        }
        if req.cache_only {
            return Ok(LyricsResult::default());
        }
        if !self.allow_request(&id) {
            return Err(Error::RateLimited);
        }
        match (source.fetch)(req.clone()).await {
            Err(Error::Uncached) => Ok(LyricsResult::default()),
            Err(e) if !e.is_not_found() => Err(e),
            Ok(found) if !found.is_empty() => {
                store_cache(
                    dir,
                    &key,
                    &mut CacheEntry { source: id.clone(), lyrics: found.clone(), ..Default::default() },
                );
                Ok(LyricsResult {
                    found: true,
                    source: id,
                    cached: false,
                    attribution: source.attribution.with(&found.credit),
                    lyrics: found,
                })
            }
            _ => {
                store_cache(dir, &key, &mut CacheEntry { miss: true, ..Default::default() });
                Ok(LyricsResult::default())
            }
        }
    }

    /// Swaps a line-synced entry for word sync once the provider has it. The entry is restamped
    /// either way, so the provider is asked once per upgrade period.
    async fn upgrade_cache(&self, key: &str, id: &Provider, source: &Source, req: &Request, entry: &mut CacheEntry) {
        if !self.allow_request(id) {
            return;
        }
        match (source.fetch)(req.clone()).await {
            Err(e) if !e.is_not_found() => return,
            Ok(found) if found.word_synced() => entry.lyrics = found,
            _ => {}
        }
        store_cache(self.cache_dir.as_deref(), key, entry);
    }

    fn allow_request(&self, provider: &Provider) -> bool {
        let mut rate = self.rate.lock();
        let now = Instant::now();
        let bucket = rate.entry(provider.clone()).or_insert(RateBucket { tokens: RATE_BURST, last: now });
        bucket.tokens = RATE_BURST.min(bucket.tokens + now.duration_since(bucket.last).as_secs_f64() * RATE_REFILL);
        bucket.last = now;
        if bucket.tokens < 1.0 {
            return false;
        }
        bucket.tokens -= 1.0;
        true
    }
}

fn found(results: &[Option<Result<LyricsResult, Error>>]) -> Vec<Option<&LyricsResult>> {
    results.iter().map(|r| r.as_ref().and_then(|r| r.as_ref().ok())).collect()
}

fn from_cache(entry: CacheEntry, attribution: &Attribution) -> LyricsResult {
    if entry.miss {
        return LyricsResult { cached: true, ..Default::default() };
    }
    LyricsResult {
        found: true,
        source: entry.source,
        cached: true,
        attribution: attribution.with(&entry.lyrics.credit),
        lyrics: entry.lyrics,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cache::{CACHE_VERSION, cache_path, unix_now};
    use crate::lrc::MAX_LINES;
    use crate::providers::classify_status;
    use crate::types::{Line, Lyrics, Word};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) type Stub = Arc<dyn Fn(Provider, Request) -> BoxFuture<'static, Result<Lyrics, Error>> + Send + Sync>;

    /// A client with its own cache dir and a 10 ms sync grace.
    pub(crate) fn isolate() -> Client {
        let dir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
        let client = Client::new(Options { cache_dir: Some(dir.path().to_path_buf()), ..Default::default() });
        client.set_sync_grace(Duration::from_millis(10));
        client
    }

    /// Replaces every built-in provider's fetch.
    pub(crate) fn stub(client: &Client, fetch: Stub) {
        let mut sources = client.inner.sources.write();
        for (provider, source) in sources.iter_mut() {
            let fetch = fetch.clone();
            let provider = provider.clone();
            source.fetch = Arc::new(move |req| fetch(provider.clone(), req));
        }
    }

    pub(crate) fn deny_network(client: &Client) {
        stub(client, Arc::new(|_, _| Box::pin(async { panic!("lyrics lookup reached the network") })));
    }

    pub(crate) fn write_entry(client: &Client, key: &str, entry: &CacheEntry) {
        let path = cache_path(client.cache_dir().unwrap(), key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(entry).unwrap()).unwrap();
    }

    pub(crate) fn track_with_sidecar(dir: &Path) -> String {
        std::fs::write(dir.join("track.lrc"), "[00:11.82]What a thrill").unwrap();
        format!("file://{}", dir.join("track.flac").display())
    }

    fn req(providers: &[Provider]) -> Request {
        Request {
            artist: "Artist".into(),
            title: "Track".into(),
            providers: Some(providers.to_vec()),
            ..Default::default()
        }
    }

    fn plain(text: &str) -> Lyrics {
        Lyrics { plain: text.into(), ..Default::default() }
    }

    #[tokio::test]
    async fn cache_only_never_fetches() {
        let client = isolate();
        deny_network(&client);
        let result = client
            .lookup(&Request {
                artist: "Cynthia Harrell".into(),
                title: "Snake Eater".into(),
                cache_only: true,
                providers: Some(vec![Provider::LRCLIB]),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(!result.found);
    }

    #[tokio::test]
    async fn waits_longer_for_words_timed_to_their_ends() {
        let client = isolate();
        client.set_sync_grace(Duration::from_millis(100));
        stub(
            &client,
            Arc::new(|provider, _| {
                Box::pin(async move {
                    let end = if provider == Provider::BETTER_LYRICS {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        2.0
                    } else {
                        0.0
                    };
                    let words = vec![Word { start: 1.0, end, text: "Hello".into() }];
                    Ok(Lyrics {
                        synced: vec![Line { start: 1.0, text: "Hello".into(), words, ..Default::default() }],
                        ..Default::default()
                    })
                })
            }),
        );
        let result = client.lookup(&req(&[Provider::BETTER_LYRICS, Provider::LRCLIB])).await.unwrap();
        assert_eq!(result.source, Provider::BETTER_LYRICS);
    }

    #[tokio::test]
    async fn caches_miss_and_does_not_refetch() {
        let client = isolate();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        stub(
            &client,
            Arc::new(move |_, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(Error::NotFound) })
            }),
        );
        let req = Request {
            artist: "Nobody".into(),
            title: "Unknown Song".into(),
            providers: Some(vec![Provider::LRCLIB]),
            ..Default::default()
        };
        for _ in 0..2 {
            client.lookup(&req).await.unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn uncached_by_provider_is_not_stored_as_miss() {
        let client = isolate();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        stub(
            &client,
            Arc::new(move |_, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(classify_status(401)) })
            }),
        );
        let req = Request {
            artist: "Cynthia Harrell".into(),
            title: "Snake Eater".into(),
            providers: Some(vec![Provider::BETTER_LYRICS]),
            ..Default::default()
        };
        for _ in 0..2 {
            let result = client.lookup(&req).await.unwrap();
            assert!(!result.found);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn separates_duration() {
        let client = isolate();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        stub(
            &client,
            Arc::new(move |_, req| {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    if req.duration == Duration::from_secs(180) {
                        Err(Error::NotFound)
                    } else {
                        Ok(plain("long recording"))
                    }
                })
            }),
        );
        let mut r = Request {
            artist: "Artist".into(),
            title: "Track".into(),
            album: "Album".into(),
            duration: Duration::from_secs(180),
            providers: Some(vec![Provider::LRCLIB]),
            ..Default::default()
        };
        client.lookup(&r).await.unwrap();
        r.duration = Duration::from_secs(240);
        let result = client.lookup(&r).await.unwrap();
        assert!(result.found && calls.load(Ordering::SeqCst) == 2);
    }

    #[tokio::test]
    async fn coalesces_before_rate_limit() {
        let client = isolate();
        client.inner.rate.lock().insert(Provider::LRCLIB, RateBucket { tokens: 1.0, last: Instant::now() });
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let (s, r) = (started.clone(), release.clone());
        stub(
            &client,
            Arc::new(move |_, _| {
                let (s, r) = (s.clone(), r.clone());
                Box::pin(async move {
                    s.notify_one();
                    let _ = r.acquire().await;
                    Ok(plain("line"))
                })
            }),
        );
        let request = req(&[Provider::LRCLIB]);
        let mut tasks = Vec::new();
        let first = {
            let (client, request) = (client.clone(), request.clone());
            tokio::spawn(async move { client.lookup(&request).await })
        };
        started.notified().await;
        for _ in 0..RATE_BURST as usize {
            let (client, request) = (client.clone(), request.clone());
            tasks.push(tokio::spawn(async move { client.lookup(&request).await }));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        release.add_permits(100);
        first.await.unwrap().unwrap();
        for task in tasks {
            task.await.unwrap().expect("coalesced lookup failed");
        }
    }

    #[test]
    fn lrclib_plain_lyrics_line_limit() {
        let err = crate::lrclib::decode_lrclib(crate::lrclib::LrclibRecord {
            plain_lyrics: "line\n".repeat(MAX_LINES + 1),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(err, Error::TooLarge);
    }

    /// Signals when the provider's future is dropped, as Go's stub watched ctx.Done.
    struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    #[tokio::test]
    async fn concurrent_provider_priority_and_cancellation() {
        for high_found in [true, false] {
            let client = isolate();
            let release_high = Arc::new(tokio::sync::Semaphore::new(0));
            let lower_ready = Arc::new(tokio::sync::Semaphore::new(0));
            let last_started = Arc::new(tokio::sync::Semaphore::new(0));
            let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
            let cancel_tx = Arc::new(Mutex::new(Some(cancel_tx)));
            let (rh, lr, ls, ct) = (release_high.clone(), lower_ready.clone(), last_started.clone(), cancel_tx.clone());
            stub(
                &client,
                Arc::new(move |provider, _| {
                    let (rh, lr, ls, ct) = (rh.clone(), lr.clone(), ls.clone(), ct.clone());
                    Box::pin(async move {
                        match provider.as_str() {
                            "betterlyrics" => {
                                let _ = rh.acquire().await;
                                if high_found { Ok(plain("highest priority")) } else { Err(Error::NotFound) }
                            }
                            "lrclib" => {
                                lr.add_permits(1);
                                Ok(plain("second priority"))
                            }
                            _ => {
                                let _guard = DropSignal(ct.lock().take());
                                ls.add_permits(1);
                                std::future::pending::<()>().await;
                                unreachable!()
                            }
                        }
                    })
                }),
            );
            let lookup = {
                let client = client.clone();
                tokio::spawn(async move {
                    client.lookup(&req(&[Provider::BETTER_LYRICS, Provider::LRCLIB, Provider::LYRICS_PLUS])).await
                })
            };
            let _ = lower_ready.acquire().await.unwrap();
            let _ = last_started.acquire().await.unwrap();
            assert!(!lookup.is_finished(), "lower priority won before the first provider finished");
            release_high.add_permits(1);
            let result = lookup.await.unwrap().unwrap();
            let want = if high_found { Provider::BETTER_LYRICS } else { Provider::LRCLIB };
            assert_eq!(result.source, want);
            tokio::time::timeout(Duration::from_secs(1), cancel_rx)
                .await
                .expect("unused provider was not canceled")
                .unwrap();
        }
    }

    #[tokio::test]
    async fn line_sync_outranks_plain_at_higher_priority() {
        let client = isolate();
        client.set_sync_grace(Duration::from_secs(60));
        let plain_ready = Arc::new(tokio::sync::Semaphore::new(0));
        let ready = plain_ready.clone();
        stub(
            &client,
            Arc::new(move |provider, _| {
                let ready = ready.clone();
                Box::pin(async move {
                    if provider == Provider::BETTER_LYRICS {
                        ready.add_permits(10);
                        return Ok(plain("plain"));
                    }
                    let _ = ready.acquire().await;
                    Ok(Lyrics {
                        synced: vec![crate::types::Line {
                            start: 1.0,
                            text: "line synced".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    })
                })
            }),
        );
        let result = client.lookup(&req(&[Provider::BETTER_LYRICS, Provider::LRCLIB])).await.unwrap();
        assert_eq!(result.source, Provider::LRCLIB);
    }

    #[tokio::test]
    async fn provider_cache_and_disabled_providers() {
        let client = isolate();
        let calls = Arc::new(Mutex::new(HashMap::<Provider, usize>::new()));
        let seen = calls.clone();
        stub(
            &client,
            Arc::new(move |provider, _| {
                *seen.lock().entry(provider.clone()).or_default() += 1;
                Box::pin(async move {
                    if provider == Provider::BETTER_LYRICS { Err(Error::NotFound) } else { Ok(plain("cached line")) }
                })
            }),
        );
        let mut r = req(&[Provider::BETTER_LYRICS, Provider::LYRICS_PLUS]);
        for _ in 0..2 {
            let result = client.lookup(&r).await.unwrap();
            assert_eq!(result.source, Provider::LYRICS_PLUS);
        }
        assert_eq!(*calls.lock(), HashMap::from([(Provider::BETTER_LYRICS, 1), (Provider::LYRICS_PLUS, 1)]));
        r.providers = Some(Vec::new());
        let result = client.lookup(&r).await.unwrap();
        assert!(!result.found && calls.lock().len() == 2);
        r.providers = Some(vec![Provider::LRCLIB]);
        client.lookup(&r).await.unwrap();
        assert!(calls.lock().len() == 3 && calls.lock()[&Provider::LRCLIB] == 1);
    }

    #[tokio::test]
    async fn provider_failure_falls_back() {
        let client = isolate();
        stub(
            &client,
            Arc::new(|provider, _| {
                Box::pin(async move {
                    if provider == Provider::BETTER_LYRICS {
                        Err(Error::Http("provider unavailable".into()))
                    } else {
                        Ok(plain("usable lyrics"))
                    }
                })
            }),
        );
        let result = client.lookup(&req(&[Provider::BETTER_LYRICS, Provider::LYRICS_PLUS])).await.unwrap();
        assert!(result.found && result.plain == "usable lyrics");
    }

    #[tokio::test]
    async fn provider_errors_are_not_cached() {
        let client = isolate();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        stub(
            &client,
            Arc::new(move |_, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(Error::Status(503)) })
            }),
        );
        for _ in 0..2 {
            assert!(client.lookup(&req(&[Provider::BETTER_LYRICS])).await.is_err(), "provider error was hidden");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2, "transient provider failure was cached as missing lyrics");
    }

    #[tokio::test]
    async fn definite_miss_outranks_provider_failure() {
        let client = isolate();
        stub(
            &client,
            Arc::new(|provider, _| {
                Box::pin(async move {
                    if provider == Provider::BETTER_LYRICS { Err(Error::Status(429)) } else { Ok(Lyrics::default()) }
                })
            }),
        );
        let result = client.lookup(&req(&[Provider::BETTER_LYRICS, Provider::LRCLIB])).await.unwrap();
        assert!(!result.found, "a failing provider hid a real miss");
    }

    #[tokio::test]
    async fn every_provider_failing_stays_an_error() {
        let client = isolate();
        stub(&client, Arc::new(|_, _| Box::pin(async { Err(Error::Status(429)) })));
        assert!(
            client.lookup(&req(&[Provider::BETTER_LYRICS, Provider::LRCLIB])).await.is_err(),
            "a total provider outage was reported as missing lyrics"
        );
    }

    #[tokio::test]
    async fn nil_providers_use_defaults() {
        let client = isolate();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        stub(
            &client,
            Arc::new(move |provider, _| {
                seen.lock().push(provider);
                Box::pin(async { Err(Error::NotFound) })
            }),
        );
        client.lookup(&Request::new("Artist", "Track")).await.unwrap();
        assert_eq!(asked.lock().len(), default_providers().len());
    }

    #[tokio::test]
    async fn unknown_provider_is_an_error() {
        let client = isolate();
        assert_eq!(
            client.lookup(&req(&[Provider::new("nope")])).await.unwrap_err(),
            Error::UnknownProvider("nope".into())
        );
    }

    #[tokio::test]
    async fn cache_entries_round_trip_the_json_shape() {
        let client = isolate();
        let r = req(&[Provider::LRCLIB]);
        write_entry(
            &client,
            &cache_key(&r),
            &CacheEntry {
                version: CACHE_VERSION,
                fetched: unix_now(),
                source: Provider::LRCLIB,
                lyrics: plain("from disk"),
                ..Default::default()
            },
        );
        deny_network(&client);
        let result = client.lookup(&r).await.unwrap();
        assert!(result.found && result.cached && result.plain == "from disk");
        let raw = std::fs::read_to_string(cache_path(client.cache_dir().unwrap(), &cache_key(&r))).unwrap();
        assert!(raw.starts_with(r#"{"v":8,"fetched":"#) && raw.contains(r#""source":"lrclib""#), "{raw}");
    }
}
