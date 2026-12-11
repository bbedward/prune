//! Prune's shared model. No I/O beyond the settings file, no GPU, no network.

pub mod clock;
pub mod hub;
pub mod model;
pub mod player;
pub mod settings;

pub use clock::{PlaybackStatus, PositionClock, SEEK_DRIFT_THRESHOLD};
pub use hub::Hub;
pub use model::*;
pub use player::{Command, PlayerEvent, PlayerSnapshot, QueueSource, RepeatMode};
pub use settings::{Settings, cache_dir, data_dir};
