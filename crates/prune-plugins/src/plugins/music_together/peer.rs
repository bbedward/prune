//! A PeerJS-compatible peer: the signalling handshake of peerjs 1.5.5 (`negotiator.ts`,
//! `peer.ts`) over WebRTC data channels from the `webrtc` crate, with PeerJS's `binary`
//! (BinaryPack) and `json` serializations. Pear's Music Together talks to this unchanged.

use super::binarypack::{self, Dechunker, Incoming, Pack};
use super::signal::{self, Server, ServerMsg, SocketEvent};
use crate::plugins::util::Shutdown;
use bytes::BytesMut;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use webrtc::data_channel::{DataChannel, DataChannelEvent, RTCDataChannelInit};
use webrtc::peer_connection::{
    PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder, RTCIceCandidateInit,
    RTCIceServer, RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSessionDescription,
};

/// Pear's `Connection` ICE servers (connection.ts).
pub fn pear_ice_servers() -> Vec<RTCIceServer> {
    let s = |urls: &[&str], user: &str, cred: &str| RTCIceServer {
        urls: urls.iter().map(|u| (*u).to_owned()).collect(),
        username: user.into(),
        credential: cred.into(),
    };
    vec![
        s(&["stun:stun.l.google.com:19302"], "", ""),
        s(&["turn:eu-0.turn.peerjs.com:3478", "turn:us-0.turn.peerjs.com:3478"], "peerjs", "peerjsp"),
        s(&["stun:freestun.net:3478"], "", ""),
        s(&["turn:freestun.net:3478"], "free", "free"),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Serialization {
    /// BinaryPack; PeerJS's default (`binary`, `binary-utf8`, `default`).
    Binary,
    Json,
}

impl Serialization {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "binary" | "binary-utf8" | "default" => Some(Serialization::Binary),
            "json" => Some(Serialization::Json),
            _ => None,
        }
    }
}

/// The OFFER payload of a PeerJS data connection (negotiator.ts `_makeOffer`).
pub fn offer_payload(sdp: &str, connection_id: &str) -> Value {
    json!({
        "sdp": { "type": "offer", "sdp": sdp },
        "type": "data",
        "connectionId": connection_id,
        "label": connection_id,
        "reliable": true,
        "serialization": "binary",
    })
}

pub fn answer_payload(sdp: &str, connection_id: &str) -> Value {
    json!({ "sdp": { "type": "answer", "sdp": sdp }, "type": "data", "connectionId": connection_id })
}

pub fn candidate_payload(c: &RTCIceCandidateInit, connection_id: &str) -> Value {
    json!({ "candidate": c, "type": "data", "connectionId": connection_id })
}

/// Encodes one application message for the wire, chunking BinaryPack above PeerJS's MTU.
pub fn encode(ser: Serialization, v: &Value, msg_id: &mut u32) -> Vec<Vec<u8>> {
    match ser {
        Serialization::Json => vec![serde_json::to_vec(v).unwrap_or_default()],
        Serialization::Binary => {
            let packed = binarypack::pack(&Pack::from_json(v));
            if packed.len() > binarypack::CHUNK_MTU {
                *msg_id += 1;
                binarypack::chunk(&packed, *msg_id)
            } else {
                vec![packed]
            }
        }
    }
}

#[derive(Debug)]
pub enum PeerEvent {
    /// Registered with the signalling server under this id.
    Open(String),
    /// A data connection is open (we dialled it if `outgoing`).
    Connected {
        conn: String,
        peer: String,
        outgoing: bool,
    },
    Data {
        conn: String,
        peer: String,
        data: Value,
    },
    Closed {
        conn: String,
        peer: String,
    },
    /// The peer we dialled isn't registered (`EXPIRE` or a server error about it).
    Unavailable(String),
    /// Lost the signalling server for good, or it refused us.
    Fatal(String),
}

#[derive(Debug)]
pub enum PeerCmd {
    Connect(String),
    /// Send to one connection, or every open one when `None`.
    Send(Option<String>, Value),
    Close(String),
}

