//! Pear's Music Together messages (`connection.ts` `ConnectionEventMap`, `types.ts`), as they
//! travel over a PeerJS data connection: `{ type, payload, after }`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    #[serde(default)]
    pub handle_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub thumbnail: String,
}

impl Profile {
    /// Pear's `getDefaultProfile(connectionID, id = Date.now().toString())`.
    pub fn default_for(connection_id: &str, id: &str) -> Self {
        let short: String = id.chars().take(4).collect();
        let name = format!("Guest {short}");
        Self {
            id: connection_id.to_owned(),
            handle_id: format!("#music-together:{id}"),
            thumbnail: format!("https://ui-avatars.com/api/?name={}&background=random", name.replace(' ', "+")),
            name,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoData {
    pub video_id: String,
    /// Peer id of whoever added it. Pear fills it in when missing.
    #[serde(default)]
    pub owner_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "host-only")]
    HostOnly,
    #[default]
    #[serde(rename = "playlist")]
    Playlist,
    #[serde(rename = "all")]
    All,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::HostOnly => "host-only",
            Permission::Playlist => "playlist",
            Permission::All => "all",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "host-only" => Some(Permission::HostOnly),
            "playlist" => Some(Permission::Playlist),
            "all" => Some(Permission::All),
            _ => None,
        }
    }
    /// Pear's labels (`plugins.music-together.menu.permission.*`).
    pub fn label(self) -> &'static str {
        match self {
            Permission::HostOnly => "Only the host can control playlist and player",
            Permission::Playlist => "Allow guests to control playlist",
            Permission::All => "Allow guests to control playlist and player",
        }
    }
    /// The host's `permissionLevel` for a guest's `SYNC_PROGRESS`: 0 host-only, 1 playlist, 2 all.
    pub fn level(self) -> u8 {
        match self {
            Permission::HostOnly => 0,
            Permission::Playlist => 1,
            Permission::All => 2,
        }
    }
}

/// YouTube's player states, as Pear sends them in `SYNC_PROGRESS.state`.
pub const STATE_PLAYING: i64 = 1;
pub const STATE_PAUSED: i64 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    ClearQueue,
    AddSongs { video_list: Vec<VideoData>, index: Option<usize> },
    RemoveSong { index: usize },
    MoveSong { from: usize, to: usize },
    SetIndex { index: usize },
    Identify(Option<Profile>),
    SyncProfile(Option<BTreeMap<String, Profile>>),
    SyncQueue(Option<Vec<VideoData>>),
    SyncProgress(Option<Progress>),
    Permission(Option<Permission>),
    ConnectionClosed,
}

/// A message plus the ones Pear chains after it (`after`, e.g. `ADD_SONGS` then `SET_INDEX`).
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub msg: Msg,
    pub after: Vec<Event>,
}

impl From<Msg> for Event {
    fn from(msg: Msg) -> Self {
        Event { msg, after: Vec::new() }
    }
}

fn idx(v: &Value) -> Option<usize> {
    let f = v.as_f64()?;
    (f >= 0.0 && f.fract() == 0.0).then_some(f as usize)
}

