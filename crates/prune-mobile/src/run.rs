//! The running core: the same hub, player, YouTube Music client, resolver, audio engine and
//! lyrics the desktop app runs, minus the UI.

use crate::api::{Config, Event, MobileCommand, State};
use crate::bridge::{EngineAudio, ResolveAdapter, YtmCatalog};
use parking_lot::Mutex;
use prune_core::{AlbumSummary, ArtistSummary, Hub, PlayerEvent, PlaylistSummary, Settings, Track};
use prune_player::{Player, PlayerDeps};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Running {
    rt: tokio::runtime::Runtime,
    hub: Hub,
    ytm: prune_ytm::Ytm,
    resolver: prune_resolve::Resolver,
    engine: prune_audio::Engine,
    lyrics: prune_lyrics::Client,
    settings: Settings,
    sink: Sink,
    lyrics_turn: Arc<LyricsTurn>,
    _player: Player,
}

fn unix_ms(at: Instant) -> u64 {
    let ago = Instant::now().saturating_duration_since(at);
    SystemTime::now()
        .checked_sub(ago)
        .unwrap_or(SystemTime::now())
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn state_of(hub: &Hub) -> State {
    let s = hub.snapshot();
    State {
        status: s.status,
        art_url: s.track.as_ref().and_then(|t| t.art_url(544)),
        track: s.track.clone(),
        position: s.clock.position,
        rate: s.clock.rate,
        sampled_at_ms: unix_ms(s.clock.at),
        duration: s.duration(),
        volume: s.volume,
        muted: s.muted,
        shuffle: s.shuffle,
        repeat: s.repeat,
        buffering: s.buffering,
        queue: s.queue.clone(),
        queue_index: s.queue_index,
        can_next: s.can_next,
        can_previous: s.can_previous,
        error: s.error.clone(),
    }
}

impl Running {
    pub fn start(config: Config, sink: Sink) -> Result<Running, String> {
        let data = PathBuf::from(&config.data_dir);
        let cache = PathBuf::from(&config.cache_dir);
        let _ = std::fs::create_dir_all(&data);
        let _ = std::fs::create_dir_all(&cache);
        // prune-core's helpers (lyrics cache, audio disk cache) read these.
        // Every reqwest client in the core (prune-ytm, prune-lyrics, plugins) trusts the roots
        // rustls-native-certs finds, and on phones it finds none unless told where they are.
        unsafe {
            std::env::set_var("PRUNE_DATA_DIR", &data);
            std::env::set_var("PRUNE_CACHE_DIR", &cache);
            if let Some(ca) = &config.ca_file {
                std::env::set_var("SSL_CERT_FILE", ca);
            }
            if cfg!(target_os = "android") {
                std::env::set_var("SSL_CERT_DIR", "/apex/com.android.conscrypt/cacerts:/system/etc/security/cacerts");
            }
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("prune-io")
            .build()
            .map_err(|e| e.to_string())?;
        let settings = Settings::load(data.join("settings.json"));
        let hub = Hub::new();
        let ytm = prune_ytm::Ytm::new(&data);
        let mut cfg = prune_resolve::ResolverConfig::new(&data);
        // The YouTube Music sign-in's cookies, for when YouTube wants a sign-in to play.
        cfg.cookies_file = Some(prune_ytm::auth::CookieStore::new(&data).path().to_owned());
        cfg.quality = quality(
            &settings.get_value("audio.quality").and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default(),
        );
        let resolver = {
            let _g = rt.enter();
            prune_resolve::Resolver::new(cfg)
        };
        let engine = prune_audio::Engine::new(prune_audio::EngineConfig::default()).map_err(|e| e.to_string())?;
        let player = Player::spawn(PlayerDeps {
            hub: hub.clone(),
            audio: Box::new(EngineAudio::new(engine.clone())),
            resolve: Arc::new(ResolveAdapter(resolver.clone())),
            catalog: Arc::new(YtmCatalog(ytm.clone())),
            runtime: rt.handle().clone(),
            settings: settings.clone(),
        });
        let lyrics = prune_lyrics::Client::new(prune_lyrics::Options {
            cache_dir: Some(cache.join("lyrics")),
            user_agent: format!("Prune/{} (+https://prune.eat)", config.app_version),
            ..Default::default()
        });
        let running = Running {
            rt,
            hub,
            ytm,
            resolver,
            engine,
            lyrics,
            settings,
            sink,
            lyrics_turn: Arc::default(),
            _player: player,
        };
        running.pump();
        let preset = running.settings.get_value("audio.equalizer").and_then(|v| v.as_str().map(str::to_owned));
        if let Some(p) = preset {
            running.set_equalizer(&p);
        }
        Ok(running)
    }

    /// Forwards player events to the app: a fresh `state` for every change, coalesced to at most
    /// one every 50 ms, plus `seeked` and `track_ended`.
    fn pump(&self) {
        let rx = self.hub.subscribe();
        let (hub, sink) = (self.hub.clone(), self.sink.clone());
        let (lyrics, rt, turn) = (self.lyrics.clone(), self.rt.handle().clone(), self.lyrics_turn.clone());
        std::thread::Builder::new()
            .name("prune-mobile-events".into())
            .spawn(move || {
                let mut last_state = Instant::now() - Duration::from_secs(1);
                let mut dirty = false;
                loop {
                    match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(PlayerEvent::Tick(_)) => {}
                        Ok(PlayerEvent::Seeked(p)) => {
                            dirty = true;
                            sink(Event::Seeked { position: p });
                        }
                        Ok(PlayerEvent::TrackEnded(t)) => sink(Event::TrackEnded { video_id: t.id.to_string() }),
                        Ok(PlayerEvent::TrackChanged(Some(t))) => {
                            dirty = true;
                            if !t.title.is_empty() {
                                fetch_lyrics(&lyrics, &rt, &sink, &turn, &t, hub.read(|s| s.duration()));
                            }
                        }
                        Ok(_) => dirty = true,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                    if dirty && last_state.elapsed() >= Duration::from_millis(50) {
                        dirty = false;
                        last_state = Instant::now();
                        sink(Event::State(Box::new(state_of(&hub))));
                    }
                }
            })
            .ok();
    }

    fn reply(&self, id: u64, r: Result<Value, String>) {
        let ev = match r {
            Ok(value) => Event::Reply { id, ok: true, value, error: None },
            Err(e) => Event::Reply { id, ok: false, value: Value::Null, error: Some(e) },
        };
        (self.sink)(ev);
    }

    /// Runs `f` on the runtime and replies with its JSON.
    fn answer<F, T>(&self, id: u64, f: F)
    where
        F: std::future::Future<Output = Result<T, String>> + Send + 'static,
        T: serde::Serialize,
    {
        let sink = self.sink.clone();
        self.rt.spawn(async move {
            let ev = match f.await.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())) {
                Ok(value) => Event::Reply { id, ok: true, value, error: None },
                Err(e) => Event::Reply { id, ok: false, value: Value::Null, error: Some(e) },
            };
            sink(ev);
        });
    }

    pub fn command(&self, id: u64, cmd: MobileCommand) {
        let y = self.ytm.clone();
        let e = |e: prune_ytm::Error| e.to_string();
        match cmd {
            MobileCommand::Player { command } => {
                self.hub.send(command);
                self.reply(id, Ok(Value::Null));
            }
            MobileCommand::Home => self.answer(id, async move { y.home().await.map_err(e) }),
            MobileCommand::HomeMore { continuation: c } => {
                self.answer(id, async move { y.home_more(&c).await.map_err(e) })
            }
            MobileCommand::Explore => self.answer(id, async move { y.explore().await.map_err(e) }),
            MobileCommand::Search { query } => self.answer(id, async move { y.search(&query).await.map_err(e) }),
            MobileCommand::Suggestions { query } => {
                self.answer(id, async move { y.suggestions(&query).await.map_err(e) })
            }
            MobileCommand::Album { id: a } => self.answer(id, async move { y.album(&a).await.map_err(e) }),
            MobileCommand::Artist { id: a } => self.answer(id, async move { y.artist(&a).await.map_err(e) }),
            MobileCommand::Playlist { id: p } => {
                self.answer(id, async move { y.playlist_all(&p, 500).await.map_err(e) })
            }
            MobileCommand::PlaylistPage { id: p } => self.answer(id, async move { y.playlist(&p).await.map_err(e) }),
            MobileCommand::PlaylistMore { continuation: c } => {
                self.answer(id, async move { y.playlist_more(&c).await.map_err(e) })
            }
            MobileCommand::Library => self.answer(id, async move {
                if !y.is_signed_in().await {
                    return Ok(json!({ "signed_in": false }));
                }
                let (pl, al, ar, liked, hist) = tokio::join!(
                    y.library_playlists(),
                    y.library_albums(),
                    y.library_artists(),
                    y.liked_songs(),
                    y.history()
                );
                Ok(library(
                    &pl.unwrap_or_default(),
                    &al.unwrap_or_default(),
                    &ar.unwrap_or_default(),
                    &liked.map(|p| p.tracks).unwrap_or_default(),
                    &hist.unwrap_or_default(),
                ))
            }),
            MobileCommand::Mood { id: m } => self.answer(id, async move { y.mood(&m).await.map_err(e) }),
            MobileCommand::Lyrics => {
                self.lyrics_turn.forget();
                if let Some(t) = self.hub.read(|s| s.track.clone()) {
                    let dur = self.hub.read(|s| s.duration());
                    fetch_lyrics(&self.lyrics, self.rt.handle(), &self.sink, &self.lyrics_turn, &t, dur);
                }
                self.reply(id, Ok(Value::Null));
            }
            MobileCommand::LyricsChoices => {
                let Some(t) = self.hub.read(|s| s.track.clone()) else { return self.reply(id, Ok(json!([]))) };
                let (client, req) = (self.lyrics.clone(), request(&t, self.hub.read(|s| s.duration())));
                self.answer(id, async move {
                    let list = client.choices(&req).await.map_err(|e| e.to_string())?;
                    Ok(json!({ "choices": list, "chosen": client.chosen(&req) }))
                });
            }
            MobileCommand::ChooseLyrics { provider } => {
                if let Some(t) = self.hub.read(|s| s.track.clone()) {
                    let dur = self.hub.read(|s| s.duration());
                    let req = request(&t, dur);
                    let _ = self.lyrics.choose(&req, &prune_lyrics::Provider::from(provider.as_str()));
                    self.lyrics_turn.forget();
                    fetch_lyrics(&self.lyrics, self.rt.handle(), &self.sink, &self.lyrics_turn, &t, dur);
                }
                self.reply(id, Ok(Value::Null));
            }
            MobileCommand::Account => self.answer(id, async move { Ok::<_, String>(y.account().await) }),
            MobileCommand::SignIn { cookie_header } => self.answer(id, async move {
                y.set_cookie_header(&cookie_header).await.map_err(e)?;
                Ok(y.account().await)
            }),
            MobileCommand::SignOut => self.answer(id, async move { y.sign_out().await.map_err(e) }),
            MobileCommand::SetQuality { quality: q } => {
                self.settings.set_value("audio.quality", Value::String(q.clone()));
                let mut cfg = (*self.resolver.config()).clone();
                cfg.quality = quality(&q);
                self.resolver.set_config(cfg);
                self.reply(id, Ok(Value::Null));
            }
            MobileCommand::SetEqualizer { preset } => {
                self.settings.set_value("audio.equalizer", Value::String(preset.clone()));
                self.set_equalizer(&preset);
                self.reply(id, Ok(Value::Null));
            }
            MobileCommand::Settings => {
                let text = |key: &str, default: &str| {
                    self.settings
                        .get_value(key)
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| default.into())
                };
                self.reply(id, Ok(saved_settings(&text("audio.quality", "best"), &text("audio.equalizer", "flat"))));
            }
            MobileCommand::Foreground { .. } => self.reply(id, Ok(Value::Null)),
            MobileCommand::VerifyUpdate { version, file, sha256, signature } => {
                let ok = verify_update(&version, &file, &sha256, &signature);
                self.reply(id, Ok(Value::Bool(ok)));
            }
            MobileCommand::State => {
                (self.sink)(Event::State(Box::new(state_of(&self.hub))));
                self.reply(id, Ok(Value::Null));
            }
        }
    }

    fn set_equalizer(&self, preset: &str) {
        let chain = self.engine.processors();
        const ID: &str = "prune.equalizer";
        if preset == "flat" || preset.is_empty() {
            chain.remove(ID);
            return;
        }
        use prune_audio::EqPreset as P;
        let p = match preset {
            "bass" => P::BassBoost,
            "treble" => P::Treble,
            "vocal" => P::Vocal,
            "rock" => P::Rock,
            "pop" => P::Pop,
            "electronic" => P::Electronic,
            "jazz" => P::Jazz,
            "classical" => P::Classical,
            _ => return,
        };
        let eq = prune_audio::Equalizer::with_preset(p).with_id(ID);
        let _ = if chain.contains(ID) { chain.replace(ID, Box::new(eq)) } else { chain.add(Box::new(eq)) };
    }

    pub fn flush(&self) {
        self.settings.flush();
    }
}

