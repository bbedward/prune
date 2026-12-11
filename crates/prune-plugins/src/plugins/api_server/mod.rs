//! API server: a drop-in reimplementation of Pear Desktop's `api-server` plugin
//! (`src/plugins/api-server/backend/**`). Same routes under `/api/v1`, same JSON, same
//! `AUTH_AT_FIRST` / `NONE` auth with HS256 JWTs from `POST /auth/{id}`, the same WebSocket
//! messages at `/api/v1/ws`, the OpenAPI document at `/doc` and Swagger UI at `/swagger`.
//!
//! Defaults follow pear-desktop#4734: listen on 127.0.0.1:26538 and use a 32-byte random hex
//! secret. Volume is an integer 0–100 that round-trips (pear-desktop#4672), and positions come
//! from the position clock, so they're sub-second.
//!
//! Pear asked for approval with a modal dialog. Prune shows a notification and keeps the request
//! waiting until the user presses "Allow" (or "Deny") in the plugin's settings.

mod jwt;
mod openapi;
mod routes;
mod tls;
mod ws;

#[cfg(test)]
mod tests;

pub use jwt::{generate_secret, sign as sign_token};

use super::util::{Shutdown, event_stream};
use crate::api::{Host, Plugin, PluginCx, PluginMeta, PluginSettings, SettingSpec};
use parking_lot::Mutex;
use prune_core::Hub;
use serde_json::Value;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, oneshot};

pub const DEFAULT_PORT: u16 = 26538;
pub const DEFAULT_HOSTNAME: &str = "127.0.0.1";
pub const AUTH_AT_FIRST: &str = "AUTH_AT_FIRST";
pub const AUTH_NONE: &str = "NONE";
/// How long an authorization request waits for the user before it's denied.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

/// An authorization request waiting for the user.
struct Pending {
    id: String,
    origin: String,
    reply: oneshot::Sender<bool>,
}

/// State shared by the plugin (actions) and the server (auth route).
#[derive(Default)]
pub(crate) struct Shared {
    pending: Mutex<VecDeque<Pending>>,
}

impl Shared {
    /// Answers the oldest request, and any others from the same client id.
    fn answer_oldest(&self, allow: bool) -> Option<String> {
        let mut q = self.pending.lock();
        let first = q.pop_front()?;
        let id = first.id.clone();
        let _ = first.reply.send(allow);
        let (same, rest): (VecDeque<_>, VecDeque<_>) = q.drain(..).partition(|p| p.id == id);
        *q = rest;
        for p in same {
            let _ = p.reply.send(allow);
        }
        Some(id)
    }

    fn deny_all(&self) {
        for p in self.pending.lock().drain(..) {
            let _ = p.reply.send(false);
        }
    }

    fn describe(&self) -> String {
        let q = self.pending.lock();
        match q.front() {
            None => "No pending requests".into(),
            Some(p) if q.len() == 1 => format!("\"{}\" from {}", p.id, p.origin),
            Some(p) => format!("\"{}\" from {} (+{} more)", p.id, p.origin, q.len() - 1),
        }
    }
}

/// What the routes get.
#[derive(Clone)]
pub(crate) struct Ctx {
    pub hub: Hub,
    pub settings: PluginSettings,
    pub host: Arc<dyn Host>,
    pub shared: Arc<Shared>,
    /// WebSocket messages, already JSON.
    pub events: broadcast::Sender<String>,
    pub stop: Shutdown,
}

impl Ctx {
    pub fn auth_strategy(&self) -> String {
        let s = self.settings.str("authStrategy");
        if s == AUTH_NONE { s } else { AUTH_AT_FIRST.into() }
    }

    pub fn secret(&self) -> String {
        self.settings.str("secret")
    }

    pub fn authorized_clients(&self) -> Vec<String> {
        authorized_clients(&self.settings)
    }

    pub fn authorize(&self, id: &str) {
        let mut list = self.authorized_clients();
        if !list.iter().any(|c| c == id) {
            list.push(id.to_owned());
            self.settings.set("authorizedClients", Value::from(list));
            update_status(&self.settings, &self.shared, &*self.host, None);
        }
    }