#[derive(Clone)]
pub struct PeerHandle {
    pub id: String,
    tx: mpsc::UnboundedSender<PeerCmd>,
}

impl PeerHandle {
    pub fn connect(&self, peer: &str) {
        let _ = self.tx.send(PeerCmd::Connect(peer.to_owned()));
    }
    pub fn broadcast(&self, v: Value) {
        let _ = self.tx.send(PeerCmd::Send(None, v));
    }
    pub fn send_to(&self, conn: &str, v: Value) {
        let _ = self.tx.send(PeerCmd::Send(Some(conn.to_owned()), v));
    }
    pub fn close(&self, conn: &str) {
        let _ = self.tx.send(PeerCmd::Close(conn.to_owned()));
    }
}

enum Internal {
    Candidate(String, RTCIceCandidateInit),
    Channel(String, Arc<dyn DataChannel>),
    Open(String),
    Message(String, BytesMut),
    ChannelClosed(String),
    Failed(String),
}

struct Handler {
    conn: String,
    tx: mpsc::UnboundedSender<Internal>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if let Ok(init) = event.candidate.to_json()
            && !init.candidate.is_empty()
        {
            let _ = self.tx.send(Internal::Candidate(self.conn.clone(), init));
        }
    }
    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        if matches!(state, RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) {
            let _ = self.tx.send(Internal::Failed(self.conn.clone()));
        }
    }
    async fn on_data_channel(&self, dc: Arc<dyn DataChannel>) {
        let _ = self.tx.send(Internal::Channel(self.conn.clone(), dc));
    }
}

struct Conn {
    peer: String,
    pc: Arc<dyn PeerConnection>,
    dc: Option<Arc<dyn DataChannel>>,
    open: bool,
    outgoing: bool,
    ser: Serialization,
    remote_set: bool,
    pending_candidates: Vec<RTCIceCandidateInit>,
    dechunk: Dechunker,
    msg_id: u32,
}

/// Registers with the signalling server and runs the peer until `stop`.
pub async fn start(
    http: reqwest::Client,
    server: Server,
    ice: Vec<RTCIceServer>,
    events: mpsc::UnboundedSender<PeerEvent>,
    stop: Shutdown,
) -> Result<PeerHandle, String> {
    let id = signal::retrieve_id(&http, &server).await?;
    let token = signal::random_token();
    let (sock_tx, mut sock_rx) = mpsc::unbounded_channel();
    let sig = signal::connect(&server, &id, &token, sock_tx.clone()).await?;
    // Wait for OPEN (or a refusal) before handing out the id, as Pear's `waitForReady`.
    let open = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(ev) = sock_rx.recv().await {
            match ev {
                SocketEvent::Message(m) if m.kind == "OPEN" => return Ok(()),
                SocketEvent::Message(m) if matches!(m.kind.as_str(), "ERROR" | "ID-TAKEN" | "INVALID-KEY") => {
                    return Err(format!(
                        "{}: {}",
                        m.kind,
                        m.payload.as_ref().and_then(|p| p.get("msg")).and_then(Value::as_str).unwrap_or("")
                    ));
                }
                SocketEvent::Message(_) => {}
                SocketEvent::Disconnected(e) => return Err(e),
            }
        }
        Err("signalling server closed".to_owned())
    })
    .await
    .map_err(|_| "timed out waiting for the signalling server".to_owned())?;
    open?;
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let _ = events.send(PeerEvent::Open(id.clone()));
    let runner = Runner {
        id: id.clone(),
        token,
        server,
        ice,
        sig,
        sock_tx,
        events,
        conns: HashMap::new(),
        lost: HashMap::new(),
        internal: mpsc::unbounded_channel(),
    };
    tokio::spawn(runner.run(sock_rx, cmd_rx, stop));
    Ok(PeerHandle { id, tx: cmd_tx })
}