/// The `library` reply of a signed-in account.
pub(crate) fn library(
    playlists: &[PlaylistSummary],
    albums: &[AlbumSummary],
    artists: &[ArtistSummary],
    liked: &[Track],
    history: &[Track],
) -> Value {
    json!({
        "signed_in": true,
        "playlists": playlists,
        "albums": albums,
        "artists": artists,
        "liked": liked,
        "history": history,
    })
}

/// The `settings` reply.
pub(crate) fn saved_settings(quality: &str, equalizer: &str) -> Value {
    json!({ "quality": quality, "equalizer": equalizer })
}

/// What `fetch_lyrics` sends when the lookup failed.
pub(crate) fn lyrics_failure(error: &str) -> Value {
    json!({ "found": false, "error": error })
}

fn verify_update(version: &str, file: &str, sha256: &str, signature: &str) -> bool {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let (Ok(signature), Ok(key)) = (b64.decode(signature), b64.decode(prune_update::PUBLIC_KEY)) else { return false };
    prune_update::verify_signature(prune_update::statement(version, file, sha256).as_bytes(), &signature, &key)
}

fn quality(q: &str) -> prune_resolve::Quality {
    match q {
        "high" => prune_resolve::Quality::High,
        "low" => prune_resolve::Quality::Low,
        _ => prune_resolve::Quality::Best,
    }
}

