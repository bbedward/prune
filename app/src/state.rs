//! The UI's state and the services it reaches.

use crate::api::{Account, Api};
use crate::art::Art;
use crate::inbox::{Inbox, Msg, Page};
use crate::route::{Nav, Route};
use crossbeam_channel::Receiver;
use prune_core::{Command, Hub, Lyrics, PlayerEvent, PlayerSnapshot, Settings, Track};
use rune::TextEdit;
use rune_kit::shell::PaneState;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// Everything built in `main` before the window opens. `AppSpec::init` is a plain `fn`, so it
/// reaches these through a static.
pub struct Services {
    pub hub: Hub,
    pub settings: Settings,
    pub rt: tokio::runtime::Handle,
    pub api: Arc<dyn Api>,
    pub extras: crate::extras::Extras,
    /// `--demo`: made-up music, and lyrics from `demo::lyrics` instead of the network.
    pub demo: bool,
}

pub static SERVICES: OnceLock<Services> = OnceLock::new();

pub fn services() -> &'static Services {
    SERVICES.get().expect("services are set before the app runs")
}

pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Queue,
    Lyrics,
}

pub struct App {
    pub sv: &'static Services,
    pub inbox: Option<Inbox>,
    pub rx: Option<Receiver<Msg>>,
    pub events: Receiver<PlayerEvent>,
    pub art: Option<Art>,
    pub nav: Nav,
    pub pages: HashMap<Route, Load<Page>>,
    pub search: TextEdit,
    pub suggestions: Vec<String>,
    /// The suggestion the arrow keys have highlighted.
    pub sugg_active: Option<usize>,
    pub snap: PlayerSnapshot,
    pub side: Side,
    pub sidebar: PaneState,
    pub inspector: PaneState,
    /// The window's width class, set by the view.
    pub width: Cell<crate::views::Width>,
    /// No room for the queue/lyrics pane beside the page. Set by the view.
    pub narrow: Cell<bool>,
    /// The pane is open over the page in a narrow window.
    pub cover: bool,
    pub lyrics: HashMap<Arc<str>, Load<Option<Lyrics>>>,
    /// While the seek slider is dragged: where it is, in seconds.
    pub scrub: Option<f64>,
    pub toast: Option<(String, Instant)>,
    pub account: Option<Account>,
    pub cookies: TextEdit,
    pub scale: f32,
    /// Plugin text fields being edited, by "plugin.key".
    pub fields: HashMap<String, TextEdit>,
    /// The visualizer plugin is on (checked in `poll`, which then animates it).
    pub visualizer: bool,
    /// The sign-in search is running.
    pub signing_in: bool,
    /// The "paste cookies" fallback is open.
    pub paste_cookies: bool,
    pub lyrics_client: prune_lyrics::Client,
    pub lyrics_view: prune_lyrics::ui::LyricsViewState,
    pub lyrics_key: Option<String>,
    /// The cover whose colours the lyrics wear.
    pub accent_url: Option<String>,
}

pub fn init() -> App {
    let sv = services();
    App {
        sv,
        inbox: None,
        rx: None,
        events: sv.hub.subscribe(),
        art: None,
        nav: Nav::default(),
        pages: HashMap::new(),
        search: TextEdit::new(""),
        suggestions: Vec::new(),
        sugg_active: None,
        snap: sv.hub.snapshot(),
        side: Side::Queue,
        sidebar: PaneState::new(232.0).range(180.0, 360.0),
        inspector: PaneState::new(340.0).range(280.0, 520.0),
        width: Cell::new(crate::views::Width::Wide),
        narrow: Cell::new(false),
        cover: false,
        lyrics: HashMap::new(),
        scrub: None,
        toast: None,
        account: None,
        cookies: TextEdit::new(""),
        scale: 2.0,
        fields: HashMap::new(),
        visualizer: false,
        signing_in: false,
        paste_cookies: false,
        lyrics_client: crate::lyrics::client(),
        lyrics_view: crate::lyrics::view_state(),
        lyrics_key: None,
        accent_url: None,
    }
}

impl App {
    pub fn send(&self, c: Command) {
        self.sv.hub.send(c);
    }

    pub fn go(&mut self, r: Route) {
        self.uncover();
        self.nav.go(r);
        self.ensure_loaded();
    }

    pub fn back(&mut self) {
        self.uncover();
        self.nav.back();
        self.ensure_loaded();
    }

    pub fn forward(&mut self) {
        self.uncover();
        self.nav.forward();
        self.ensure_loaded();
    }

    fn uncover(&mut self) {
        self.cover = false;
    }

    /// Whether the queue/lyrics pane shows.
    pub fn side_shown(&self) -> bool {
        if self.narrow.get() { self.cover } else { self.inspector.is_open() }
    }

