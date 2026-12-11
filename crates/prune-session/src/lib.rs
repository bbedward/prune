//! OS media sessions for Prune: MPRIS on Linux, Now Playing (`MPNowPlayingInfoCenter` and
//! `MPRemoteCommandCenter`) on macOS and the System Media Transport Controls on Windows.
//!
//! Every platform does the same thing: it listens to the [`Hub`], publishes what is playing,
//! and turns remote-control requests into [`prune_core::Command`]s. Position is never sampled:
//! the snapshot's [`prune_core::PositionClock`] is read at the moment a client asks (MPRIS
//! `Position`) or handed to the OS as elapsed time plus rate so it extrapolates the same way
//! (Now Playing, SMTC). Seeked fires only on [`prune_core::PlayerEvent::Seeked`], never on
//! play/pause (pear-desktop#4768).
//!
//! ```no_run
//! # fn main() -> Result<(), prune_session::SessionError> {
//! let hub = prune_core::Hub::new();
//! let session = prune_session::start(hub.clone(), prune_session::SessionOptions::default())?;
//! // ... run the app; dropping `session` takes the media session down.
//! # drop(session); Ok(()) }
//! ```

// Shared by every platform; some helpers only have callers on Linux (MPRIS) and Windows.
#[cfg(not(windows))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod art;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod logic;
mod pump;

#[cfg(target_os = "linux")]
mod mpris;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(windows)]
mod windows;

pub use logic::{MAX_RATE, MIN_RATE, Metadata, NO_TRACK_PATH, SKIP_INTERVAL};

use prune_core::Hub;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct SessionOptions {
    /// Shown by media widgets ("Prune"); MPRIS `Identity`.
    pub app_name: String,
    /// The `.desktop` file name without the extension ("prune"); MPRIS `DesktopEntry`.
    pub desktop_entry: String,
    /// Linux only: publish `org.mpris.MediaPlayer2.prune` (on by default, pear-desktop#4571).
    pub enable_mpris: bool,
    /// Where cover art is cached for clients that want a local file (MPRIS `file://` art).
    pub art_cache_dir: PathBuf,
    /// Windows only: the main window, for `ISystemMediaTransportControlsInterop::GetForWindow`.
    /// Without it the session borrows a `Windows.Media.Playback.MediaPlayer`'s controls.
    pub hwnd: Option<isize>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            app_name: "Prune".into(),
            desktop_entry: "prune".into(),
            enable_mpris: true,
            art_cache_dir: prune_core::cache_dir().join("art"),
            hwnd: None,
        }
    }
}

impl SessionOptions {
    pub fn with_hwnd(mut self, hwnd: isize) -> Self {
        self.hwnd = Some(hwnd);
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("D-Bus: {0}")]
    DBus(String),
    #[error("media session: {0}")]
    Platform(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Keeps the media session alive. Dropping it unregisters everything and stops its threads.
#[must_use = "the media session stops when the handle is dropped"]
pub struct SessionHandle {
    stop: Option<Box<dyn FnOnce() + Send>>,
    active: bool,
}

impl SessionHandle {
    fn new(stop: impl FnOnce() + Send + 'static) -> Self {
        Self { stop: Some(Box::new(stop)), active: true }
    }

    #[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
    fn inactive() -> Self {
        Self { stop: None, active: false }
    }

    /// False when this platform has no media session or it is turned off.
    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

impl std::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionHandle").field("active", &self.active).finish()
    }
}

/// Starts the platform's media session for `hub`.
pub fn start(hub: Hub, opts: SessionOptions) -> Result<SessionHandle, SessionError> {
    #[cfg(target_os = "linux")]
    {
        if !opts.enable_mpris {
            return Ok(SessionHandle::inactive());
        }
        mpris::start(hub, opts)
    }
    #[cfg(target_os = "macos")]
    {
        macos::start(hub, opts)
    }
    #[cfg(windows)]
    {
        windows::start(hub, opts)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (hub, opts);
        Ok(SessionHandle::inactive())
    }
}
