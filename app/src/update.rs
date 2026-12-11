//! Self-updating: checks GitHub releases every few hours, downloads and verifies in the
//! background, and offers "Restart to update" in Settings (and a toast).

use crate::inbox::{Inbox, Msg};
use parking_lot::Mutex;
use prune_update::{Staged, UpdateConfig, UpdateEvent, Updater};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Default)]
pub struct UpdateState {
    pub status: String,
    pub staged: Option<Staged>,
    pub updater: Option<Updater>,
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
    std::thread::Builder::new()
        .name("prune-update".into())
        .spawn(move || {
            let updater = Updater::new(UpdateConfig::for_this_build(crate::VERSION));
            state().lock().updater = Some(updater.clone());
            for ev in updater.auto(Duration::from_secs(6 * 3600)) {
                let mut st = state().lock();
                match ev {
                    UpdateEvent::Available(u) => st.status = format!("Downloading Prune {}…", u.version),
                    UpdateEvent::Progress(p) => st.status = format!("Downloading update… {:.0}%", p * 100.0),
                    UpdateEvent::Ready(staged) => {
                        st.status = "An update is ready.".into();
                        st.staged = Some(staged);
                        drop(st);
                        inbox.send(Msg::Toast("Prune updated: restart to use the new version".into()));
                        continue;
                    }
                    UpdateEvent::UpToDate => st.status = "Prune is up to date.".into(),
                    UpdateEvent::Failed(e) => st.status = format!("Couldn't check for updates: {e}"),
                }
                drop(st);
                inbox.send(Msg::Refresh);
            }
        })
        .ok();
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
