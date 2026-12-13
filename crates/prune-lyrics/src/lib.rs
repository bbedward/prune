//! Lyrics for a track: local sidecar files, a disk cache, and online providers raced by priority
//! and sync quality, returning word-synced lyrics when a source has them, otherwise line-synced,
//! otherwise plain text. The LRC, TTML and Lyricsfile parsers work standalone.
//!
//! Ported from dux-go/lyrics, Copyright (c) 2026 Avenge Media LLC, MIT.
//!
//! With the `ui` feature, [`ui`] has a reusable Rune lyrics view.

mod betterlyrics;
mod cache;
mod choice;
mod client;
mod command;
mod credits;
mod error;
mod kugou;
mod lrc;
mod lrclib;
mod lyricsfile;
mod lyricsplus;
mod markup;
mod providers;
mod score;
mod script;
mod sidecar;
mod ttml;
mod types;
mod unison;
mod youtubemusic;

pub use client::Client;
pub use command::command;
pub use error::Error;
pub use lrc::{MAX_LINES, MAX_SIDECAR_BYTES, MAX_SOURCE_BYTES, MAX_WORDS, parse_lrc};
pub use lyricsfile::parse_lyricsfile;
pub use providers::{Fetcher, Options, Resolve, Source};
pub use ttml::parse_ttml;
pub use types::*;

/// The shape of [`parse_lrc`], [`parse_ttml`] and [`parse_lyricsfile`].
pub type Parser = fn(&[u8]) -> Result<Lyrics, Error>;

#[cfg(feature = "ui")]
pub mod ui;