struct Runner {
    id: String,
    token: String,
    server: Server,
    ice: Vec<RTCIceServer>,
    sig: mpsc::UnboundedSender<ServerMsg>,
    sock_tx: mpsc::UnboundedSender<SocketEvent>,
    events: mpsc::UnboundedSender<PeerEvent>,
    conns: HashMap<String, Conn>,
    /// Signalling messages for connections we don't have yet (peer.ts `_storeMessage`).
    lost: HashMap<String, Vec<ServerMsg>>,
    internal: (mpsc::UnboundedSender<Internal>, mpsc::UnboundedReceiver<Internal>),
}

impl Runner {
    async fn run(
        mut self,
        mut sock_rx: mpsc::UnboundedReceiver<SocketEvent>,
        mut cmd_rx: mpsc::UnboundedReceiver<PeerCmd>,
        stop: Shutdown,
    ) {
        let mut attempt = 0u32;
        loop {
            tokio::select! {
                _ = stop.wait() => break,
                ev = sock_rx.recv() => match ev {
                    Some(SocketEvent::Message(m)) => { attempt = 0; self.on_server(m).await }
                    Some(SocketEvent::Disconnected(_)) | None => {
                        // connection.ts `reconnectLoop`: same id, backoff 1 s doubling to 30 s.
                        attempt += 1;
                        let backoff = Duration::from_millis((1000u64 << (attempt - 1).min(5)).min(30_000));
                        if stop.sleep(backoff).await {
                            break;
                        }
                        match signal::connect(&self.server, &self.id, &self.token, self.sock_tx.clone()).await {
                            Ok(sig) => self.sig = sig,
                            Err(_) => { let _ = self.sock_tx.send(SocketEvent::Disconnected("retry".into())); }
                        }
                    }
                },
                cmd = cmd_rx.recv() => match cmd {
                    Some(PeerCmd::Connect(peer)) => self.dial(peer).await,
                    Some(PeerCmd::Send(to, v)) => self.send(to.as_deref(), &v).await,
                    Some(PeerCmd::Close(conn)) => self.close(&conn, true).await,
                    None => break,
                },
                Some(i) = self.internal.1.recv() => self.on_internal(i).await,
            }
        }
        let ids: Vec<String> = self.conns.keys().cloned().collect();
        for c in ids {
            self.close(&c, true).await;
        }
    }

