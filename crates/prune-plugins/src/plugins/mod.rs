//! Built-in plugins.

use crate::api::Plugin;

pub mod amuse;
pub mod api_server;
pub mod discord;
pub mod downloader;
pub mod lumiastream;
pub mod music_together;
pub mod notifications;
pub mod scrobbler;
pub mod tuna_obs;
pub mod util;

pub fn all() -> Vec<Box<dyn Plugin>> {
    vec![
        Box::new(api_server::ApiServer::default()),
        Box::new(discord::Discord::default()),
        Box::new(scrobbler::Scrobbler::default()),
        Box::new(notifications::Notifications::default()),
        Box::new(downloader::Downloader::default()),
        Box::new(music_together::MusicTogether::default()),
        Box::new(tuna_obs::TunaObs::default()),
        Box::new(amuse::Amuse::default()),
        Box::new(lumiastream::LumiaStream::default()),
    ]
}