fn request(t: &Track, duration: Option<f64>) -> prune_lyrics::Request {
    prune_lyrics::Request {
        title: t.title.clone(),
        artist: t.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
        album: t.album.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
        duration: Duration::from_secs_f64(duration.or(t.duration).unwrap_or(0.0).max(0.0)),
        video_id: t.id.to_string(),
        ..Default::default()
    }
}

/// Which lyrics lookup is the latest. A slow one for the last track can finish after this track's,
/// and the app only keeps the last lyrics it is sent.
#[derive(Default)]
struct LyricsTurn(Mutex<(u64, Option<Arc<str>>)>);

impl LyricsTurn {
    /// The new lookup's number, or `None` when the latest one is already for this track.
    fn start(&self, id: &Arc<str>) -> Option<u64> {
        let mut turn = self.0.lock();
        if turn.1.as_ref() == Some(id) {
            return None;
        }
        *turn = (turn.0 + 1, Some(id.clone()));
        Some(turn.0)
    }

    /// Lets the next lookup be for the same track again.
    fn forget(&self) {
        self.0.lock().1 = None;
    }

    /// Runs `send` unless a later lookup has started.
    fn finish(&self, number: u64, send: impl FnOnce()) {
        let turn = self.0.lock();
        if turn.0 == number {
            send();
        }
    }
}

