//! The player: owns the queue and the audio engine, answers `Command`s from the hub, and keeps
//! the hub's snapshot and events true.

mod backend;
mod options;
mod queue;
mod run;
#[cfg(test)]
mod tests;

pub use backend::{Audio, AudioEvent, BoxError, Catalog, LoadId, Playable, Resolve};
pub use options::{Persisted, PlayerOptions, VolumeCurve};
pub use queue::Queue;

use parking_lot::RwLock;
use prune_core::{Hub, Settings};
use std::sync::Arc;
use std::thread::JoinHandle;

const OPTIONS_KEY: &str = "player.options";

pub struct PlayerDeps {
    pub hub: Hub,
    pub audio: Box<dyn Audio>,
    pub resolve: Arc<dyn Resolve>,
    pub catalog: Arc<dyn Catalog>,
    pub runtime: tokio::runtime::Handle,
    pub settings: Settings,
}

/// Handle to the running player thread. Control it through the hub.
pub struct Player {
    options: Arc<RwLock<PlayerOptions>>,
    settings: Settings,
    _thread: JoinHandle<()>,
}

impl Player {
    pub fn spawn(deps: PlayerDeps) -> Player {
        let opts: PlayerOptions = deps.settings.get(OPTIONS_KEY);
        let options = Arc::new(RwLock::new(opts));
        let settings = deps.settings.clone();
        let o = options.clone();
        let thread = std::thread::Builder::new()
            .name("prune-player".into())
            .spawn(move || {
                run::Run::new(deps.hub, deps.audio, deps.resolve, deps.catalog, deps.runtime, deps.settings, o).run();
            })
            .expect("spawn player thread");
        Player { options, settings, _thread: thread }
    }

    pub fn options(&self) -> PlayerOptions {
        self.options.read().clone()
    }

    /// Change options (plugins: skip-disliked, disable-autoplay, exponential-volume…).
    pub fn update_options(&self, f: impl FnOnce(&mut PlayerOptions)) {
        let mut o = self.options.write();
        f(&mut o);
        self.settings.set(OPTIONS_KEY, &*o);
    }

    pub fn options_handle(&self) -> Arc<RwLock<PlayerOptions>> {
        self.options.clone()
    }
}
