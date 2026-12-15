//! Prune: a native YouTube Music player.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(clippy::too_many_arguments)]

mod actions;
mod api;
mod art;
mod audio;
mod builtin;
#[cfg(test)]
mod damage_tests;
mod demo;
mod extras;
mod host;
mod icons;
mod inbox;
mod live;
mod lyrics;
mod menu;
mod route;
#[cfg(test)]
mod search_tests;
mod signin;
mod state;
mod tray;
mod update;
mod views;

use inbox::{Inbox, Msg};
use prune_core::{Command, Hub, PlayerEvent, Settings};
use rune::{AppSpec, Chrome, KeyEvent, Tx};
use state::{App, Load, SERVICES, Services};
use std::sync::Arc;

pub const VERSION: &str = match option_env!("PRUNE_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

fn setup(s: &mut App, waker: rune::Waker) {
    let (inbox, rx) = Inbox::new(waker.clone());
    let w = waker.clone();
    s.sv.hub.on_event(move || w());
    s.art = Some(art::Art::new(waker, inbox.clone(), s.sv.rt.clone()));
    s.inbox = Some(inbox.clone());
    if let Some(h) = &s.sv.extras.host {
        *h.inbox.lock() = Some(inbox.clone());
        if h.resolver.is_some() {
            update::start(inbox.clone());
        }
    }
    s.rx = Some(rx);
    s.ensure_loaded();
    let api = s.sv.api.clone();
    let settings = s.sv.settings.clone();
    s.sv.rt.spawn(async move {
        let mut acct = api.account().await;
        if acct.is_none() {
            acct = signin::renew(&settings, api).await;
        }
        inbox.send(Msg::Account(acct));
    });
}

fn poll(s: &mut App, _t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    while let Ok(e) = s.events.try_recv() {
        changed = true;
        if let PlayerEvent::TrackChanged(Some(_)) = e
            && s.side == state::Side::Lyrics
            && s.side_shown()
        {
            // fetched below once the snapshot is fresh
        }
    }
    if changed {
        s.snap = s.sv.hub.snapshot();
        lyrics::track_changed(s);
    }
    let msgs: Vec<Msg> = s.rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
    for m in msgs {
        changed = true;
        match m {
            Msg::Page(route, r) => {
                s.pages.insert(
                    route,
                    match r {
                        Ok(p) => Load::Ready(p),
                        Err(e) => Load::Failed(e),
                    },
                );
            }
            Msg::LyricsResult(key, r) => lyrics::landed(s, key, r),
            Msg::LyricsChoices(key, list, chosen) => {
                if s.lyrics_key.as_deref() == Some(key.as_str()) {
                    s.lyrics_view.set_choices(Some(list), chosen);
                }
            }
            Msg::Art(url, bytes, color, thumb) => {
                if let Some(a) = &s.art {
                    a.landed(url, bytes, color, thumb, s.scale);
                }
            }
            Msg::Lyrics(id, r) => {
                s.lyrics.insert(
                    id,
                    match r {
                        Ok(l) => Load::Ready(l),
                        Err(e) => Load::Failed(e),
                    },
                );
            }
            Msg::Suggestions(q, list) => {
                if s.search.text.trim() == q {
                    s.suggestions = list;
                    s.suggestions.truncate(8);
                    s.sugg_active = None;
                }
            }
            Msg::Account(a) => {
                let changed_acct = s.account.is_some() != a.is_some();
                s.account = a;
                if changed_acct {
                    s.pages.clear();
                    s.ensure_loaded();
                }
            }
            Msg::Toast(t) => s.toast(t),
            Msg::SignInDone(m) => {
                s.signing_in = false;
                if let Some(m) = m {
                    s.toast(m);
                }
            }
            Msg::Refresh => {}
        }
    }
    // Lyric accents follow the cover once its pixels arrive.
    if let Some(url) = s.snap.track.as_ref().and_then(|t| views::common::art_url(&t.thumbnails, 56.0, s.scale))
        && s.accent_url.as_deref() != Some(url.as_str())
        && let Some(th) = s.art.as_ref().and_then(|a| a.thumb(&url))
    {
        lyrics::accents(s, &th, 64, 64);
        s.accent_url = Some(url);
        changed = true;
    }
    let clock = s.snap.clock;
    changed |= s.lyrics_view.poll(&clock, tx);
    s.visualizer = views::plugin_on(s, "visualizer");
    if s.visualizer && s.snap.status == prune_core::PlaybackStatus::Playing {
        tx.wake_after(std::time::Duration::from_millis(33));
        changed = true;
    }
    if let Some((_, at)) = &s.toast {
        let left = std::time::Duration::from_secs(3).saturating_sub(at.elapsed());
        if left.is_zero() {
            s.toast = None;
            changed = true;
        } else {
            tx.wake_after(left);
        }
    }
    changed
}

fn on_key(s: &mut App, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    if ev.is_command('f') || ev.is_command('l') {
        s.search.focused = true;
        return true;
    }
    if ev.is_command('[') {
        s.back();
        return true;
    }
    if ev.is_command(']') {
        s.forward();
        return true;
    }
    if ev.is_command(',') {
        s.go(route::Route::Settings);
        return true;
    }
    if s.search.focused {
        return false;
    }
    let rune::Key::Text(t) = &ev.key else { return false };
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    match t.as_str() {
        " " => s.send(Command::PlayPause),
        "l" => s.send(Command::ToggleLike),
        "+" | "=" => s.send(Command::VolumeBy(0.05)),
        "-" => s.send(Command::VolumeBy(-0.05)),
        _ => return false,
    }
    true
}

fn scene_playing(s: &mut App) {
    let tracks: Vec<prune_core::Track> = (0..12)
        .map(|i| {
            let mut t = prune_core::Track::new(format!("demo{i:04}"), format!("Song {i}"));
            t.duration = Some(200.0);
            t
        })
        .collect();
    s.send(Command::PlayTracks { tracks, start: 0, source: prune_core::QueueSource::None });
}

/// Playing, with the lyrics pane open.
fn scene_lyrics(s: &mut App) {
    scene_playing(s);
    s.side = state::Side::Lyrics;
    s.inspector.set_open(true);
    s.cover = true;
}

/// A video id from an id, a watch URL or a youtu.be link.
pub fn video_id_from(s: &str) -> Option<String> {
    if let Some(i) = s.find("v=") {
        return Some(s[i + 2..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect());
    }
    if let Some(i) = s.find("youtu.be/") {
        return Some(s[i + 9..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect());
    }
    (s.len() == 11).then(|| s.to_owned())
}

fn main() {
    rune::prewarm_gpu();
    let demo = std::env::args().any(|a| a == "--demo")
        || (std::env::var_os("PRUNE_LIVE").is_none() && std::env::args().any(|a| a == "--snap" || a == "--tree"));
    let Launch { app, settings, player, _session } = launch(demo);
    app.run();
    settings.flush();
    drop(player);
}

/// What the window runs on, kept alive until it closes.
struct Launch {
    app: rune::App<App>,
    settings: Settings,
    player: prune_player::Player,
    _session: Option<prune_session::SessionHandle>,
}

/// The process's one runtime: `SERVICES` keeps its handle, so it outlives every `Launch`.
static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();

/// The services, the player and the app, with made-up music in `demo`.
fn launch(demo: bool) -> Launch {
    let rt = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .thread_name("prune-io")
            .build()
            .expect("tokio runtime")
    });
    let settings =
        if demo { Settings::in_memory() } else { Settings::load(prune_core::data_dir().join("settings.json")) };
    let hub = Hub::new();
    let data = prune_core::data_dir();
    let mut live_resolver = None;
    let mut live_ytm = None;
    let (api, resolve, catalog): (Arc<dyn api::Api>, Arc<dyn prune_player::Resolve>, Arc<dyn prune_player::Catalog>) =
        if demo {
            let api: Arc<dyn api::Api> = Arc::new(demo::DemoApi);
            (api.clone(), Arc::new(demo::DemoResolve), Arc::new(demo::ApiCatalog(api)))
        } else {
            let ytm = prune_ytm::Ytm::new(&data);
            let mut cfg = prune_resolve::ResolverConfig::new(&data);
            cfg.quality =
                match settings.get_value("audio.quality").and_then(|v| v.as_str().map(str::to_owned)).as_deref() {
                    Some("high") => prune_resolve::Quality::High,
                    Some("low") => prune_resolve::Quality::Low,
                    _ => prune_resolve::Quality::Best,
                };
            let cookies = data.join("cookies.txt");
            if cookies.exists() {
                cfg.cookies_file = Some(cookies);
            }
            let resolver = {
                let _g = rt.enter();
                prune_resolve::Resolver::new(cfg)
            };
            let r2 = resolver.clone();
            rt.spawn(async move {
                let _ = r2.ensure_ytdlp().await;
            });
            live::set_resolver(resolver.clone());
            live_resolver = Some(resolver.clone());
            live_ytm = Some(ytm.clone());
            (
                Arc::new(live::YtmApi(ytm.clone())),
                Arc::new(live::ResolveAdapter(resolver)),
                Arc::new(live::YtmCatalog(ytm)),
            )
        };
    let pitch = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let engine = if demo { None } else { prune_audio::Engine::new(prune_audio::EngineConfig::default()).ok() };
    let audio_box: Box<dyn prune_player::Audio> = match &engine {
        Some(e) => Box::new(audio::EngineAudio::new(e.clone(), pitch.clone())),
        None => Box::new(demo::SilentAudio::new()),
    };
    let audio_host: Option<Arc<dyn prune_plugins::AudioHost>> =
        engine.clone().map(|e| Arc::new(audio::EngineHost::new(e, pitch.clone())) as Arc<dyn prune_plugins::AudioHost>);
    let player = prune_player::Player::spawn(prune_player::PlayerDeps {
        hub: hub.clone(),
        audio: audio_box,
        resolve,
        catalog,
        runtime: rt.handle().clone(),
        settings: settings.clone(),
    });
    let session =
        if demo { None } else { prune_session::start(hub.clone(), prune_session::SessionOptions::default()).ok() };
    let host = Arc::new(host::AppHost {
        rt: rt.handle().clone(),
        http: reqwest::Client::builder().user_agent(format!("Prune/{VERSION}")).build().unwrap_or_default(),
        audio: audio_host,
        player: Arc::new(host::PlayerOpts { opts: player.options_handle(), settings: settings.clone() }),
        api: api.clone(),
        resolver: live_resolver,
        ytm: live_ytm,
        inbox: parking_lot::Mutex::new(None),
    });
    let mut plugins = builtin::all();
    plugins.extend(prune_plugins::all());
    let mut registry =
        prune_plugins::Registry::new(hub.clone(), settings.clone(), rt.handle().clone(), host.clone(), plugins);
    if !demo {
        registry.start_enabled();
    }
    let extras = extras::Extras {
        player_options: Some(player.options_handle()),
        plugins: Some(Arc::new(parking_lot::Mutex::new(registry))),
        host: Some(host),
    };
    let _ = SERVICES.set(Services { hub, settings: settings.clone(), rt: rt.handle().clone(), api, extras, demo });

    // `--play <video id or URL>` starts that track's radio at launch.
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--play")
        && let Some(id) = args.get(i + 1).and_then(|a| video_id_from(a))
    {
        let hub = SERVICES.get().unwrap().hub.clone();
        hub.send(Command::PlayRadio(prune_core::Track::new(id, "")));
    }
    if std::env::var_os("PRUNE_LOG_EVENTS").is_some() {
        let rx = SERVICES.get().unwrap().hub.subscribe();
        let hub = SERVICES.get().unwrap().hub.clone();
        std::thread::spawn(move || {
            for e in rx {
                match e {
                    PlayerEvent::Tick(_) => {}
                    other => eprintln!("[event] {other:?} pos={:.3}", hub.read(|s| s.clock.now())),
                }
            }
        });
    }
    let chrome = Chrome { full_size_content: true, traffic_lights: Some((16.0, 25.0)), drag_regions: true };
    // The id Wayland and X11 windows report (app_id, WM_CLASS): docks and taskbars match it to
    // the install script's prune.desktop (StartupWMClass=prune) for the icon. Without it the
    // window has none and shows a generic icon.
    rune::set_app_id("prune");
    let mut app = rune::App::new(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        scenes: &[
            ("playing", scene_playing),
            ("lyrics", scene_lyrics),
            ("album", |s| s.nav.go(route::Route::Album("MPREb_R6C9lU4QEg2".into()))),
            ("artist", |s| s.nav.go(route::Route::Artist("UCr_iyUANcn9OX_yy9piYoLw".into()))),
            ("search", |s| {
                s.search = rune::TextEdit::new("radiohead");
                s.nav.go(route::Route::Search("radiohead".into()));
            }),
            ("plugins", |s| s.nav.go(route::Route::Plugins)),
        ],
        min_size: Some((360.0, 560.0)),
        ..AppSpec::new("Prune", (1280.0, 820.0), state::init, views::view)
    })
    .chrome(chrome);
    if !demo {
        let handle = app.handle();
        let tray_slot = Arc::new(parking_lot::Mutex::new(None));
        let ts = tray_slot.clone();
        app = app.on_ready(move |_: &rune::WindowHandle| {
            *ts.lock() = tray::install(handle.clone());
        });
        std::mem::forget(tray_slot);
    }
    for m in menu::items() {
        app = app.menu_item(m);
    }
    Launch { app, settings, player, _session: session }
}
