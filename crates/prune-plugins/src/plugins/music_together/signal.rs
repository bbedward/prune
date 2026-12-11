//! A PeerJS signalling-server client (peerjs 1.5.5 `api.ts` + `socket.ts`): fetch an id over
//! HTTP, then a WebSocket at `/peerjs?key=…&id=…&token=…&version=…` that relays OFFER / ANSWER /
//! CANDIDATE messages between peers, with a HEARTBEAT every 5 s.

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// PeerJS's cloud server, which Pear uses (`util.CLOUD_HOST`).
pub const CLOUD_SERVER: &str = "https://0.peerjs.com/";
pub const DEFAULT_KEY: &str = "peerjs";
/// The client version PeerJS reports; Pear ships peerjs 1.5.5.
pub const PEERJS_VERSION: &str = "1.5.5";
const HEARTBEAT: Duration = Duration::from_secs(5);

/// A signalling server: `https://host[:port]/path/`.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    /// Always starts and ends with `/`.
    pub path: String,
    pub key: String,
}

impl Server {
    pub fn parse(url: &str) -> Result<Self, String> {
        let url = url.trim();
        let url = if url.is_empty() { CLOUD_SERVER } else { url };
        let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            (true, url)
        };
        let (hostport, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
        let path = if path.ends_with('/') { path } else { format!("{path}/") };
        let (host, port) = match hostport.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?))) {
            Some((h, p)) => (h.to_owned(), p),
            None => (hostport.to_owned(), if secure { 443 } else { 80 }),
        };
        if host.is_empty() {
            return Err(format!("no host in {url}"));
        }
        Ok(Self { secure, host, port, path, key: DEFAULT_KEY.into() })
    }

    /// `GET {path}{key}/id?ts=…&version=…` (api.ts `retrieveId`).
    pub fn id_url(&self, ts: &str) -> String {
        let proto = if self.secure { "https" } else { "http" };
        format!("{proto}://{}:{}{}{}/id?ts={ts}&version={PEERJS_VERSION}", self.host, self.port, self.path, self.key)
    }

    /// socket.ts: `{ws}://host:port{path}peerjs?key=…&id=…&token=…&version=…`.
    pub fn ws_url(&self, id: &str, token: &str) -> String {
        let proto = if self.secure { "wss" } else { "ws" };
        format!(
            "{proto}://{}:{}{}peerjs?key={}&id={id}&token={token}&version={PEERJS_VERSION}",
            self.host, self.port, self.path, self.key
        )
    }
}

/// `Math.random().toString(36).slice(2)`-style token.
pub fn random_token() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    let mut n = u64::from_le_bytes(b);
    let mut s = String::new();
    for _ in 0..11 {
        let d = (n % 36) as u32;
        n /= 36;
        s.push(char::from_digit(d, 36).unwrap_or('0'));
    }
    s
}

/// A message to or from the server. The server fills in `src`; clients set `dst`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerMsg {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dst: Option<String>,
}

impl ServerMsg {
    pub fn to(kind: &str, dst: &str, payload: Value) -> Self {
        Self { kind: kind.into(), payload: Some(payload), src: None, dst: Some(dst.into()) }
    }
}

pub async fn retrieve_id(http: &reqwest::Client, server: &Server) -> Result<String, String> {
    let ts = format!(
        "{}{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0),
        random_token()
    );
    let resp =
        http.get(server.id_url(&ts)).send().await.map_err(|e| format!("Could not get an ID from the server: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Could not get an ID from the server: HTTP {}", resp.status()));
    }
    let id = resp.text().await.map_err(|e| e.to_string())?.trim().to_owned();
    if id.is_empty() {
        return Err("The server returned an empty ID".into());
    }
    Ok(id)
}

/// What the socket task reports.
#[derive(Debug)]
pub enum SocketEvent {
    Message(ServerMsg),
    /// The WebSocket closed or failed; the task has ended.
    Disconnected(String),
}

