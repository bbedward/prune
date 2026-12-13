//! Discord Rich Presence over Discord's local IPC (Pear's `discord` plugin).
//!
//! Shows "Listening to …" with the title, artist, cover art and a progress bar taken from the
//! position clock. Updates follow Pear's throttle (immediately on a new song, play/pause or
//! seek, else at most every 15 s), the activity is cleared once a pause outlasts the inactivity
//! timeout, and the client reconnects with backoff when Discord goes away.

pub mod activity;
pub mod ipc;

use crate::api::{Plugin, PluginCx, PluginMeta, PluginSettings, SettingSpec};
use crate::plugins::util::{Shutdown, event_stream};
use activity::{Config, Decision, NowPlaying, Throttle};
use ipc::Connection;
use prune_core::PlayerEvent;
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

/// Pear's Discord application id (constants.ts), so the presence reads "Listening to YouTube Music".
pub const CLIENT_ID: &str = "1177081335727267940";
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);

const STATUS_DISPLAY: &[(&str, &str)] =
    &[("0", "Listening to YouTube Music"), ("1", "Listening to {artist}"), ("2", "Listening to {song title}")];

enum Control {
    /// Settings changed: rebuild the activity with them.
    Refresh,
    Reconnect,
    Clear,
}

#[derive(Default)]
pub struct Discord {
    ctl: Option<mpsc::UnboundedSender<Control>>,
    stop: Option<Shutdown>,
    /// Socket paths to try instead of the standard ones (tests).
    endpoints: Option<Vec<PathBuf>>,
}

impl Discord {
    /// A Discord plugin that looks for the IPC socket only at `endpoints`.
    pub fn with_endpoints(endpoints: Vec<PathBuf>) -> Self {
        Self { endpoints: Some(endpoints), ..Default::default() }
    }

    fn send(&self, c: Control) {
        if let Some(tx) = &self.ctl {
            let _ = tx.send(c);
        }
    }
}

pub fn config(s: &PluginSettings) -> Config {
    let timeout = s.f64("activityTimeoutSeconds").max(0.0);
    Config {
        play_on_button: s.bool("playOnYouTubeMusic"),
        hide_github_button: s.bool("hideGitHubButton"),
        hide_duration_left: s.bool("hideDurationLeft"),
        status_display_type: s.str("statusDisplayType").parse().unwrap_or(2),
        activity_timeout: (s.bool("activityTimeoutEnabled") && timeout > 0.0).then(|| Duration::from_secs_f64(timeout)),
    }
}

impl Plugin for Discord {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "discord",
            name: "Discord Rich Presence",
            description: "Show your friends what you listen to with Rich Presence",
            default_enabled: false,
            pear: &["discord"],
        }
    }

    fn settings(&self) -> Vec<SettingSpec> {
        vec![
            SettingSpec::status("status", "Discord"),
            SettingSpec::action("reconnect", "Connect", "Connect to Discord now"),
            SettingSpec::action("clearActivity", "Clear activity", "Remove the current Rich Presence"),
            SettingSpec::toggle(
                "autoReconnect",
                "Auto reconnect",
                "Keep trying to connect when Discord isn't running or goes away",
                true,
            ),
            SettingSpec::toggle(
                "activityTimeoutEnabled",
                "Clear activity after timeout",
                "Clear the presence when music stays paused",
                true,
            ),
            SettingSpec::number(
                "activityTimeoutSeconds",
                "Inactivity timeout",
                "How long a pause lasts before the presence is cleared",
                600.0,
                0.0,
                86_400.0,
                1.0,
                "s",
            ),
            SettingSpec::toggle(
                "playOnYouTubeMusic",
                "Play on YouTube Music",
                "Add a \"Play on YouTube Music\" button",
                true,
            ),
            SettingSpec::toggle(
                "hideGitHubButton",
                "Hide GitHub link button",
                "Hide the \"View App On GitHub\" button",
                false,
            ),
            SettingSpec::toggle(
                "hideDurationLeft",
                "Hide duration left",
                "Don't show the elapsed/remaining time bar",
                false,
            ),
            SettingSpec::choice(
                "statusDisplayType",
                "Status text",
                "What Discord shows after \"Listening to\" in your status",
                "2",
                STATUS_DISPLAY,
            ),
        ]
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        self.stop();
        let stop = Shutdown::new();
        let (tx, rx) = mpsc::unbounded_channel();
        let endpoints = self.endpoints.clone().unwrap_or_else(ipc::default_endpoints);
        cx.rt.spawn(run(cx.clone(), rx, stop.clone(), endpoints));
        self.ctl = Some(tx);
        self.stop = Some(stop);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            s.trigger();
        }
        self.ctl = None;
    }

    fn settings_changed(&mut self, _cx: PluginCx) {
        self.send(Control::Refresh);
    }

    fn action(&mut self, key: &str, _cx: &PluginCx) {
        match key {
            "reconnect" => self.send(Control::Reconnect),
            "clearActivity" => self.send(Control::Clear),
            _ => {}
        }
    }
}