    async fn new_pc(&self, conn: &str) -> Result<Arc<dyn PeerConnection>, String> {
        let pc = PeerConnectionBuilder::new()
            .with_configuration(RTCConfigurationBuilder::new().with_ice_servers(self.ice.clone()).build())
            .with_handler(Arc::new(Handler { conn: conn.to_owned(), tx: self.internal.0.clone() }))
            .with_udp_addrs(vec!["0.0.0.0:0".to_owned()])
            .build()
            .await
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(pc))
    }

    fn signal(&self, kind: &str, dst: &str, payload: Value) {
        let _ = self.sig.send(ServerMsg::to(kind, dst, payload));
    }

    /// peer.ts `connect` + negotiator `_makeOffer`: we create the channel, labelled with the
    /// connection id, ordered (PeerJS `reliable: true`).
    async fn dial(&mut self, peer: String) {
        let conn = format!("dc_{}", signal::random_token());
        let result = async {
            let pc = self.new_pc(&conn).await?;
            let dc = pc
                .create_data_channel(&conn, Some(RTCDataChannelInit { ordered: true, ..Default::default() }))
                .await
                .map_err(|e| e.to_string())?;
            let offer = pc.create_offer(None).await.map_err(|e| e.to_string())?;
            pc.set_local_description(offer.clone()).await.map_err(|e| e.to_string())?;
            Ok::<_, String>((pc, dc, offer.sdp))
        }
        .await;
        match result {
            Ok((pc, dc, sdp)) => {
                self.signal("OFFER", &peer, offer_payload(&sdp, &conn));
                self.spawn_reader(&conn, dc.clone());
                self.conns.insert(conn.clone(), Conn::new(peer, pc, Some(dc), true, Serialization::Binary));
            }
            Err(e) => {
                tracing::warn!("music-together: dialling {peer} failed: {e}");
                let _ = self.events.send(PeerEvent::Unavailable(peer));
            }
        }
    }

    async fn on_server(&mut self, m: ServerMsg) {
        let src = m.src.clone().unwrap_or_default();
        match m.kind.as_str() {
            "OPEN" | "HEARTBEAT" => {}
            "ERROR" | "ID-TAKEN" | "INVALID-KEY" => {
                let msg =
                    m.payload.as_ref().and_then(|p| p.get("msg")).and_then(Value::as_str).unwrap_or("").to_owned();
                // peer-unavailable arrives as an EXPIRE; an ERROR naming no peer is fatal
                // unless we still have connections (connection.ts keeps going on unavailable-id).
                if self.conns.is_empty() {
                    let _ = self.events.send(PeerEvent::Fatal(format!("{} {msg}", m.kind)));
                }
            }
            "LEAVE" => {
                let gone: Vec<String> =
                    self.conns.iter().filter(|(_, c)| c.peer == src).map(|(k, _)| k.clone()).collect();
                for c in gone {
                    self.close(&c, false).await;
                }
            }
            "EXPIRE" => {
                let _ = self.events.send(PeerEvent::Unavailable(src));
            }
            "OFFER" => self.on_offer(src, m.payload.unwrap_or(Value::Null)).await,
            "ANSWER" | "CANDIDATE" => {
                let Some(conn) =
                    m.payload.as_ref().and_then(|p| p.get("connectionId")).and_then(Value::as_str).map(str::to_owned)
                else {
                    return;
                };
                if self.conns.contains_key(&conn) {
                    self.on_conn_signal(&conn, m).await;
                } else {
                    self.lost.entry(conn).or_default().push(m);
                }
            }
            _ => {}
        }
    }

    async fn on_offer(&mut self, src: String, payload: Value) {
        if payload.get("type").and_then(Value::as_str) != Some("data") {
            return; // media calls aren't part of Music Together
        }
        let Some(conn) = payload.get("connectionId").and_then(Value::as_str).map(str::to_owned) else { return };
        let ser = payload
            .get("serialization")
            .and_then(Value::as_str)
            .and_then(Serialization::parse)
            .unwrap_or(Serialization::Binary);
        let Some(sdp) = payload.get("sdp").and_then(|s| s.get("sdp")).and_then(Value::as_str).map(str::to_owned) else {
            return;
        };
        if self.conns.contains_key(&conn) {
            self.close(&conn, false).await;
        }
        let result = async {
            let pc = self.new_pc(&conn).await?;
            let offer = RTCSessionDescription::offer(sdp).map_err(|e| e.to_string())?;
            pc.set_remote_description(offer).await.map_err(|e| e.to_string())?;
            let answer = pc.create_answer(None).await.map_err(|e| e.to_string())?;
            pc.set_local_description(answer.clone()).await.map_err(|e| e.to_string())?;
            Ok::<_, String>((pc, answer.sdp))
        }
        .await;
        match result {
            Ok((pc, sdp)) => {
                self.signal("ANSWER", &src, answer_payload(&sdp, &conn));
                let mut c = Conn::new(src, pc, None, false, ser);
                c.remote_set = true;
                self.conns.insert(conn.clone(), c);
                for m in self.lost.remove(&conn).unwrap_or_default() {
                    self.on_conn_signal(&conn, m).await;
                }
            }
            Err(e) => tracing::warn!("music-together: answering {src} failed: {e}"),
        }
    }

    async fn on_conn_signal(&mut self, conn: &str, m: ServerMsg) {
        let Some(c) = self.conns.get_mut(conn) else { return };
        let payload = m.payload.unwrap_or(Value::Null);
        match m.kind.as_str() {
            "ANSWER" => {
                let Some(sdp) = payload.get("sdp").and_then(|s| s.get("sdp")).and_then(Value::as_str) else { return };
                let Ok(desc) = RTCSessionDescription::answer(sdp.to_owned()) else { return };
                if let Err(e) = c.pc.set_remote_description(desc).await {
                    tracing::warn!("music-together: bad answer: {e}");
                    return;
                }
                c.remote_set = true;
                for cand in std::mem::take(&mut c.pending_candidates) {
                    let _ = c.pc.add_ice_candidate(cand).await;
                }
            }
            "CANDIDATE" => {
                let Some(cand) = payload
                    .get("candidate")
                    .and_then(|v| serde_json::from_value::<RTCIceCandidateInit>(v.clone()).ok())
                else {
                    return;
                };
                if c.remote_set {
                    if let Err(e) = c.pc.add_ice_candidate(cand).await {
                        tracing::debug!("music-together: candidate rejected: {e}");
                    }
                } else {
                    c.pending_candidates.push(cand);
                }
            }
            _ => {}
        }
    }

    fn spawn_reader(&self, conn: &str, dc: Arc<dyn DataChannel>) {
        let tx = self.internal.0.clone();
        let conn = conn.to_owned();
        tokio::spawn(async move {
            while let Some(ev) = dc.poll().await {
                let msg = match ev {
                    DataChannelEvent::OnOpen => Internal::Open(conn.clone()),
                    DataChannelEvent::OnMessage(m) => Internal::Message(conn.clone(), m.data),
                    DataChannelEvent::OnClose => break,
                    _ => continue,
                };
                if tx.send(msg).is_err() {
                    return;
                }
            }
            let _ = tx.send(Internal::ChannelClosed(conn));
        });
    }

    async fn on_internal(&mut self, i: Internal) {
        match i {
            Internal::Candidate(conn, init) => {
                if let Some(c) = self.conns.get(&conn) {
                    self.signal("CANDIDATE", &c.peer, candidate_payload(&init, &conn));
                }
            }
            Internal::Channel(conn, dc) => {
                let Some(c) = self.conns.get_mut(&conn) else { return };
                if c.dc.is_none() {
                    c.dc = Some(dc.clone());
                    self.spawn_reader(&conn, dc);
                }
            }
            Internal::Open(conn) => {
                let Some(c) = self.conns.get_mut(&conn) else { return };
                if !c.open {
                    c.open = true;
                    let _ = self.events.send(PeerEvent::Connected {
                        conn: conn.clone(),
                        peer: c.peer.clone(),
                        outgoing: c.outgoing,
                    });
                }
            }
            Internal::Message(conn, data) => {
                let Some(c) = self.conns.get_mut(&conn) else { return };
                let value = match c.ser {
                    Serialization::Json => match serde_json::from_slice::<Value>(&data) {
                        Ok(v)
                            if v.get("__peerData").and_then(|p| p.get("type")).and_then(Value::as_str)
                                == Some("close") =>
                        {
                            None
                        }
                        Ok(v) => Some(Some(v)),
                        Err(_) => Some(None),
                    },
                    Serialization::Binary => match c.dechunk.handle(&data) {
                        Ok(Incoming::Data(p)) => Some(Some(p.to_json())),
                        Ok(Incoming::Pending) | Err(_) => Some(None),
                        Ok(Incoming::Close) => None,
                    },
                };
                match value {
                    Some(Some(data)) => {
                        let _ = self.events.send(PeerEvent::Data { conn, peer: c.peer.clone(), data });
                    }
                    Some(None) => {}
                    None => self.close(&conn, false).await,
                }
            }
            Internal::ChannelClosed(conn) | Internal::Failed(conn) => self.close(&conn, false).await,
        }
    }

    async fn send(&mut self, to: Option<&str>, v: &Value) {
        let targets: Vec<String> = match to {
            Some(c) => vec![c.to_owned()],
            None => self.conns.iter().filter(|(_, c)| c.open).map(|(k, _)| k.clone()).collect(),
        };
        let mut dead = Vec::new();
        for t in targets {
            let Some(c) = self.conns.get_mut(&t) else { continue };
            let Some(dc) = c.dc.clone().filter(|_| c.open) else { continue };
            for frame in encode(c.ser, v, &mut c.msg_id) {
                if dc.send(BytesMut::from(&frame[..])).await.is_err() {
                    dead.push(t.clone());
                    break;
                }
            }
        }
        for d in dead {
            Box::pin(self.close(&d, false)).await;
        }
    }

    /// Closes a connection. `flush` first tells the other side, as PeerJS `close({flush: true})`.
    async fn close(&mut self, conn: &str, flush: bool) {
        let Some(mut c) = self.conns.remove(conn) else { return };
        if flush
            && c.open
            && let Some(dc) = &c.dc
        {
            for frame in encode(c.ser, &json!({ "__peerData": { "type": "close" } }), &mut c.msg_id) {
                let _ = dc.send(BytesMut::from(&frame[..])).await;
            }
        }
        if let Some(dc) = &c.dc {
            let _ = dc.close().await;
        }
        let _ = c.pc.close().await;
        if c.open {
            let _ = self.events.send(PeerEvent::Closed { conn: conn.to_owned(), peer: c.peer });
        } else if c.outgoing {
            let _ = self.events.send(PeerEvent::Unavailable(c.peer));
        }
    }
}