    /// Shows `side`, or hides the pane if it already shows it.
    pub fn toggle_side(&mut self, side: Side) {
        let show = !(self.side_shown() && self.side == side);
        self.side = side;
        if self.narrow.get() {
            self.cover = show;
        } else {
            self.inspector.set_open(show);
        }
        if show && side == Side::Lyrics {
            self.ensure_lyrics();
        }
    }

    pub fn reload(&mut self) {
        self.pages.remove(&self.nav.current);
        self.ensure_loaded();
    }

    /// Start loading the current route's page if it isn't here.
    pub fn ensure_loaded(&mut self) {
        let route = self.nav.current.clone();
        if !route.loads() || matches!(self.pages.get(&route), Some(Load::Ready(_) | Load::Loading)) {
            return;
        }
        let Some(inbox) = self.inbox.clone() else { return };
        self.pages.insert(route.clone(), Load::Loading);
        let api = self.sv.api.clone();
        self.sv.rt.spawn(async move {
            let r = route.clone();
            let page = match r {
                Route::Home => api.home().await.map(Page::Shelves),
                Route::Explore => api.explore().await.map(Page::Shelves),
                Route::Library => api.library().await.map(Page::Library),
                Route::Search(q) => api.search(q).await.map(Page::Search),
                Route::Album(id) => api.album(id).await.map(Page::Album),
                Route::Artist(id) => api.artist(id).await.map(Page::Artist),
                Route::Playlist(id) => api.playlist(id).await.map(Page::Playlist),
                Route::Settings | Route::Plugins => return,
            };
            inbox.send(Msg::Page(route, page));
        });
    }

    pub fn ensure_lyrics(&mut self) {
        let Some(t) = self.snap.track.clone() else { return };
        if self.lyrics.contains_key(&t.id) {
            return;
        }
        let Some(inbox) = self.inbox.clone() else { return };
        self.lyrics.insert(t.id.clone(), Load::Loading);
        let api = self.sv.api.clone();
        self.sv.rt.spawn(async move {
            let r = api.lyrics(t.id.to_string()).await;
            inbox.send(Msg::Lyrics(t.id.clone(), r));
        });
    }

    pub fn submit_search(&mut self) {
        let q = self.search.text.trim().to_owned();
        if q.is_empty() {
            return;
        }
        self.close_suggestions();
        let r = Route::Search(q);
        self.pages.remove(&r);
        self.go(r);
    }

    pub fn search_changed(&mut self) {
        let q = self.search.text.trim().to_owned();
        self.sugg_active = None;
        if q.len() < 2 {
            self.suggestions.clear();
            return;
        }
        let Some(inbox) = self.inbox.clone() else { return };
        let api = self.sv.api.clone();
        self.sv.rt.spawn(async move {
            if let Ok(s) = api.suggestions(q.clone()).await {
                inbox.send(Msg::Suggestions(q, s));
            }
        });
    }

    pub fn close_suggestions(&mut self) {
        self.suggestions.clear();
        self.sugg_active = None;
    }

    pub fn pick_suggestion(&mut self, i: usize) {
        let Some(q) = self.suggestions.get(i).cloned() else { return };
        self.search.replace_text_recorded(q);
        self.submit_search();
    }

    /// Up, Down, Return and Escape in the search field while suggestions are open. Moving past
    /// either end goes back to what was typed. True when it took the key.
    pub fn suggestion_key(&mut self, ev: &rune::KeyEvent) -> bool {
        let n = self.suggestions.len();
        if n == 0 || ev.mods != rune::Mods::default() {
            return false;
        }
        match (&ev.key, self.sugg_active) {
            (rune::Key::Down, None) => self.sugg_active = Some(0),
            (rune::Key::Down, Some(i)) => self.sugg_active = (i + 1 < n).then_some(i + 1),
            (rune::Key::Up, None) => self.sugg_active = Some(n - 1),
            (rune::Key::Up, Some(i)) => self.sugg_active = i.checked_sub(1),
            (rune::Key::Enter, Some(i)) => self.pick_suggestion(i),
            (rune::Key::Escape, _) => self.close_suggestions(),
            _ => return false,
        }
        true
    }

    pub fn play_tracks(&self, tracks: &[Track], start: usize, source: prune_core::QueueSource) {
        self.send(Command::PlayTracks { tracks: tracks.to_vec(), start, source });
    }

    pub fn toast(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    pub fn field_initial(&self, _field: &str, id: &str, key: &str) -> TextEdit {
        let v = self
            .sv
            .extras
            .plugins
            .as_ref()
            .and_then(|r| r.lock().settings_for(id))
            .map(|p| p.str(key))
            .unwrap_or_default();
        TextEdit::new(v)
    }
}