    /// Pear's `AUTH_AT_FIRST` dialog: ask the user and wait for the answer.
    pub async fn ask_user(&self, id: &str, origin: &str) -> bool {
        let (tx, rx) = oneshot::channel();
        self.shared.pending.lock().push_back(Pending { id: id.to_owned(), origin: origin.to_owned(), reply: tx });
        update_status(&self.settings, &self.shared, &*self.host, None);
        self.host.notify(
            "API Server: authorization request",
            &format!(
                "{origin} wants to control Prune as \"{id}\". Allow or deny it in Settings › Plugins › API Server."
            ),
            None,
        );
        let answer = tokio::select! {
            r = rx => r.unwrap_or(false),
            _ = tokio::time::sleep(APPROVAL_TIMEOUT) => false,
            _ = self.stop.wait() => false,
        };
        // A timed-out request is still queued; drop it.
        self.shared.pending.lock().retain(|p| !p.reply.is_closed());
        update_status(&self.settings, &self.shared, &*self.host, None);
        answer
    }
}

fn authorized_clients(settings: &PluginSettings) -> Vec<String> {
    match settings.value("authorizedClients") {
        Value::Array(a) => a.into_iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

fn update_status(settings: &PluginSettings, shared: &Shared, host: &dyn Host, server: Option<String>) {
    if let Some(s) = server {
        settings.set("status", Value::String(s));
    }
    settings.set("pendingClient", Value::String(shared.describe()));
    let clients = authorized_clients(settings);
    let list = if clients.is_empty() { "None".to_owned() } else { clients.join(", ") };
    settings.set("authorizedList", Value::String(list));
    host.refresh();
}

/// Where and how the server listens; a change restarts it (as Pear's `onConfigChange`).
#[derive(Clone, Debug, PartialEq)]
struct Bind {
    hostname: String,
    port: u16,
    https: Option<(String, String)>,
}

impl Bind {
    fn from(settings: &PluginSettings) -> Self {
        let hostname = match settings.str("hostname").trim() {
            "" => DEFAULT_HOSTNAME.to_owned(),
            h => h.to_owned(),
        };
        let port = settings.f64("port").clamp(0.0, 65535.0) as u16;
        let (cert, key) = (settings.str("certPath"), settings.str("keyPath"));
        let https = (settings.bool("useHttps") && !cert.is_empty() && !key.is_empty()).then_some((cert, key));
        Self { hostname, port, https }
    }

    fn addr(&self) -> Result<SocketAddr, String> {
        use std::net::ToSocketAddrs;
        let host = self.hostname.trim_start_matches('[').trim_end_matches(']');
        (host, self.port)
            .to_socket_addrs()
            .map_err(|e| format!("Bad hostname {}: {e}", self.hostname))?
            .next()
            .ok_or_else(|| format!("Bad hostname {}", self.hostname))
    }
}

struct Running {
    stop: Shutdown,
    bind: Bind,
    done: std::sync::mpsc::Receiver<()>,
    events: broadcast::Sender<String>,
    hub: Hub,
    local_addr: SocketAddr,
}

#[derive(Default)]
pub struct ApiServer {
    shared: Arc<Shared>,
    running: Option<Running>,
}

impl ApiServer {
    /// The address the running server listens on (tests use port 0).
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.running.as_ref().map(|r| r.local_addr)
    }
}

impl Plugin for ApiServer {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "api-server",
            name: "API Server",
            description: "Control Prune over HTTP and WebSocket with Pear Desktop's API (Stream Deck plugins, scripts, web remotes).",
            default_enabled: false,
            pear: &["api-server"],
        }
    }

    fn settings(&self) -> Vec<SettingSpec> {
        const AUTH: &[(&str, &str)] = &[(AUTH_AT_FIRST, "Ask on first connection"), (AUTH_NONE, "No authorization")];
        vec![
            SettingSpec::status("status", "Server"),
            SettingSpec::text(
                "hostname",
                "Hostname",
                "127.0.0.1 listens only on this device; 0.0.0.0 on every network interface.",
                DEFAULT_HOSTNAME,
            ),
            SettingSpec::number("port", "Port", "", DEFAULT_PORT as f64, 0.0, 65535.0, 1.0, ""),
            SettingSpec::choice(
                "authStrategy",
                "Authorization",
                "How new clients get an access token from POST /auth/{id}.",
                AUTH_AT_FIRST,
                AUTH,
            ),
            SettingSpec::status("pendingClient", "Pending request"),
            SettingSpec::action("approve", "Allow pending client", "Give the waiting client an access token."),
            SettingSpec::action("deny", "Deny pending client", ""),
            SettingSpec::status("authorizedList", "Authorized clients"),
            SettingSpec::action("forgetClients", "Revoke all clients", "Clients will have to ask again."),
            SettingSpec::secret(
                "secret",
                "JWT secret",
                "Signs access tokens. Generated on first start; changing it signs every client out.",
            ),
            SettingSpec::toggle("useHttps", "Use HTTPS", "Needs a certificate and key (PEM).", false),
            SettingSpec::text("certPath", "Certificate file", "", ""),
            SettingSpec::text("keyPath", "Private key file", "", ""),
        ]
    }

    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if self.running.is_some() {
            return Ok(());
        }
        if cx.settings.str("secret").is_empty() {
            cx.settings.set("secret", Value::String(generate_secret()));
        }
        let bind = Bind::from(&cx.settings);
        let addr = bind.addr()?;
        let std_listener = std::net::TcpListener::bind(addr).map_err(|e| {
            let msg = format!("Can't listen on {addr}: {e}");
            update_status(&cx.settings, &self.shared, &*cx.host, Some(msg.clone()));
            msg
        })?;
        std_listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let local_addr = std_listener.local_addr().map_err(|e| e.to_string())?;
        let tls = match &bind.https {
            Some((cert, key)) => Some(tls::acceptor(cert, key).inspect_err(|e| {
                update_status(&cx.settings, &self.shared, &*cx.host, Some(e.clone()));
            })?),
            None => None,
        };

        let stop = Shutdown::new();
        let (events, _) = broadcast::channel(256);
        let ctx = Ctx {
            hub: cx.hub.clone(),
            settings: cx.settings.clone(),
            host: cx.host.clone(),
            shared: self.shared.clone(),
            events: events.clone(),
            stop: stop.clone(),
        };
        let (done_tx, done) = std::sync::mpsc::channel();
        let app = routes::router(ctx.clone());
        cx.rt.spawn(ws::pump(ctx.clone()));
        cx.rt.spawn(async move {
            let shutdown = stop_signal(ctx.stop.clone());
            let result = match tokio::net::TcpListener::from_std(std_listener) {
                Ok(listener) => match tls {
                    None => {
                        axum::serve(listener, app.into_make_service_with_connect_info::<tls::Remote>())
                            .with_graceful_shutdown(shutdown)
                            .await
                    }
                    Some(acceptor) => {
                        let listener = tls::TlsListener::new(listener, acceptor);
                        axum::serve(listener, app.into_make_service_with_connect_info::<tls::Remote>())
                            .with_graceful_shutdown(shutdown)
                            .await
                    }
                },
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                tracing::warn!("api-server stopped: {e}");
            }
            let _ = done_tx.send(());
        });

        let scheme = if bind.https.is_some() { "https" } else { "http" };
        update_status(&cx.settings, &self.shared, &*cx.host, Some(format!("Listening on {scheme}://{local_addr}")));
        self.running = Some(Running { stop, bind, done, events, hub: cx.hub.clone(), local_addr });
        Ok(())
    }

    fn stop(&mut self) {
        let Some(r) = self.running.take() else { return };
        // Pear tells sockets playback stopped when the app quits.
        let pos = r.hub.read(|s| s.clock.now());
        let _ = r.events.send(ws::stopped_message(pos));
        self.shared.deny_all();
        r.stop.trigger();
        let _ = r.done.recv_timeout(Duration::from_secs(3));
    }

    fn settings_changed(&mut self, cx: PluginCx) {
        // Like Pear's onConfigChange: only a new address/port/TLS setup restarts the server; auth
        // settings are read on every request.
        let same = self.running.as_ref().is_some_and(|r| r.bind == Bind::from(&cx.settings));
        if same {
            update_status(&cx.settings, &self.shared, &*cx.host, None);
            return;
        }
        self.stop();
        if let Err(e) = self.start(cx.clone()) {
            update_status(&cx.settings, &self.shared, &*cx.host, Some(e));
        }
    }

    fn action(&mut self, key: &str, cx: &PluginCx) {
        match key {
            "approve" | "deny" => {
                if let Some(id) = self.shared.answer_oldest(key == "approve") {
                    cx.host.toast(&format!(
                        "API Server: {} \"{id}\"",
                        if key == "approve" { "allowed" } else { "denied" }
                    ));
                }
            }
            "forgetClients" => cx.settings.set("authorizedClients", Value::Array(Vec::new())),
            _ => return,
        }
        update_status(&cx.settings, &self.shared, &*cx.host, None);
    }
}

async fn stop_signal(stop: Shutdown) {
    stop.wait().await;
    // Let the final WebSocket message go out before connections are torn down.
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// Hub events → the server's WebSocket broadcast (shared by `ws::pump`).
pub(crate) fn subscribe(ctx: &Ctx) -> tokio::sync::mpsc::UnboundedReceiver<prune_core::PlayerEvent> {
    event_stream(&ctx.hub, &ctx.stop)
}
