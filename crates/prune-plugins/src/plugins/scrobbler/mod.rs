//! Scrobbler: Last.fm and ListenBrainz, ported from Pear's `scrobbler` plugin.
//!
//! "Now playing" goes out on every track start and resume (as in Pear); the scrobble once the
//! track has been *listened to* for half its length or 4 minutes (see `timing`). Scrobbles that
//! can't be sent wait in an offline queue under the data dir and are retried with backoff.

pub mod lastfm;
pub mod listenbrainz;
pub mod queue;
pub mod timing;

use crate::api::{Host, Plugin, PluginCx, PluginMeta, PluginSettings, SettingKind, SettingSpec};
use crate::plugins::util::{Shutdown, event_stream};
use lastfm::{AuthError, LastFm};
use listenbrainz::ListenBrainz;
use parking_lot::Mutex;
use prune_core::{Hub, PlaybackStatus, PlayerEvent, Track};
use queue::{Flush, Queue, Service};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use timing::{Input, Output, Timer};
use tokio::sync::Notify;

// Setting keys. Pear nests these under `scrobblers.lastfm` / `scrobblers.listenbrainz`.
pub const OTHER_MEDIA: &str = "scrobbleOtherMedia";
pub const ALT_TITLES: &str = "alternativeTitles";
pub const ALT_ARTIST: &str = "alternativeArtist";
pub const LFM_ENABLED: &str = "lastfmEnabled";
pub const LFM_STATUS: &str = "lastfmStatus";
pub const LFM_CONNECT: &str = "lastfmConnect";
pub const LFM_DISCONNECT: &str = "lastfmDisconnect";
pub const LFM_KEY: &str = "lastfmApiKey";
pub const LFM_SECRET: &str = "lastfmSecret";
pub const LFM_ROOT: &str = "lastfmApiRoot";
/// Not shown: kept in the plugin's settings like Pear's `sessionKey`/`token`.
pub const LFM_SESSION: &str = "lastfmSessionKey";
pub const LFM_USER: &str = "lastfmUser";
pub const LFM_TOKEN: &str = "lastfmToken";
pub const LB_ENABLED: &str = "listenbrainzEnabled";
pub const LB_TOKEN: &str = "listenbrainzToken";
pub const LB_ROOT: &str = "listenbrainzApiRoot";

/// One listen as both services want it; also what the offline queue stores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listen {
    pub artist: String,
    pub track: String,
    #[serde(default)]
    pub album: Option<String>,
    /// Whole seconds.
    #[serde(default)]
    pub duration: Option<u64>,
    /// Unix seconds when the listen started.
    pub timestamp: u64,
    #[serde(default)]
    pub url: String,
}

