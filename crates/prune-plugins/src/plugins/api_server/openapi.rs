//! The OpenAPI 3.1 document Pear serves at `/doc` (generated there by `@hono/zod-openapi` from
//! the route definitions), and the Swagger UI page at `/swagger`.

use serde_json::{Map, Value, json};

/// A route as `control.ts` / `auth.ts` / `websocket.ts` define it.
pub struct Route {
    pub method: &'static str,
    pub path: &'static str,
    pub summary: &'static str,
    pub description: &'static str,
    pub body: Option<fn() -> Value>,
    /// The 200 JSON schema; `None` means the route answers 204.
    pub ok: Option<fn() -> Value>,
    /// Also documents "204: no data" next to a 200.
    pub empty: Option<&'static str>,
    pub deprecated: bool,
}

const fn r(method: &'static str, path: &'static str, summary: &'static str, description: &'static str) -> Route {
    Route { method, path, summary, description, body: None, ok: None, empty: None, deprecated: false }
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required })
}
fn num_field(name: &str) -> Value {
    obj(json!({ name: { "type": "number" } }), &[name])
}
fn seconds() -> Value {
    num_field("seconds")
}
fn empty_object() -> Value {
    json!({ "type": "object", "properties": {} })
}

pub fn song_info_schema() -> Value {
    let media = ["AUDIO", "ORIGINAL_MUSIC_VIDEO", "USER_GENERATED_CONTENT", "PODCAST_EPISODE", "OTHER_VIDEO"];
    obj(
        json!({
            "title": { "type": "string" },
            "artist": { "type": "string" },
            "views": { "type": "number" },
            "uploadDate": { "type": "string" },
            "imageSrc": { "type": ["string", "null"] },
            "isPaused": { "type": "boolean" },
            "songDuration": { "type": "number" },
            "elapsedSeconds": { "type": "number" },
            "url": { "type": "string" },
            "album": { "type": ["string", "null"] },
            "videoId": { "type": "string" },
            "playlistId": { "type": "string" },
            "mediaType": { "type": "string", "enum": media },
        }),
        &["title", "artist", "views", "songDuration", "videoId", "mediaType"],
    )
}

pub fn routes() -> Vec<Route> {
    vec![
        r("post", "/api/v1/previous", "play previous song", "Plays the previous song in the queue"),
        r("post", "/api/v1/next", "play next song", "Plays the next song in the queue"),
        r("post", "/api/v1/play", "Play", "Change the state of the player to play"),
        r("post", "/api/v1/pause", "Pause", "Change the state of the player to pause"),
        r(
            "post",
            "/api/v1/toggle-play",
            "Toggle play/pause",
            "Change the state of the player to play if paused, or pause if playing",
        ),
        Route {
            ok: Some(|| {
                obj(
                    json!({ "state": { "type": ["string", "null"], "enum": ["DISLIKE", "INDIFFERENT", "LIKE", null] } }),
                    &["state"],
                )
            }),
            ..r("get", "/api/v1/like-state", "get like state", "Get the current like state")
        },
        r("post", "/api/v1/like", "like song", "Set the current song as liked"),
        r("post", "/api/v1/dislike", "dislike song", "Set the current song as disliked"),
        Route {
            body: Some(seconds),
            ..r("post", "/api/v1/seek-to", "seek", "Seek to a specific time in the current song")
        },
        Route {
            body: Some(seconds),
            ..r("post", "/api/v1/go-back", "go back", "Move the current song back by a number of seconds")
        },
        Route {
            body: Some(seconds),
            ..r("post", "/api/v1/go-forward", "go forward", "Move the current song forward by a number of seconds")
        },
        Route {
            ok: Some(|| obj(json!({ "state": { "type": ["boolean", "null"] } }), &["state"])),
            ..r("get", "/api/v1/shuffle", "get shuffle state", "Get the current shuffle state")
        },
        r("post", "/api/v1/shuffle", "shuffle", "Shuffle the queue"),
        Route {
            ok: Some(|| {
                obj(json!({ "mode": { "type": ["string", "null"], "enum": ["ONE", "NONE", "ALL", null] } }), &["mode"])
            }),
            ..r("get", "/api/v1/repeat-mode", "get current repeat mode", "Get the current repeat mode (NONE, ALL, ONE)")
        },
        Route {
            body: Some(|| num_field("iteration")),
            ..r("post", "/api/v1/switch-repeat", "switch repeat", "Switch the repeat mode")
        },
        Route {
            body: Some(|| num_field("volume")),
            ..r("post", "/api/v1/volume", "set volume", "Set the volume of the player")
        },
        Route {
            ok: Some(|| {
                obj(json!({ "state": { "type": "number" }, "isMuted": { "type": "boolean" } }), &["state", "isMuted"])
            }),
            ..r("get", "/api/v1/volume", "get volume state", "Get the current volume state of the player")
        },
        Route {
            body: Some(|| obj(json!({ "state": { "type": "boolean" } }), &["state"])),
            ..r("post", "/api/v1/fullscreen", "set fullscreen", "Set the fullscreen state of the player")
        },
        r("post", "/api/v1/toggle-mute", "toggle mute", "Toggle the mute state of the player"),
        Route {
            ok: Some(|| obj(json!({ "state": { "type": "boolean" } }), &["state"])),
            ..r("get", "/api/v1/fullscreen", "get fullscreen state", "Get the current fullscreen state")
        },
        Route {
            ok: Some(empty_object),
            empty: Some("No queue info"),
            deprecated: true,
            ..r("get", "/api/v1/queue-info", "get current queue info", "Get the current queue info")
        },
        Route {
            ok: Some(song_info_schema),
            empty: Some("No song info"),
            deprecated: true,
            ..r("get", "/api/v1/song-info", "get current song info", "Get the current song info")
        },
        Route {
            ok: Some(song_info_schema),
            empty: Some("No song info"),
            ..r("get", "/api/v1/song", "get current song info", "Get the current song info")
        },
        Route {
            ok: Some(song_info_schema),
            empty: Some("No next song in queue"),
            ..r(
                "get",
                "/api/v1/queue/next",
                "get next song info",
                "Get information about the next song in the queue (relative index +1)",
            )
        },
        Route {
            ok: Some(empty_object),
            empty: Some("No queue info"),
            ..r("get", "/api/v1/queue", "get current queue info", "Get the current queue info")
        },
        Route {
            body: Some(|| {
                obj(
                    json!({ "videoId": { "type": "string" }, "insertPosition": { "type": "string", "enum": ["INSERT_AT_END", "INSERT_AFTER_CURRENT_VIDEO"], "default": "INSERT_AT_END" } }),
                    &["videoId"],
                )
            }),
            ..r("post", "/api/v1/queue", "add song to queue", "Add a song to the queue")
        },
        Route {
            body: Some(|| num_field("toIndex")),
            ..r("patch", "/api/v1/queue/{index}", "move song in queue", "Move a song in the queue")
        },
        r("delete", "/api/v1/queue/{index}", "remove song from queue", "Remove a song from the queue"),
        Route {
            body: Some(|| obj(json!({ "index": { "type": "integer", "minimum": 0 } }), &["index"])),
            ..r("patch", "/api/v1/queue", "set queue index", "Set the current index of the queue")
        },
        r("delete", "/api/v1/queue", "clear queue", "Clear the queue"),
        Route {
            body: Some(|| {
                obj(
                    json!({ "query": { "type": "string" }, "params": { "type": "string" }, "continuation": { "type": "string" } }),
                    &["query"],
                )
            }),
            ok: Some(empty_object),
            ..r("post", "/api/v1/search", "search for a song", "search for a song")
        },
        r("post", "/auth/{id}", "", ""),
        r("get", "/api/v1/ws", "websocket endpoint", "WebSocket endpoint for real-time updates"),
    ]
}

