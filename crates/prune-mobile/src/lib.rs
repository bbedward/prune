//! Prune's core for the iOS and Android apps. The apps draw the UI and own the OS media session;
//! everything else (YouTube Music, streams, the queue, the audio engine, lyrics) runs here.
//!
//! The protocol is JSON both ways (`api.rs`): `prune_core_start(config, callback, context)`,
//! `prune_core_command(envelope)`, events to the callback. On Android the same through JNI
//! (`eat.prune.core.Core`).

pub mod api;
mod bridge;
pub mod ffi;
mod run;

#[cfg(test)]
mod fixtures;

#[cfg(target_os = "android")]
mod android;

pub use api::{Config, Envelope, Event, MobileCommand, State};