fn set_status(cx: &PluginCx, s: &str) {
    if cx.settings.str("status") != s {
        cx.settings.set("status", Value::String(s.to_owned()));
        cx.host.refresh();
    }
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Why a connected session ended.
enum Ended {
    Lost,
    Reconnect,
    Shutdown,
}

async fn run(cx: PluginCx, mut ctl: mpsc::UnboundedReceiver<Control>, stop: Shutdown, endpoints: Vec<PathBuf>) {
    let mut events = event_stream(&cx.hub, &stop);
    let mut backoff = RETRY_FIRST;
    let mut try_now = true;
    loop {
        if stop.is_set() {
            break;
        }
        if try_now {
            set_status(&cx, "Connecting…");
            match Connection::connect(&endpoints, CLIENT_ID).await {
                Ok(conn) => {
                    backoff = RETRY_FIRST;
                    let who =
                        conn.user.clone().map(|u| format!("Connected as {u}")).unwrap_or_else(|| "Connected".into());
                    set_status(&cx, &who);
                    match connected(&cx, conn, &mut events, &mut ctl, &stop).await {
                        Ended::Shutdown => break,
                        Ended::Reconnect => continue,
                        Ended::Lost => {}
                    }
                }
                Err(e) => tracing::debug!("discord: connect failed: {e}"),
            }
            set_status(&cx, "Disconnected");
        }
        // Wait to retry: the backoff when auto-reconnecting, else until "Connect" is pressed.
        let auto = cx.settings.bool("autoReconnect");
        let deadline = auto.then(|| tokio::time::Instant::now() + backoff);
        if auto {
            backoff = (backoff * 2).min(RETRY_MAX);
        }
        let next = loop {
            tokio::select! {
                _ = stop.wait() => break None,
                _ = async { match deadline { Some(d) => tokio::time::sleep_until(d).await, None => std::future::pending().await } } => break Some(true),
                c = ctl.recv() => match c {
                    Some(Control::Reconnect) => { backoff = RETRY_FIRST; break Some(true) }
                    Some(Control::Refresh) if !auto && cx.settings.bool("autoReconnect") => break Some(true),
                    Some(_) => {}
                    None => break None,
                },
                // Drain events while disconnected; the snapshot is read on connect.
                e = events.recv() => if e.is_none() { break None },
            }
        };
        match next {
            Some(t) => try_now = t,
            None => break,
        }
    }
    set_status(&cx, "");
}

async fn connected(
    cx: &PluginCx,
    mut conn: Connection,
    events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
    ctl: &mut mpsc::UnboundedReceiver<Control>,
    stop: &Shutdown,
) -> Ended {
    let mut th = Throttle::default();
    let mut cfg = config(&cx.settings);
    let connected_as = cx.settings.str("status");
    let now_playing = || cx.hub.read(NowPlaying::from_snapshot);

    // Pear's `ready` handler: show what's playing straight away.
    th.mark_event(Instant::now());
    let mut decision = th.update(now_playing().as_ref(), false, &cfg, Instant::now());
    loop {
        match decision {
            Decision::Send => {
                let act = now_playing().map(|i| activity::build_activity(&i, &cfg, unix_now()));
                if conn.set_activity(act).await.is_err() {
                    return Ended::Lost;
                }
            }
            Decision::Clear => {
                if conn.set_activity(None).await.is_err() {
                    return Ended::Lost;
                }
            }
            Decision::Defer(_) | Decision::Skip => {}
        }
        decision = Decision::Skip;
        let clear_at = th.clear_at.map(tokio::time::Instant::from_std);
        let deferred_at = th.deferred_at.map(tokio::time::Instant::from_std);
        tokio::select! {
            _ = stop.wait() => {
                let _ = conn.set_activity(None).await;
                conn.close().await;
                return Ended::Shutdown;
            }
            f = conn.next_frame() => match f {
                None => return Ended::Lost,
                Some((_, v)) => {
                    if let Some(status) = activity_status(&connected_as, &v) {
                        set_status(cx, &status);
                    }
                }
            },
            c = ctl.recv() => match c {
                None => {
                    let _ = conn.set_activity(None).await;
                    conn.close().await;
                    return Ended::Shutdown;
                }
                Some(Control::Reconnect) => {
                    conn.close().await;
                    return Ended::Reconnect;
                }
                Some(Control::Clear) => {
                    th.reset();
                    decision = Decision::Clear;
                }
                Some(Control::Refresh) => {
                    // Pear's `onConfigChange`: re-send with the new options.
                    cfg = config(&cx.settings);
                    th.mark_event(Instant::now());
                    th.reset();
                    decision = th.update(now_playing().as_ref(), false, &cfg, Instant::now());
                }
            },
            e = events.recv() => {
                let Some(e) = e else { return Ended::Shutdown };
                let now = Instant::now();
                decision = match e {
                    PlayerEvent::Tick(_) => {
                        if th.heartbeat_due(now) { th.update(now_playing().as_ref(), false, &cfg, now) } else { Decision::Skip }
                    }
                    PlayerEvent::TrackChanged(_) | PlayerEvent::StatusChanged(_) | PlayerEvent::DurationChanged(_) => {
                        th.mark_event(now);
                        th.update(now_playing().as_ref(), false, &cfg, now)
                    }
                    PlayerEvent::Seeked(_) => {
                        th.mark_event(now);
                        th.update(now_playing().as_ref(), true, &cfg, now)
                    }
                    _ => Decision::Skip,
                };
            }
            _ = async { match deferred_at { Some(d) => tokio::time::sleep_until(d).await, None => std::future::pending().await } } => {
                if th.deferred_due(now_playing().as_ref(), &cfg, Instant::now()) {
                    decision = Decision::Send;
                }
            }
            _ = async { match clear_at { Some(d) => tokio::time::sleep_until(d).await, None => std::future::pending().await } } => {
                th.reset();
                decision = Decision::Clear;
            }
        }
    }
}

/// The status after Discord answered a `SET_ACTIVITY`: what it shows, or why it refused it.
fn activity_status(connected_as: &str, frame: &Value) -> Option<String> {
    if frame.get("cmd").and_then(Value::as_str) != Some("SET_ACTIVITY") {
        return None;
    }
    if frame.get("evt").and_then(Value::as_str) == Some("ERROR") {
        let msg = frame.pointer("/data/message").and_then(Value::as_str).unwrap_or("unknown error");
        tracing::warn!("discord: {msg}");
        return Some(format!("{connected_as} · Discord refused the activity: {msg}"));
    }
    let showing = frame.pointer("/data/details").and_then(Value::as_str);
    Some(showing.map_or_else(|| connected_as.to_owned(), |s| format!("{connected_as} · Showing {s}")))
}

#[cfg(all(test, unix))]
mod tests;