impl Event {
    pub fn type_name(&self) -> &'static str {
        match self.msg {
            Msg::ClearQueue => "CLEAR_QUEUE",
            Msg::AddSongs { .. } => "ADD_SONGS",
            Msg::RemoveSong { .. } => "REMOVE_SONG",
            Msg::MoveSong { .. } => "MOVE_SONG",
            Msg::SetIndex { .. } => "SET_INDEX",
            Msg::Identify(_) => "IDENTIFY",
            Msg::SyncProfile(_) => "SYNC_PROFILE",
            Msg::SyncQueue(_) => "SYNC_QUEUE",
            Msg::SyncProgress(_) => "SYNC_PROGRESS",
            Msg::Permission(_) => "PERMISSION",
            Msg::ConnectionClosed => "CONNECTION_CLOSED",
        }
    }

    fn payload(&self) -> Value {
        match &self.msg {
            Msg::ClearQueue | Msg::ConnectionClosed => Value::Null,
            Msg::AddSongs { video_list, index } => {
                let mut p = json!({ "videoList": video_list });
                if let Some(i) = index {
                    p["index"] = json!(i);
                }
                p
            }
            Msg::RemoveSong { index } => json!({ "index": index }),
            Msg::MoveSong { from, to } => json!({ "fromIndex": from, "toIndex": to }),
            Msg::SetIndex { index } => json!({ "index": index }),
            Msg::Identify(p) => p.as_ref().map(|p| json!({ "profile": p })).unwrap_or(Value::Null),
            Msg::SyncProfile(p) => p.as_ref().map(|p| json!({ "profiles": p })).unwrap_or(Value::Null),
            Msg::SyncQueue(l) => l.as_ref().map(|l| json!({ "videoList": l })).unwrap_or(Value::Null),
            Msg::SyncProgress(p) => {
                p.as_ref().map(|p| serde_json::to_value(p).unwrap_or(Value::Null)).unwrap_or(Value::Null)
            }
            Msg::Permission(p) => p.map(|p| Value::String(p.as_str().into())).unwrap_or(Value::Null),
        }
    }

    /// The object Pear's `conn.send({ type, payload, after })` sends (`after: undefined` packs as nil).
    pub fn to_json(&self) -> Value {
        let after = if self.after.is_empty() {
            Value::Null
        } else {
            Value::Array(self.after.iter().map(Event::to_json).collect())
        };
        json!({ "type": self.type_name(), "payload": self.payload(), "after": after })
    }

    /// Parses what Pear's `registerConnection` accepts: an object with a truthy `type` and a
    /// `payload` key. Unknown types are `None` (Pear logs and ignores them).
    pub fn from_json(v: &Value) -> Option<Event> {
        let obj = v.as_object()?;
        let ty = obj.get("type")?.as_str()?;
        let payload = obj.get("payload")?;
        let p = |k: &str| payload.get(k);
        let msg = match ty {
            "CLEAR_QUEUE" => Msg::ClearQueue,
            "CONNECTION_CLOSED" => Msg::ConnectionClosed,
            "ADD_SONGS" => Msg::AddSongs {
                video_list: serde_json::from_value(p("videoList")?.clone()).ok()?,
                index: p("index").and_then(idx),
            },
            "REMOVE_SONG" => Msg::RemoveSong { index: idx(p("index")?)? },
            "MOVE_SONG" => Msg::MoveSong { from: idx(p("fromIndex")?)?, to: idx(p("toIndex")?)? },
            "SET_INDEX" => Msg::SetIndex { index: idx(p("index")?)? },
            "IDENTIFY" => Msg::Identify(p("profile").and_then(|v| serde_json::from_value(v.clone()).ok())),
            "SYNC_PROFILE" => Msg::SyncProfile(p("profiles").and_then(|v| serde_json::from_value(v.clone()).ok())),
            "SYNC_QUEUE" => Msg::SyncQueue(p("videoList").and_then(|v| serde_json::from_value(v.clone()).ok())),
            "SYNC_PROGRESS" => Msg::SyncProgress(if payload.is_object() {
                Some(Progress {
                    progress: p("progress").and_then(Value::as_f64),
                    state: p("state").and_then(Value::as_f64).map(|f| f as i64),
                    index: p("index").and_then(Value::as_f64).map(|f| f as i64),
                })
            } else {
                None
            }),
            "PERMISSION" => Msg::Permission(payload.as_str().and_then(Permission::parse)),
            _ => return None,
        };
        let after = obj
            .get("after")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Event::from_json).collect())
            .unwrap_or_default();
        Some(Event { msg, after })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_match_pear_connection_event_map() {
        let e = Event {
            msg: Msg::AddSongs {
                video_list: vec![VideoData { video_id: "abc".into(), owner_id: Some("p1".into()) }],
                index: None,
            },
            after: vec![Msg::SetIndex { index: 3 }.into()],
        };
        assert_eq!(
            e.to_json(),
            json!({
                "type": "ADD_SONGS",
                "payload": {"videoList": [{"videoId": "abc", "ownerId": "p1"}]},
                "after": [{"type": "SET_INDEX", "payload": {"index": 3}, "after": null}],
            })
        );
        assert_eq!(Event::from_json(&e.to_json()), Some(e));

        let cases = [
            (Msg::ClearQueue, json!(null)),
            (Msg::RemoveSong { index: 2 }, json!({"index": 2})),
            (Msg::MoveSong { from: 1, to: 4 }, json!({"fromIndex": 1, "toIndex": 4})),
            (Msg::SyncQueue(None), json!(null)),
            (Msg::SyncProfile(None), json!(null)),
            (Msg::Permission(None), json!(null)),
            (Msg::Permission(Some(Permission::HostOnly)), json!("host-only")),
            (
                Msg::SyncProgress(Some(Progress { progress: Some(12.5), state: Some(1), index: Some(0) })),
                json!({"progress": 12.5, "state": 1, "index": 0}),
            ),
            (Msg::SyncProgress(Some(Progress { state: Some(2), ..Default::default() })), json!({"state": 2})),
        ];
        for (msg, payload) in cases {
            let e = Event::from(msg);
            assert_eq!(e.to_json()["payload"], payload, "{}", e.type_name());
            assert_eq!(Event::from_json(&e.to_json()), Some(e));
        }
    }

    #[test]
    fn parses_pear_identify_and_profiles() {
        let v = json!({"type": "IDENTIFY", "payload": {"profile": {"id": "peer-1", "handleId": "@me", "name": "Me", "thumbnail": "https://x/y.jpg"}}, "after": null});
        let Some(Event { msg: Msg::Identify(Some(p)), .. }) = Event::from_json(&v) else { panic!() };
        assert_eq!(p.handle_id, "@me");
        let v = json!({"type": "SYNC_PROFILE", "payload": {"profiles": {"peer-1": {"id": "peer-1", "handleId": "@me", "name": "Me", "thumbnail": ""}}}});
        let Some(Event { msg: Msg::SyncProfile(Some(m)), .. }) = Event::from_json(&v) else { panic!() };
        assert_eq!(m["peer-1"].name, "Me");
        // A guest's ADD_SONGS before ownerId is filled in.
        let v = json!({"type": "ADD_SONGS", "payload": {"videoList": [{"videoId": "x"}], "index": 2}});
        let Some(Event { msg: Msg::AddSongs { video_list, index }, .. }) = Event::from_json(&v) else { panic!() };
        assert_eq!((video_list[0].owner_id.clone(), index), (None, Some(2)));
    }

    #[test]
    fn rejects_what_pear_rejects() {
        assert!(Event::from_json(&json!({"type": "SET_INDEX"})).is_none()); // no payload key
        assert!(Event::from_json(&json!({"type": "", "payload": null})).is_none());
        assert!(Event::from_json(&json!({"type": "NOPE", "payload": null})).is_none());
        assert!(Event::from_json(&json!("x")).is_none());
    }

    #[test]
    fn default_profile_like_pear() {
        let p = Profile::default_for("conn", "1733900000000");
        assert_eq!(p.name, "Guest 1733");
        assert_eq!(p.handle_id, "#music-together:1733900000000");
        assert_eq!(p.id, "conn");
    }
}