fn operation(route: &Route) -> Value {
    let mut op = Map::new();
    op.insert("summary".into(), json!(route.summary));
    op.insert("description".into(), json!(route.description));
    if route.deprecated {
        op.insert("deprecated".into(), json!(true));
    }
    let mut params = Vec::new();
    if route.path.contains("{index}") {
        params.push(json!({ "schema": { "type": ["integer", "null"], "minimum": 0 }, "required": true, "name": "index", "in": "path" }));
    }
    let mut responses = Map::new();
    match route.path {
        "/auth/{id}" => {
            op.insert("security".into(), json!([]));
            params.push(json!({ "schema": { "type": "string" }, "required": true, "name": "id", "in": "path" }));
            responses.insert("200".into(), json!({ "description": "Success", "content": { "application/json": { "schema": obj(json!({ "accessToken": { "type": "string" } }), &["accessToken"]) } } }));
            responses.insert("403".into(), json!({ "description": "Forbidden" }));
        }
        "/api/v1/ws" => {
            let desc =
                "Authentication token. Required when the API server authStrategy is not NONE; optional otherwise.";
            params.push(json!({ "schema": { "type": "string", "description": desc }, "required": false, "name": "token", "in": "query" }));
            responses.insert("101".into(), json!({ "description": "Switching Protocols" }));
        }
        _ => match route.ok {
            Some(schema) => {
                responses.insert(
                    "200".into(),
                    json!({ "description": "Success", "content": { "application/json": { "schema": schema() } } }),
                );
                if let Some(d) = route.empty {
                    responses.insert("204".into(), json!({ "description": d }));
                }
            }
            None => {
                responses.insert("204".into(), json!({ "description": "Success" }));
            }
        },
    }
    if !params.is_empty() {
        op.insert("parameters".into(), Value::Array(params));
    }
    if let Some(body) = route.body {
        op.insert("requestBody".into(), json!({ "content": { "application/json": { "schema": body() } } }));
    }
    op.insert("responses".into(), Value::Object(responses));
    Value::Object(op)
}

/// Pear's `/doc`.
pub fn document() -> Value {
    let mut paths = Map::new();
    for route in routes() {
        let entry = paths.entry(route.path.to_owned()).or_insert_with(|| json!({}));
        entry[route.method] = operation(&route);
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "version": "1.0.0",
            "title": "Prune API Server",
            "description": "Note: You need to get an access token using the `/auth/{id}` endpoint first to call any API endpoints under `/api`.",
        },
        "security": [{ "bearerAuth": [] }],
        "components": {
            "securitySchemes": { "bearerAuth": { "type": "http", "scheme": "bearer", "bearerFormat": "JWT" } },
            "schemas": {},
            "parameters": {},
        },
        "paths": paths,
        "webhooks": {},
    })
}

/// `@hono/swagger-ui`'s page, pointed at `/doc`.
pub const SWAGGER_HTML: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta name="description" content="SwaggerUI" />
    <title>SwaggerUI</title>
    <link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist/swagger-ui.css" />
  </head>
  <body>
    <div id="swagger-ui"></div>
    <script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist/swagger-ui-bundle.js" crossorigin="anonymous"></script>
    <script>
      window.onload = () => {
        window.ui = SwaggerUIBundle({ dom_id: '#swagger-ui', url: '/doc' });
      };
    </script>
  </body>
</html>
"#;
