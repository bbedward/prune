//! Prune's plugins: the API every plugin implements, the registry that runs them, and the
//! plugins themselves (one module each, in `plugins/`).

#![allow(clippy::too_many_arguments, clippy::type_complexity)]

pub mod api;
pub mod plugins;
mod registry;

pub use api::*;
pub use registry::{PluginInfo, Registry};

/// Every built-in plugin, in the order the Plugins page lists them.
pub fn all() -> Vec<Box<dyn Plugin>> {
    plugins::all()
}
