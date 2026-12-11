//! A reusable Rune lyrics view: dux's `LyricsOverlay` / `LyricsLine` / `LyricsAccent` in Rune.
//!
//! - The active line is full size in its accent; the others rest smaller and dimmer.
//! - Word-synced parts fill word by word with a soft leading edge (the row drawn twice, each copy
//!   clipped to its side of the edge); duet voices take sides and colours, backing vocals are
//!   smaller.
//! - The view keeps the active line centred: rows catch up one after another, nearest first, and
//!   a seek further than a view scrolls on a spring. Scrolling pauses following until "Follow
//!   playback"; clicking a line seeks to it.
//! - Instrumental breaks show a wavy progress ring; plain lyrics, "No results",
//!   "Instrumental" and "Unavailable" have their own states; the credit line links the source;
//!   an optional menu picks another source.
//!
//! ## Wiring
//!
//! ```ignore
//! struct App { lyrics: LyricsViewState, clock: PositionClock, .. }
//!
//! fn poll(s: &mut App, _: f64, tx: &mut Tx) -> bool {
//!     // ..drain the hub; on a track change: s.lyrics.set_track(key, secs), then a lookup
//!     // whose answer lands as s.lyrics.set_result(Ok(&result))..
//!     s.lyrics.poll(&s.clock, tx)
//! }
//!
//! fn view(s: &App, cx: &mut Cx<App>) -> El {
//!     let mut layer = Vec::new();
//!     let lyrics = LyricsView::new(|s: &mut App| &mut s.lyrics)
//!         .on_seek(|s: &mut App, secs, _| s.seek(secs))
//!         .build(&s.lyrics, &kit, &mut layer);
//!     rune_kit::root(lyrics, layer)
//! }
//! ```
//!
//! ## Motion without rebuilds
//!
//! The view rebuilds only when something discrete changes: the centred line, a part starting or
//! ending, a line's linger running out. [`LyricsViewState::poll`] asks for a wake at the next of
//! those (`Tx::wake_at`). Between them, the word sweep moves through `Live<f32>` clip widths per
//! wrapped row, and a break's ring and the loading indicator through `Shape`s redrawn on a
//! `LiveRev`, all set from `poll` from `PositionClock::now()`. While the centre sweeps, `poll`
//! asks for the next frame (`Tx::wake_after(0)`); paused, or on a line-synced line, the window
//! rests. Nothing here is drawn in a layer (an element shader or a mask), so a frame redraws only
//! the rows that moved, not the whole window.

mod accent;
mod hct;
pub mod metrics;
mod model;
mod shapes;
mod state;
mod view;

pub use accent::{Accents, Palette, quantize};
pub use state::{LyricsStatus, LyricsViewOptions, LyricsViewState};
pub use view::{FOLLOW_ICON, LyricsView, SOURCES_ICON, lyrics_view};
