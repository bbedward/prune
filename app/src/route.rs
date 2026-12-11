//! Where the main pane is, with browser-style back and forward (Pear's navigation plugin).

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    Explore,
    Library,
    Search(String),
    Album(String),
    Artist(String),
    Playlist(String),
    Settings,
    Plugins,
}

impl Route {
    pub fn title(&self) -> &str {
        match self {
            Route::Home => "Home",
            Route::Explore => "Explore",
            Route::Library => "Library",
            Route::Search(_) => "Search",
            Route::Album(_) => "Album",
            Route::Artist(_) => "Artist",
            Route::Playlist(_) => "Playlist",
            Route::Settings => "Settings",
            Route::Plugins => "Plugins",
        }
    }

    /// Pages whose data comes from the network.
    pub fn loads(&self) -> bool {
        !matches!(self, Route::Settings | Route::Plugins)
    }
}

#[derive(Debug)]
pub struct Nav {
    back: Vec<Route>,
    forward: Vec<Route>,
    pub current: Route,
}

impl Default for Nav {
    fn default() -> Self {
        Self { back: Vec::new(), forward: Vec::new(), current: Route::Home }
    }
}

impl Nav {
    pub fn go(&mut self, r: Route) {
        if r == self.current {
            return;
        }
        let prev = std::mem::replace(&mut self.current, r);
        self.back.push(prev);
        if self.back.len() > 100 {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn back(&mut self) {
        if let Some(r) = self.back.pop() {
            let cur = std::mem::replace(&mut self.current, r);
            self.forward.push(cur);
        }
    }

    pub fn forward(&mut self) {
        if let Some(r) = self.forward.pop() {
            let cur = std::mem::replace(&mut self.current, r);
            self.back.push(cur);
        }
    }
}