fn fetch_lyrics(
    client: &prune_lyrics::Client,
    rt: &tokio::runtime::Handle,
    sink: &Sink,
    turn: &Arc<LyricsTurn>,
    t: &Arc<Track>,
    duration: Option<f64>,
) {
    let Some(number) = turn.start(&t.id) else { return };
    let (client, sink, req, id) = (client.clone(), sink.clone(), request(t, duration), t.id.to_string());
    let turn = turn.clone();
    rt.spawn(async move {
        let result = match client.lookup(&req).await {
            Ok(r) => serde_json::to_value(&r).unwrap_or(Value::Null),
            Err(e) => lyrics_failure(&e.to_string()),
        };
        turn.finish(number, || sink(Event::Lyrics { video_id: id, result }));
    });
}

#[cfg(test)]
mod tests {
    use super::{LyricsTurn, verify_update};

    // A latest.json entry the release key signed (scripts/sign-release.sh).
    const SHA: &str = "39d7f9ab3ddc3f4ec8f6e30aa1f7fcfb5cce053a0e4e30462e190c8ef5b5e5f1";
    const SIGNATURE: &str = "6NSiwgkToi9wuzFGWetPxsukmrNbf/fTsYeOp8OhRxVuk1zecDZfWZQt4BvhnYSWmFjmZOLQrL7UqKw+Aa/gCg==";

    #[test]
    fn a_late_lookup_for_the_last_track_sends_nothing() {
        let turn = LyricsTurn::default();
        let mut sent = Vec::new();
        let last = turn.start(&"last".into()).unwrap();
        let playing = turn.start(&"playing".into()).unwrap();
        assert!(turn.start(&"playing".into()).is_none(), "looked up twice");
        turn.finish(playing, || sent.push("playing"));
        turn.finish(last, || sent.push("last"));
        assert_eq!(sent, ["playing"]);
    }

    #[test]
    fn updates_need_the_release_keys_signature() {
        assert!(verify_update("0.1.99", "Prune.apk", SHA, SIGNATURE));
        assert!(!verify_update("0.1.100", "Prune.apk", SHA, SIGNATURE));
        assert!(!verify_update("0.1.99", "Prune-linux-x86_64.AppImage", SHA, SIGNATURE));
        assert!(!verify_update("0.1.99", "Prune.apk", &SHA.replace('3', "4"), SIGNATURE));
        assert!(!verify_update("0.1.99", "Prune.apk", SHA, "not base64"));
    }
}
