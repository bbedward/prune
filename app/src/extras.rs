//! Hooks for what plugs into the app later: player options, plugins, the updater.

use crate::state::App;
use parking_lot::RwLock;
use prune_player::PlayerOptions;
use rune::{El, col, text};
use rune_kit::Kit;
use std::sync::Arc;

#[derive(Default)]
pub struct Extras {
    pub player_options: Option<Arc<RwLock<PlayerOptions>>>,
}

pub fn settings_sections(_s: &App, _k: &Kit) -> El {
    col()
}

pub fn plugins_page(_s: &App, k: &Kit) -> El {
    col().child(text("Plugins are coming in this build.").font(k.ty.body).color(k.c.text_muted))
}