impl Listen {
    /// Pear's title/artist choice: `alternativeArtist` picks the primary artist ("DECO27 &
    /// PinocchioP" → "DECO27"); Prune has no alternative titles, so `alternativeTitles` keeps
    /// the title.
    pub fn new(t: &Track, duration: Option<f64>, timestamp: u64, alt_artist: bool) -> Self {
        let artist = match t.artists.first() {
            Some(a) if alt_artist => a.name.clone(),
            _ => t.artist_line(),
        };
        Self {
            artist,
            track: t.title.clone(),
            album: t.album.as_ref().map(|a| a.name.clone()).filter(|a| !a.is_empty()),
            duration: duration.or(t.duration).map(|d| d.round().max(0.0) as u64),
            timestamp,
            url: t.watch_url(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SubmitError {
    /// Network trouble or a temporary service error: keep it and try later.
    Retry(String),
    /// The service refused it for good.
    Drop(String),
    /// Last.fm error 9: the session key is no longer valid.
    BadSession,
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The services as currently configured (read fresh for every submission, so connecting or
/// changing the token takes effect at once).
struct Services {
    lastfm: Option<(LastFm, String)>,
    listenbrainz: Option<ListenBrainz>,
}

impl Services {
    fn read(s: &PluginSettings, http: &reqwest::Client) -> Self {
        let lastfm = (s.bool(LFM_ENABLED) && !s.str(LFM_SESSION).is_empty()).then(|| {
            let lf =
                LastFm { http: http.clone(), root: s.str(LFM_ROOT), key: s.str(LFM_KEY), secret: s.str(LFM_SECRET) };
            (lf, s.str(LFM_SESSION))
        });
        let token = s.str(LB_TOKEN);
        let root = s.str(LB_ROOT);
        let listenbrainz = (s.bool(LB_ENABLED) && !token.is_empty() && !root.is_empty()).then(|| ListenBrainz {
            http: http.clone(),
            root,
            token,
        });
        Self { lastfm, listenbrainz }
    }
}

fn lastfm_client(s: &PluginSettings, http: &reqwest::Client) -> LastFm {
    LastFm { http: http.clone(), root: s.str(LFM_ROOT), key: s.str(LFM_KEY), secret: s.str(LFM_SECRET) }
}

fn set_status(settings: &PluginSettings, host: &Arc<dyn Host>, text: &str) {
    settings.set(LFM_STATUS, Value::String(text.to_owned()));
    host.refresh();
}

fn connected_status(settings: &PluginSettings) -> String {
    if settings.str(LFM_SESSION).is_empty() {
        "Not connected".into()
    } else {
        match settings.str(LFM_USER) {
            u if u.is_empty() => "Connected".into(),
            u => format!("Connected as {u}"),
        }
    }
}

/// Everything the background work shares.
#[derive(Clone)]
struct Ctx {
    settings: PluginSettings,
    host: Arc<dyn Host>,
    http: reqwest::Client,
    queue: Arc<Mutex<Queue>>,
    kick: Arc<Notify>,
}

impl Ctx {
    fn bad_session(&self) {
        self.settings.set(LFM_SESSION, Value::String(String::new()));
        set_status(&self.settings, &self.host, "Session expired: press Connect Last.fm");
        self.host.toast("Last.fm session expired. Reconnect it in the Scrobbler settings.");
    }

    fn enqueue(&self, s: Service, l: Listen) {
        self.queue.lock().push(s, l);
        self.kick.notify_one();
    }

    async fn now_playing(&self, l: Listen) {
        let sv = Services::read(&self.settings, &self.http);
        if let Some((lf, sk)) = &sv.lastfm {
            match lf.now_playing(sk, &l).await {
                Err(SubmitError::BadSession) => self.bad_session(),
                Err(e) => tracing::debug!("last.fm now playing: {e:?}"),
                Ok(()) => {}
            }
        }
        if let Some(lb) = &sv.listenbrainz
            && let Err(e) = lb.playing_now(&l).await
        {
            tracing::debug!("listenbrainz playing now: {e:?}");
        }
    }

    async fn scrobble(&self, l: Listen) {
        let sv = Services::read(&self.settings, &self.http);
        if let Some((lf, sk)) = &sv.lastfm {
            match lf.scrobble(sk, std::slice::from_ref(&l)).await {
                Ok(()) => {}
                Err(SubmitError::Drop(e)) => tracing::warn!("last.fm rejected scrobble: {e}"),
                Err(SubmitError::BadSession) => {
                    self.bad_session();
                    self.enqueue(Service::LastFm, l.clone());
                }
                Err(SubmitError::Retry(e)) => {
                    tracing::info!("last.fm scrobble queued: {e}");
                    self.enqueue(Service::LastFm, l.clone());
                }
            }
        }
        if let Some(lb) = &sv.listenbrainz {
            match lb.listens(std::slice::from_ref(&l)).await {
                Ok(()) => {}
                Err(SubmitError::Retry(e)) => {
                    tracing::info!("listenbrainz listen queued: {e}");
                    self.enqueue(Service::ListenBrainz, l);
                }
                Err(e) => tracing::warn!("listenbrainz rejected listen: {e:?}"),
            }
        }
    }

    /// Try to send everything queued. `true` when nothing sendable is left.
    async fn flush(&self) -> bool {
        self.queue.lock().prune(unix_now());
        let sv = Services::read(&self.settings, &self.http);
        let mut done = true;
        if let Some((lf, sk)) = &sv.lastfm {
            let r = queue::flush(&self.queue, Service::LastFm, lastfm::MAX_BATCH, |chunk| {
                let (lf, sk) = (lf.clone(), sk.clone());
                async move { lf.scrobble(&sk, &chunk).await }
            })
            .await;
            if r == Flush::Stopped {
                done = false;
            }
        }
        if let Some(lb) = &sv.listenbrainz {
            let r = queue::flush(&self.queue, Service::ListenBrainz, listenbrainz::MAX_BATCH, |chunk| {
                let lb = lb.clone();
                async move { lb.listens(&chunk).await }
            })
            .await;
            if r == Flush::Stopped {
                done = false;
            }
        }
        done
    }
}

const RETRY_MIN: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(30 * 60);

/// Retries the offline queue: right away on start, then with doubling backoff while it isn't
/// empty.
async fn retry_loop(ctx: Ctx, stop: Shutdown) {
    let mut backoff = RETRY_MIN;
    let mut first = true;
    loop {
        if !first {
            let wait = if ctx.queue.lock().pending.is_empty() { Duration::from_secs(24 * 3600) } else { backoff };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                // Something was queued: wait the backoff from now before trying.
                _ = ctx.kick.notified() => continue,
                _ = stop.wait() => return,
            }
        }
        first = false;
        if stop.is_set() {
            return;
        }
        if ctx.queue.lock().pending.is_empty() {
            continue;
        }
        backoff = if ctx.flush().await { RETRY_MIN } else { (backoff * 2).min(RETRY_MAX) };
    }
}

fn input_for(ev: &PlayerEvent) -> Option<Input> {
    Some(match ev {
        PlayerEvent::TrackChanged(t) => Input::Track(t.clone(), t.as_ref().and_then(|t| t.duration)),
        PlayerEvent::StatusChanged(s) => Input::Playing(*s == PlaybackStatus::Playing),
        PlayerEvent::Seeked(p) => Input::Seeked(*p),
        PlayerEvent::DurationChanged(d) => Input::Duration(*d),
        PlayerEvent::TrackEnded(_) => Input::Ended,
        PlayerEvent::Tick(_) | PlayerEvent::Buffering(_) | PlayerEvent::RateChanged(_) => Input::Tick,
        _ => return None,
    })
}

fn current_rate(hub: &Hub) -> f64 {
    hub.read(|s| if s.is_playing() && !s.buffering { s.clock.rate } else { 0.0 })
}

async fn event_loop(hub: Hub, ctx: Ctx, stop: Shutdown) {
    let mut events = event_stream(&hub, &stop);
    let mut timer = Timer::new(ctx.settings.bool(OTHER_MEDIA));
    // Pick up whatever is already playing.
    let (track, duration, playing) = hub.read(|s| (s.track.clone(), s.duration(), s.is_playing()));
    let mut outputs = Vec::new();
    if track.is_some() {
        let now = Instant::now();
        outputs.extend(timer.feed(Input::Track(track, duration), now, unix_now(), 0.0));
        outputs.extend(timer.feed(Input::Playing(playing), now, unix_now(), current_rate(&hub)));
    }
    loop {
        for out in outputs.drain(..) {
            let alt_artist = ctx.settings.bool(ALT_ARTIST);
            let ctx = ctx.clone();
            match out {
                Output::NowPlaying(t, d) => {
                    let l = Listen::new(&t, d, unix_now(), alt_artist);
                    tokio::spawn(async move { ctx.now_playing(l).await });
                }
                Output::Scrobble { track, duration, started_at } => {
                    let l = Listen::new(&track, duration, started_at, alt_artist);
                    tokio::spawn(async move { ctx.scrobble(l).await });
                }
            }
        }
        let ev = tokio::select! {
            ev = events.recv() => match ev { Some(ev) => ev, None => return },
            _ = stop.wait() => return,
        };
        let Some(input) = input_for(&ev) else { continue };
        let rate = match &ev {
            PlayerEvent::Tick(c) => c.rate,
            PlayerEvent::StatusChanged(s) if *s != PlaybackStatus::Playing => 0.0,
            _ => current_rate(&hub),
        };
        outputs = timer.feed(input, Instant::now(), unix_now(), rate);
    }
}

/// Last.fm's desktop auth: get a token, send the user to approve it, then poll
/// `auth.getSession` until they do (or `timeout`).
pub async fn connect_lastfm(
    lf: LastFm,
    settings: PluginSettings,
    host: Arc<dyn Host>,
    stop: Shutdown,
    open_url: impl Fn(&str) -> Result<(), String>,
    poll: Duration,
    timeout: Duration,
) -> Result<String, String> {
    set_status(&settings, &host, "Asking Last.fm for a token…");
    let token = match lf.get_token().await {
        Ok(t) => t,
        Err(e) => {
            let msg = format!("Couldn't reach Last.fm: {e:?}");
            set_status(&settings, &host, &msg);
            return Err(msg);
        }
    };
    settings.set(LFM_TOKEN, Value::String(token.clone()));
    let url = lf.auth_url(&token);
    if let Err(e) = open_url(&url) {
        host.toast(&format!("Open this page to connect Last.fm: {url} ({e})"));
    }
    set_status(&settings, &host, "Waiting for you to allow access in the browser…");
    let deadline = Instant::now() + timeout;
    loop {
        if stop.sleep(poll).await {
            set_status(&settings, &host, &connected_status(&settings));
            return Err("cancelled".into());
        }
        match lf.get_session(&token).await {
            Ok((key, name)) => {
                settings.set(LFM_SESSION, Value::String(key));
                settings.set(LFM_USER, Value::String(name.clone()));
                settings.set(LFM_TOKEN, Value::String(String::new()));
                set_status(&settings, &host, &connected_status(&settings));
                host.toast(&format!("Last.fm connected as {name}"));
                return Ok(name);
            }
            Err(AuthError::Pending) if Instant::now() < deadline => {}
            Err(AuthError::Pending) => {
                let msg = "Last.fm authorization timed out: press Connect again";
                set_status(&settings, &host, msg);
                return Err(msg.into());
            }
            Err(AuthError::Failed(e)) => {
                let msg = format!("Last.fm authorization failed: {e}");
                set_status(&settings, &host, &msg);
                return Err(msg);
            }
        }
    }
}

#[derive(Default)]
pub struct Scrobbler {
    stop: Option<Shutdown>,
    auth: Option<Shutdown>,
}

impl Plugin for Scrobbler {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "scrobbler",
            name: "Scrobbler",
            description: "Scrobble what you listen to to Last.fm and ListenBrainz.",
            default_enabled: false,
            pear: &["scrobbler"],
        }
    }

    fn settings(&self) -> Vec<SettingSpec> {
        vec![
            SettingSpec::toggle(
                OTHER_MEDIA,
                "Scrobble other media",
                "Also scrobble podcasts and other videos, not just songs and music videos.",
                true,
            ),
            SettingSpec::toggle(
                ALT_TITLES,
                "Use alternative titles",
                "Use a track's alternative (e.g. original-script) title when YouTube Music has one.",
                true,
            ),
            SettingSpec::toggle(
                ALT_ARTIST,
                "Use alternative artist",
                "Scrobble only the primary artist (\"DECO27 & PinocchioP\" → \"DECO27\").",
                true,
            ),
            SettingSpec::toggle(LFM_ENABLED, "Last.fm", "Scrobble to Last.fm.", false),
            SettingSpec::status(LFM_STATUS, "Last.fm account"),
            SettingSpec::action(
                LFM_CONNECT,
                "Connect Last.fm",
                "Opens Last.fm in your browser to allow Prune to scrobble.",
            ),
            SettingSpec::action(LFM_DISCONNECT, "Disconnect Last.fm", "Forget the Last.fm session."),
            SettingSpec::text(
                LFM_KEY,
                "Last.fm API key",
                "Pear's key by default; use your own from last.fm/api/account/create.",
                lastfm::PEAR_API_KEY,
            ),
            SettingSpec {
                key: LFM_SECRET,
                label: "Last.fm API secret",
                help: "The shared secret that goes with the API key.",
                kind: SettingKind::Text { secret: true, placeholder: "" },
                default: Value::String(lastfm::PEAR_SECRET.into()),
            },
            SettingSpec::text(LFM_ROOT, "Last.fm API root", "", lastfm::DEFAULT_API_ROOT),
            SettingSpec::toggle(LB_ENABLED, "ListenBrainz", "Submit listens to ListenBrainz.", false),
            SettingSpec::secret(LB_TOKEN, "ListenBrainz user token", "From listenbrainz.org/settings."),
            SettingSpec::text(LB_ROOT, "ListenBrainz API root", "", listenbrainz::DEFAULT_API_ROOT),
        ]
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        self.stop();
        let stop = Shutdown::new();
        let queue = Arc::new(Mutex::new(Queue::load(&cx.host.data_dir())));
        let ctx = Ctx {
            settings: cx.settings.clone(),
            host: cx.host.clone(),
            http: cx.http.clone(),
            queue,
            kick: Arc::new(Notify::new()),
        };
        set_status(&cx.settings, &cx.host, &connected_status(&cx.settings));
        if cx.settings.bool(LFM_ENABLED) && cx.settings.str(LFM_SESSION).is_empty() {
            cx.host.toast("Scrobbler: press \"Connect Last.fm\" in its settings to start scrobbling to Last.fm.");
        }
        cx.rt.spawn(event_loop(cx.hub.clone(), ctx.clone(), stop.clone()));
        cx.rt.spawn(retry_loop(ctx, stop.clone()));
        self.stop = Some(stop);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            s.trigger();
        }
    }

    fn action(&mut self, key: &str, cx: &PluginCx) {
        match key {
            LFM_CONNECT => {
                if let Some(a) = self.auth.take() {
                    a.trigger();
                }
                let stop = Shutdown::new();
                self.auth = Some(stop.clone());
                let lf = lastfm_client(&cx.settings, &cx.http);
                let (settings, host) = (cx.settings.clone(), cx.host.clone());
                cx.rt.spawn(async move {
                    let opener = |url: &str| open::that_detached(url).map_err(|e| e.to_string());
                    let _ = connect_lastfm(
                        lf,
                        settings,
                        host,
                        stop,
                        opener,
                        Duration::from_secs(3),
                        Duration::from_secs(10 * 60),
                    )
                    .await;
                });
            }
            LFM_DISCONNECT => {
                if let Some(a) = self.auth.take() {
                    a.trigger();
                }
                for k in [LFM_SESSION, LFM_USER, LFM_TOKEN] {
                    cx.settings.set(k, Value::String(String::new()));
                }
                set_status(&cx.settings, &cx.host, "Not connected");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
