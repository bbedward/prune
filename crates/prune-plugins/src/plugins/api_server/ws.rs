//! `GET /api/v1/ws` (Pear's `backend/routes/websocket.ts`): `PLAYER_INFO` on connect, then
//! `VIDEO_CHANGED`, `PLAYER_STATE_CHANGED`, `POSITION_CHANGED`, `VOLUME_CHANGED`,
//! `REPEAT_CHANGED` and `SHUFFLE_CHANGED`. With authorization on, the token comes as `?token=`;
//! a bad one is accepted then closed with 1008 "Unauthorized", as Pear does.

use super::routes::{now_secs, repeat_str, volume_percent};
use super::{AUTH_NONE, Ctx, jwt, subscribe};
use crate::plugins::util::SongInfo;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use prune_core::{PlaybackStatus, PlayerEvent, PlayerSnapshot};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::error::RecvError;

fn message(kind: &str, fields: Value) -> String {
    let mut obj = Map::new();
    obj.insert("type".into(), Value::String(kind.into()));
    if let Value::Object(f) = fields {
        obj.extend(f);
    }
    Value::Object(obj).to_string()
}

fn song_value(s: &PlayerSnapshot) -> Option<Value> {
    SongInfo::from_snapshot(s).and_then(|i| serde_json::to_value(i).ok())
}

/// Pear's `createPlayerState`, sent as `PLAYER_INFO` when a socket opens.
pub fn player_info(s: &PlayerSnapshot) -> String {
    let mut v = json!({
        "isPlaying": s.track.is_some() && s.status == PlaybackStatus::Playing,
        "muted": s.muted,
        "position": if s.track.is_some() { s.clock.now() } else { 0.0 },
        "volume": volume_percent(s.volume),
        "repeat": repeat_str(s.repeat),
        "shuffle": s.shuffle,
    });
    if let Some(song) = song_value(s) {
        v["song"] = song;
    }
    message("PLAYER_INFO", v)
}

/// What Pear sends on quit.
pub fn stopped_message(position: f64) -> String {
    message("PLAYER_STATE_CHANGED", json!({ "isPlaying": false, "position": position }))
}

/// Turns one hub event into Pear's WebSocket message. `last_second` throttles position updates
/// to one per second of playback, like Pear's `time-changed`.
pub fn event_message(ev: &PlayerEvent, s: &PlayerSnapshot, last_second: &mut Option<u64>) -> Option<String> {
    match ev {
        PlayerEvent::TrackChanged(Some(_)) => {
            *last_second = Some(0);
            Some(message("VIDEO_CHANGED", json!({ "song": song_value(s)?, "position": 0 })))
        }
        PlayerEvent::StatusChanged(st) => Some(message(
            "PLAYER_STATE_CHANGED",
            json!({ "isPlaying": *st == PlaybackStatus::Playing, "position": s.clock.now() }),
        )),
        PlayerEvent::Seeked(t) => {
            *last_second = Some(t.max(0.0) as u64);
            Some(message("POSITION_CHANGED", json!({ "position": t })))
        }
        PlayerEvent::Tick(clock) => {
            let pos = clock.now();
            let sec = pos.max(0.0) as u64;
            if *last_second == Some(sec) {
                return None;
            }
            *last_second = Some(sec);
            Some(message("POSITION_CHANGED", json!({ "position": pos })))
        }
        PlayerEvent::VolumeChanged { volume, muted } => {
            Some(message("VOLUME_CHANGED", json!({ "volume": volume_percent(*volume), "muted": muted })))
        }
        PlayerEvent::RepeatChanged(r) => Some(message("REPEAT_CHANGED", json!({ "repeat": repeat_str(*r) }))),
        PlayerEvent::ShuffleChanged(on) => Some(message("SHUFFLE_CHANGED", json!({ "shuffle": on }))),
        _ => None,
    }
}

/// Hub events → JSON for every socket, until the server stops.
pub async fn pump(ctx: Ctx) {
    let mut rx = subscribe(&ctx);
    let mut last_second = None;
    while let Some(ev) = rx.recv().await {
        if ctx.events.receiver_count() == 0 {
            continue;
        }
        if let Some(msg) = ctx.hub.read(|s| event_message(&ev, s, &mut last_second)) {
            let _ = ctx.events.send(msg);
        }
    }
}

#[derive(Deserialize)]
pub struct WsQuery {
    token: Option<String>,
}

pub async fn handler(State(ctx): State<Ctx>, Query(q): Query<WsQuery>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| serve(ctx, q.token, socket))
}

fn token_ok(ctx: &Ctx, token: Option<&str>) -> bool {
    if ctx.auth_strategy() == AUTH_NONE {
        return true;
    }
    let Some(token) = token else { return false };
    match jwt::verify(token, &ctx.secret(), now_secs()) {
        Ok(p) => jwt::client_id(&p).is_some_and(|id| ctx.authorized_clients().iter().any(|c| c == id)),
        Err(_) => false,
    }
}

async fn serve(ctx: Ctx, token: Option<String>, mut socket: WebSocket) {
    if !token_ok(&ctx, token.as_deref()) {
        let frame = CloseFrame { code: 1008, reason: "Unauthorized".into() };
        let _ = socket.send(Message::Close(Some(frame))).await;
        return;
    }
    // Subscribe before reading the snapshot so nothing between the two is lost.
    let mut events = ctx.events.subscribe();
    let hello = ctx.hub.read(player_info);
    if socket.send(Message::Text(hello.into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            biased;
            msg = events.recv() => match msg {
                Ok(text) => {
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                // Pear ignores what clients send.
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
            _ = ctx.stop.wait() => break,
        }
    }
    // Flush anything already queued (the "stopped" message), then close.
    while let Ok(text) = events.try_recv() {
        let _ = socket.send(Message::Text(text.into())).await;
    }
    let _ = socket.send(Message::Close(None)).await;
}
