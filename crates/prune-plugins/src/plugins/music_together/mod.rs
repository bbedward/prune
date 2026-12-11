//! Music Together (Pear's `music-together`): a shared listening session where a host's queue and
//! playback are mirrored to guests, who may edit the queue or control playback as the host allows.
//!
//! The wire protocol is Pear's, end to end: PeerJS's cloud signalling server
//! (`0.peerjs.com`), a WebRTC data channel per guest negotiated the way peerjs 1.5.5 does, BinaryPack
//! serialization, and Pear's `{type, payload, after}` messages. So a Prune host can take Pear
//! guests, and a Prune guest can join a Pear host, by exchanging the session (peer) ID.

pub mod binarypack;
pub mod logic;
pub mod peer;
pub mod protocol;
pub mod session;
pub mod signal;

use crate::api::{Plugin, PluginCx, PluginMeta, SettingSpec};
use crate::plugins::util::Shutdown;
use protocol::Permission;
use session::{Ctl, Role};
use tokio::sync::mpsc;

const PERMISSIONS: &[(&str, &str)] = &[
    ("host-only", "Only the host can control playlist and player"),
    ("playlist", "Allow guests to control playlist"),
    ("all", "Allow guests to control playlist and player"),
];

struct Running {
    stop: Shutdown,
    ctl: mpsc::UnboundedSender<Ctl>,
}

#[derive(Default)]
pub struct MusicTogether {
    session: Option<Running>,
}

impl MusicTogether {
    fn begin(&mut self, cx: &PluginCx, role: Role) {
        self.end();
        let server = match signal::Server::parse(&cx.settings.str("server")) {
            Ok(s) => s,
            Err(e) => {
                cx.host.toast(&format!("Music Together: {e}"));
                return;
            }
        };
        let stop = Shutdown::new();
        let (tx, rx) = mpsc::unbounded_channel();
        cx.rt.spawn(session::run(cx.clone(), role, server, rx, stop.clone()));
        self.session = Some(Running { stop, ctl: tx });
    }

    fn end(&mut self) {
        if let Some(r) = self.session.take() {
            r.stop.trigger();
        }
    }

    fn active(&self) -> bool {
        self.session.as_ref().is_some_and(|r| !r.stop.is_set())
    }
}

impl Plugin for MusicTogether {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "music-together",
            name: "Music Together",
            description: "Share a playlist with others. When the host plays a song, everyone else will hear the same song",
            default_enabled: false,
            pear: &["music-together"],
        }
    }

    fn settings(&self) -> Vec<SettingSpec> {
        vec![
            SettingSpec::status("status", "Status"),
            SettingSpec::action("host", "Host a session", "Start a session; guests join it with your session ID"),
            SettingSpec::text("session_id", "Your session ID", "Share this with guests while you host", ""),
            SettingSpec::choice(
                "permission",
                "Guest permission",
                "What guests may control (Pear's \"Change Control Permission\")",
                "playlist",
                PERMISSIONS,
            ),
            SettingSpec::text("host_id", "Host ID to join", "The session ID the host shared (Pear or Prune)", ""),
            SettingSpec::action("join", "Join session", "Join the host ID above"),
            SettingSpec::action("disconnect", "Disconnect", "Leave or close the current session"),
            SettingSpec::text("name", "Your name", "Shown to others; empty uses Pear's \"Guest NNNN\"", ""),
            SettingSpec::text(
                "server",
                "Signalling server",
                "PeerJS server (Pear uses PeerJS's cloud server)",
                signal::CLOUD_SERVER,
            ),
        ]
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        session::set_status(&cx, "Disconnected", "");
        Ok(())
    }

    fn stop(&mut self) {
        self.end();
    }

    /// Settings never restart a session: a new permission is sent to the guests.
    fn settings_changed(&mut self, cx: PluginCx) {
        if let Some(r) = &self.session {
            let p = Permission::parse(&cx.settings.str("permission")).unwrap_or_default();
            let _ = r.ctl.send(Ctl::Permission(p));
        }
    }

    fn action(&mut self, key: &str, cx: &PluginCx) {
        match key {
            "host" => {
                if self.active() {
                    cx.host.toast("Music Together: already in a session");
                } else {
                    self.begin(cx, Role::Host);
                }
            }
            "join" => {
                let id = cx.settings.str("host_id").trim().to_owned();
                if id.is_empty() {
                    cx.host.toast("Music Together: enter the host ID first");
                } else if self.active() {
                    cx.host.toast("Music Together: already in a session");
                } else {
                    self.begin(cx, Role::Guest(id));
                }
            }
            "disconnect" => self.end(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