/// Opens the signalling WebSocket and runs it until `out` closes or the socket drops. Messages
/// sent on the returned sender go to the server; server messages come out of `events`.
pub async fn connect(
    server: &Server,
    id: &str,
    token: &str,
    events: mpsc::UnboundedSender<SocketEvent>,
) -> Result<mpsc::UnboundedSender<ServerMsg>, String> {
    let (ws, _) = tokio_tungstenite::connect_async(server.ws_url(id, token))
        .await
        .map_err(|e| format!("signalling server: {e}"))?;
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<ServerMsg>();
    tokio::spawn(async move {
        let mut beat = tokio::time::interval(HEARTBEAT);
        beat.tick().await;
        let reason = loop {
            tokio::select! {
                out = rx.recv() => match out {
                    Some(m) => {
                        let Ok(text) = serde_json::to_string(&m) else { continue };
                        if let Err(e) = sink.send(Message::text(text)).await {
                            break e.to_string();
                        }
                    }
                    None => {
                        let _ = sink.send(Message::Close(None)).await;
                        return;
                    }
                },
                _ = beat.tick() => {
                    if let Err(e) = sink.send(Message::text(r#"{"type":"HEARTBEAT"}"#)).await {
                        break e.to_string();
                    }
                }
                msg = stream.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(m) = serde_json::from_str::<ServerMsg>(&t)
                            && events.send(SocketEvent::Message(m)).is_err() {
                                return;
                            }
                    }
                    Some(Ok(Message::Close(_))) | None => break "socket closed".into(),
                    Some(Err(e)) => break e.to_string(),
                    Some(Ok(_)) => {}
                },
            }
        };
        let _ = events.send(SocketEvent::Disconnected(reason));
    });
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn urls_match_peerjs() {
        let s = Server::parse("").unwrap();
        assert_eq!(
            s,
            Server { secure: true, host: "0.peerjs.com".into(), port: 443, path: "/".into(), key: "peerjs".into() }
        );
        assert_eq!(s.ws_url("abc", "tok"), "wss://0.peerjs.com:443/peerjs?key=peerjs&id=abc&token=tok&version=1.5.5");
        assert_eq!(s.id_url("123"), "https://0.peerjs.com:443/peerjs/id?ts=123&version=1.5.5");
        let s = Server::parse("http://127.0.0.1:9000/myapp").unwrap();
        assert_eq!((s.secure, s.host.as_str(), s.port, s.path.as_str()), (false, "127.0.0.1", 9000, "/myapp/"));
        assert_eq!(s.ws_url("a", "b"), "ws://127.0.0.1:9000/myapp/peerjs?key=peerjs&id=a&token=b&version=1.5.5");
    }

    #[test]
    fn server_messages_roundtrip() {
        let offer = ServerMsg::to(
            "OFFER",
            "host-id",
            json!({"sdp": {"type": "offer", "sdp": "v=0"}, "type": "data", "connectionId": "dc_x", "label": "dc_x", "reliable": true, "serialization": "binary"}),
        );
        assert_eq!(
            serde_json::to_value(&offer).unwrap(),
            json!({"type": "OFFER", "payload": {"sdp": {"type": "offer", "sdp": "v=0"}, "type": "data", "connectionId": "dc_x", "label": "dc_x", "reliable": true, "serialization": "binary"}, "dst": "host-id"})
        );
        let open: ServerMsg = serde_json::from_str(r#"{"type":"OPEN"}"#).unwrap();
        assert_eq!(open.kind, "OPEN");
        let leave: ServerMsg = serde_json::from_str(r#"{"type":"LEAVE","src":"peer"}"#).unwrap();
        assert_eq!(leave.src.as_deref(), Some("peer"));
        assert_eq!(
            serde_json::to_string(&ServerMsg { kind: "HEARTBEAT".into(), ..Default::default() }).unwrap(),
            r#"{"type":"HEARTBEAT"}"#
        );
    }

    #[test]
    fn tokens_are_base36() {
        let t = random_token();
        assert_eq!(t.len(), 11);
        assert!(t.chars().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()));
    }
}
