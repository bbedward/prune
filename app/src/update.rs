//! Self-updating: checks GitHub releases at launch and every hour (and when "Check for updates"
//! is pressed in Settings), downloads and verifies in the background, and offers "Restart to
//! update" in Settings (and a toast).

use crate::inbox::{Inbox, Msg};
use parking_lot::Mutex;
use prune_update::{Staged, UpdateConfig, UpdateEvent, Updater};
use std::sync::OnceLock;
use std::time::Duration;

/// How often a running copy looks for a newer release. Prune often runs for days in the tray.
const INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub struct UpdateState {
    pub status: String,
    pub staged: Option<Staged>,
    pub updater: Option<Updater>,
    /// A check started from Settings is running.
    pub checking: bool,
    inbox: Option<Inbox>,
}

impl UpdateState {
    /// Whether "Check for updates" can do anything now.
    pub fn can_check(&self) -> bool {
        self.updater.is_some() && self.staged.is_none() && !self.checking
    }
}

static STATE: OnceLock<Mutex<UpdateState>> = OnceLock::new();

pub fn state() -> &'static Mutex<UpdateState> {
    STATE.get_or_init(|| Mutex::new(UpdateState::default()))
}

/// Starts the background checker. Call once, after the window's inbox exists.
pub fn start(inbox: Inbox) {
    if std::env::var_os("PRUNE_NO_UPDATE").is_some() || cfg!(debug_assertions) {
        state().lock().status = "Updates are off in development builds.".into();
        return;
    }
    if let Some(obstacle) = prune_update::obstacle() {
        state().lock().status = format!("Updates are off: {obstacle}.");
        return;
    }
    std::thread::Builder::new()
        .name("prune-update".into())
        .spawn(move || {
            let updater = Updater::new(UpdateConfig::for_this_build(crate::VERSION));
            {
                let mut st = state().lock();
                st.updater = Some(updater.clone());
                st.inbox = Some(inbox);
            }
            for ev in updater.auto(INTERVAL) {
                apply(ev);
            }
        })
        .ok();
}

/// Looks for an update now, from Settings.
pub fn check_now() {
    let updater = {
        let mut st = state().lock();
        // Not while the hourly check is downloading: both would write the same file.
        if !st.can_check() || st.status.starts_with("Downloading") {
            return;
        }
        st.checking = true;
        st.status = "Checking for updates…".into();
        st.updater.clone()
    };
    refresh();
    let Some(updater) = updater else { return };
    std::thread::Builder::new()
        .name("prune-update-now".into())
        .spawn(move || {
            let ev = match updater.check() {
                Ok(None) => UpdateEvent::UpToDate,
                Ok(Some(update)) => {
                    apply(UpdateEvent::Available(update.clone()));
                    match updater.download(&update, |p| apply(UpdateEvent::Progress(p))) {
                        Ok(staged) => UpdateEvent::Ready(staged),
                        Err(e) => UpdateEvent::Failed(e.to_string()),
                    }
                }
                Err(e) => UpdateEvent::Failed(e.to_string()),
            };
            state().lock().checking = false;
            apply(ev);
        })
        .ok();
}

/// Shows an updater event in Settings. The hourly check and a check from Settings can both find
/// the same release; the first to have it ready wins and the other's events are dropped.
fn apply(ev: UpdateEvent) {
    let mut st = state().lock();
    if st.staged.is_some() {
        return;
    }
    match ev {
        UpdateEvent::Available(u) => st.status = format!("Downloading Prune {}…", u.version),
        UpdateEvent::Progress(p) => st.status = format!("Downloading update… {:.0}%", p * 100.0),
        UpdateEvent::Ready(staged) => {
            st.status = format!("Prune {} is ready.", staged.version);
            st.staged = Some(staged);
            let inbox = st.inbox.clone();
            drop(st);
            if let Some(inbox) = inbox {
                inbox.send(Msg::Toast("Prune updated: restart to use the new version".into()));
            }
            return;
        }
        UpdateEvent::UpToDate => st.status = "Prune is up to date.".into(),
        UpdateEvent::Failed(e) => st.status = format!("Couldn't check for updates: {e}"),
    }
    drop(st);
    refresh();
}

fn refresh() {
    let inbox = state().lock().inbox.clone();
    if let Some(inbox) = inbox {
        inbox.send(Msg::Refresh);
    }
}

/// Installs the staged update and quits so it can start.
pub fn restart() {
    let mut st = state().lock();
    let (Some(staged), Some(updater)) = (st.staged.take(), st.updater.clone()) else { return };
    match updater.install_and_restart(staged) {
        Ok(()) => std::process::exit(0),
        Err(e) => st.status = format!("Couldn't install the update: {e}"),
    }
}