impl Conn {
    fn new(
        peer: String,
        pc: Arc<dyn PeerConnection>,
        dc: Option<Arc<dyn DataChannel>>,
        outgoing: bool,
        ser: Serialization,
    ) -> Self {
        Self {
            peer,
            pc,
            dc,
            open: false,
            outgoing,
            ser,
            remote_set: false,
            pending_candidates: Vec::new(),
            dechunk: Dechunker::default(),
            msg_id: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signalling_payloads_match_peerjs_negotiator() {
        assert_eq!(
            offer_payload("v=0", "dc_abc"),
            json!({"sdp": {"type": "offer", "sdp": "v=0"}, "type": "data", "connectionId": "dc_abc", "label": "dc_abc", "reliable": true, "serialization": "binary"})
        );
        assert_eq!(
            answer_payload("v=0", "dc_abc"),
            json!({"sdp": {"type": "answer", "sdp": "v=0"}, "type": "data", "connectionId": "dc_abc"})
        );
        let cand = RTCIceCandidateInit {
            candidate: "candidate:1 1 udp 2122260223 192.168.1.2 54321 typ host".into(),
            sdp_mid: Some("0".into()),
            sdp_mline_index: Some(0),
            username_fragment: Some("uf".into()),
            url: None,
        };
        assert_eq!(
            candidate_payload(&cand, "dc_abc"),
            json!({"candidate": {"candidate": "candidate:1 1 udp 2122260223 192.168.1.2 54321 typ host", "sdpMid": "0", "sdpMLineIndex": 0, "usernameFragment": "uf"}, "type": "data", "connectionId": "dc_abc"})
        );
        // A browser's RTCIceCandidate JSON parses.
        let from_chrome: RTCIceCandidateInit = serde_json::from_value(json!({"candidate": "candidate:2 1 udp 1 abcd.local 5000 typ host", "sdpMid": "0", "sdpMLineIndex": 0, "usernameFragment": null})).unwrap();
        assert_eq!(from_chrome.sdp_mline_index, Some(0));
    }

    #[test]
    fn encodes_by_serialization() {
        let mut id = 0;
        let v = json!({"type": "SET_INDEX", "payload": {"index": 1}, "after": null});
        assert_eq!(encode(Serialization::Json, &v, &mut id), vec![serde_json::to_vec(&v).unwrap()]);
        let bin = encode(Serialization::Binary, &v, &mut id);
        assert_eq!(bin.len(), 1);
        assert_eq!(binarypack::unpack(&bin[0]).unwrap().to_json(), v);
        assert_eq!(Serialization::parse("binary-utf8"), Some(Serialization::Binary));
        assert_eq!(Serialization::parse("raw"), None);
    }
}
