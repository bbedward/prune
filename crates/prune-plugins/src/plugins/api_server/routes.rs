//! Pear's routes (`backend/routes/control.ts`, `auth.ts`), mapped to hub commands and snapshot
//! reads, plus Hono's CORS behaviour and the JWT guard on `/api/*`.

use super::{AUTH_AT_FIRST, AUTH_NONE, Ctx, jwt, openapi, tls, ws};
use crate::plugins::util::SongInfo;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use prune_core::{Command, LikeStatus, PlayerSnapshot, RepeatMode, Track};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

pub fn router(ctx: Ctx) -> Router {
    let v1 = Router::new()
        .route("/api/v1/previous", post(|s: State<Ctx>| cmd(s, Command::Previous)))
        .route("/api/v1/next", post(|s: State<Ctx>| cmd(s, Command::Next)))
        .route("/api/v1/play", post(|s: State<Ctx>| cmd(s, Command::Play)))
        .route("/api/v1/pause", post(|s: State<Ctx>| cmd(s, Command::Pause)))
        .route("/api/v1/toggle-play", post(|s: State<Ctx>| cmd(s, Command::PlayPause)))
        .route("/api/v1/like-state", get(like_state))
        .route("/api/v1/like", post(|s: State<Ctx>| cmd(s, Command::SetLike(LikeStatus::Like))))
        .route("/api/v1/dislike", post(|s: State<Ctx>| cmd(s, Command::SetLike(LikeStatus::Dislike))))
        .route("/api/v1/seek-to", post(seek_to))
        .route("/api/v1/go-back", post(go_back))
        .route("/api/v1/go-forward", post(go_forward))
        .route("/api/v1/shuffle", get(shuffle_state).post(|s: State<Ctx>| cmd(s, Command::ToggleShuffle)))
        .route("/api/v1/repeat-mode", get(repeat_mode))
        .route("/api/v1/switch-repeat", post(switch_repeat))
        .route("/api/v1/volume", get(volume_state).post(set_volume))
        .route("/api/v1/fullscreen", get(|| async { Json(json!({ "state": false })) }).post(set_fullscreen))
        .route("/api/v1/toggle-mute", post(|s: State<Ctx>| cmd(s, Command::ToggleMute)))
        .route("/api/v1/song-info", get(song))
        .route("/api/v1/song", get(song))
        .route("/api/v1/queue-info", get(queue))
        .route(
            "/api/v1/queue",
            get(queue).post(add_to_queue).patch(set_queue_index).delete(|s: State<Ctx>| cmd(s, Command::ClearQueue)),
        )
        .route("/api/v1/queue/next", get(next_song))
        .route("/api/v1/queue/{index}", axum::routing::patch(move_in_queue).delete(remove_from_queue))
        .route("/api/v1/search", post(search))
        .layer(middleware::from_fn_with_state(ctx.clone(), guard));

    Router::new()
        .route("/auth/{id}", post(auth))
        .route("/api/v1/ws", get(ws::handler))
        .route("/doc", get(|| async { Json(openapi::document()) }))
        .route("/swagger", get(|| async { Html(openapi::SWAGGER_HTML) }))
        .merge(v1)
        .fallback(|| async { (StatusCode::NOT_FOUND, "404 Not Found") })
        .layer(middleware::from_fn(cors))
        .with_state(ctx)
}

/// `axum::Json` without the content-type check on the way in (we never extract with it).
struct Json(Value);

impl IntoResponse for Json {
    fn into_response(self) -> Response {
        ([(header::CONTENT_TYPE, "application/json")], self.0.to_string()).into_response()
    }
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

async fn cmd(State(ctx): State<Ctx>, c: Command) -> Response {
    ctx.hub.send(c);
    no_content()
}

/// Hono's `cors()` (origin `*`) plus Pear's `Access-Control-Allow-Private-Network: true`.
async fn cors(req: Request, next: Next) -> Response {
    let pna =
        (header::HeaderName::from_static("access-control-allow-private-network"), HeaderValue::from_static("true"));
    if req.method() == Method::OPTIONS {
        let mut res = StatusCode::NO_CONTENT.into_response();
        let h = res.headers_mut();
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET,HEAD,PUT,POST,DELETE,PATCH"));
        if let Some(asked) = req.headers().get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
            h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, asked.clone());
            h.append(header::VARY, HeaderValue::from_static("Access-Control-Request-Headers"));
        }
        h.insert(pna.0, pna.1);
        return res;
    }
    let mut res = next.run(req).await;
    res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    res.headers_mut().insert(pna.0, pna.1);
    res
}

/// `hono/jwt`'s 401: plain "Unauthorized" with a `WWW-Authenticate` challenge.
fn unauthorized(url: &str, error: &str, description: &str) -> Response {
    let challenge = format!("Bearer realm=\"{url}\",error=\"{error}\",error_description=\"{description}\"");
    let mut res = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    if let Ok(v) = HeaderValue::from_str(&challenge) {
        res.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    res
}

/// Pear's two `/api/*` middlewares: a valid HS256 bearer token, then a client id the user allowed.
async fn guard(State(ctx): State<Ctx>, req: Request, next: Next) -> Response {
    if ctx.auth_strategy() == AUTH_NONE {
        return next.run(req).await;
    }
    let url = req.uri().to_string();
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim().to_owned());
    let Some(token) = token else {
        return unauthorized(&url, "invalid_request", "no authorization included in request");
    };
    let payload = match jwt::verify(&token, &ctx.secret(), now_secs()) {
        Ok(p) => p,
        Err(_) => return unauthorized(&url, "invalid_token", "token verification failure"),
    };
    let allowed = jwt::client_id(&payload).is_some_and(|id| ctx.authorized_clients().iter().any(|c| c == id));
    if !allowed {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }
    next.run(req).await
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `POST /auth/{id}`: Pear's `AUTH_AT_FIRST` asks the user; `NONE` hands out a token to anyone.
async fn auth(
    State(ctx): State<Ctx>,
    ConnectInfo(tls::Remote(remote)): ConnectInfo<tls::Remote>,
    Path(id): Path<String>,
) -> Response {
    let known = ctx.authorized_clients().contains(&id);
    if !known && ctx.auth_strategy() == AUTH_AT_FIRST && !ctx.ask_user(&id, &remote.ip().to_string()).await {
        return StatusCode::FORBIDDEN.into_response();
    }
    ctx.authorize(&id);
    Json(json!({ "accessToken": jwt::sign(&id, now_secs(), &ctx.secret()) })).into_response()
}

/// Zod's failed-validation answer from `@hono/zod-openapi` (400 with `success: false`).
fn bad_request(message: String) -> Response {
    let body = json!({ "success": false, "error": { "name": "ZodError", "message": message, "issues": [{ "code": "invalid_type", "message": message, "path": [] }] } });
    (StatusCode::BAD_REQUEST, Json(body)).into_response()
}

fn parse<T: DeserializeOwned>(body: &Bytes) -> Result<T, Response> {
    serde_json::from_slice(body).map_err(|e| bad_request(e.to_string()))
}

#[derive(Deserialize)]
struct Seconds {
    seconds: f64,
}

async fn seek_to(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match parse::<Seconds>(&body) {
        Ok(b) => cmd(State(ctx), Command::Seek(b.seconds.max(0.0))).await,
        Err(r) => r,
    }
}

async fn go_back(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match parse::<Seconds>(&body) {
        Ok(b) => cmd(State(ctx), Command::SeekBy(-b.seconds)).await,
        Err(r) => r,
    }
}

async fn go_forward(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match parse::<Seconds>(&body) {
        Ok(b) => cmd(State(ctx), Command::SeekBy(b.seconds)).await,
        Err(r) => r,
    }
}

pub fn like_json(s: &PlayerSnapshot) -> Value {
    let state = s.track.as_ref().map(|t| match t.like {
        LikeStatus::Like => "LIKE",
        LikeStatus::Dislike => "DISLIKE",
        LikeStatus::Indifferent => "INDIFFERENT",
    });
    json!({ "state": state })
}

async fn like_state(State(ctx): State<Ctx>) -> Response {
    Json(ctx.hub.read(like_json)).into_response()
}

async fn shuffle_state(State(ctx): State<Ctx>) -> Response {
    Json(json!({ "state": ctx.hub.read(|s| s.shuffle) })).into_response()
}

pub fn repeat_str(r: RepeatMode) -> &'static str {
    match r {
        RepeatMode::None => "NONE",
        RepeatMode::All => "ALL",
        RepeatMode::One => "ONE",
    }
}

async fn repeat_mode(State(ctx): State<Ctx>) -> Response {
    Json(json!({ "mode": repeat_str(ctx.hub.read(|s| s.repeat)) })).into_response()
}

#[derive(Deserialize)]
struct Iteration {
    iteration: f64,
}

/// Pear clicks the repeat button `iteration` times (NONE → ALL → ONE → NONE).
async fn switch_repeat(State(ctx): State<Ctx>, body: Bytes) -> Response {
    let b = match parse::<Iteration>(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let clicks = (b.iteration.max(0.0).ceil() as u64) % 3;
    for _ in 0..clicks {
        ctx.hub.send(Command::CycleRepeat);
    }
    no_content()
}

/// The API's volume: an integer percentage of the user-facing 0..=1 volume, so a POST reads back
/// unchanged (pear-desktop#4672).
pub fn volume_percent(v: f32) -> i64 {
    (f64::from(v) * 100.0).round().clamp(0.0, 100.0) as i64
}

pub fn volume_json(s: &PlayerSnapshot) -> Value {
    json!({ "state": volume_percent(s.volume), "isMuted": s.muted })
}

async fn volume_state(State(ctx): State<Ctx>) -> Response {
    Json(ctx.hub.read(volume_json)).into_response()
}

#[derive(Deserialize)]
struct Volume {
    volume: f64,
}

async fn set_volume(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match parse::<Volume>(&body) {
        Ok(b) => {
            let pct = b.volume.round().clamp(0.0, 100.0);
            cmd(State(ctx), Command::SetVolume((pct / 100.0) as f32)).await
        }
        Err(r) => r,
    }
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct Fullscreen {
    state: bool,
}

/// Prune has no fullscreen player view; accepted and ignored, and `GET` always reads `false`.
async fn set_fullscreen(body: Bytes) -> Response {
    match parse::<Fullscreen>(&body) {
        Ok(_) => no_content(),
        Err(r) => r,
    }
}

async fn song(State(ctx): State<Ctx>) -> Response {
    match ctx.hub.read(SongInfo::from_snapshot) {
        Some(info) => Json(serde_json::to_value(info).unwrap_or(Value::Null)).into_response(),
        None => no_content(),
    }
}

/// `m:ss` or `h:mm:ss`, as YouTube Music's `lengthText`.
pub fn length_text(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn runs(text: &str) -> Value {
    json!({ "runs": [{ "text": text }] })
}

/// One queue item as YouTube Music's `playlistPanelVideoRenderer`, the shape Pear's `GET /queue`
/// returns (the web app's own queue items).
pub fn queue_item(t: &Track, selected: bool) -> Value {
    let artists = t.artist_line();
    let mut byline: Vec<Value> = Vec::new();
    for (i, a) in t.artists.iter().enumerate() {
        if i > 0 {
            byline.push(json!({ "text": ", " }));
        }
        match &a.id {
            Some(id) => {
                byline.push(json!({ "text": a.name, "navigationEndpoint": { "browseEndpoint": { "browseId": id } } }))
            }
            None => byline.push(json!({ "text": a.name })),
        }
    }
    if let Some(al) = &t.album {
        byline.push(json!({ "text": " • " }));
        byline.push(json!({ "text": al.name, "navigationEndpoint": { "browseEndpoint": { "browseId": al.id } } }));
    }
    let thumbs: Vec<Value> =
        t.thumbnails.iter().map(|th| json!({ "url": th.url, "width": th.width, "height": th.height })).collect();
    let mut r = json!({
        "title": runs(&t.title),
        "longBylineText": { "runs": byline },
        "shortBylineText": runs(&artists),
        "thumbnail": { "thumbnails": thumbs },
        "selected": selected,
        "videoId": &*t.id,
        "navigationEndpoint": { "watchEndpoint": { "videoId": &*t.id } },
    });
    if let Some(d) = t.duration {
        let text = length_text(d);
        r["lengthText"] =
            json!({ "runs": [{ "text": text }], "accessibility": { "accessibilityData": { "label": text } } });
    }
    json!({ "playlistPanelVideoRenderer": r })
}

pub fn queue_json(s: &PlayerSnapshot) -> Value {
    let items: Vec<Value> = s.queue.iter().enumerate().map(|(i, t)| queue_item(t, Some(i) == s.queue_index)).collect();
    json!({ "items": items, "autoPlaying": false })
}

async fn queue(State(ctx): State<Ctx>) -> Response {
    Json(ctx.hub.read(queue_json)).into_response()
}

/// Pear's `GET /queue/next`: a few renderer fields of the item after the selected one.
pub fn next_song_json(s: &PlayerSnapshot) -> Option<Value> {
    let next = s.queue_index.map_or(0, |i| i + 1);
    let t = s.queue.get(next)?;
    let item = queue_item(t, false);
    let r = &item["playlistPanelVideoRenderer"];
    let mut out = json!({
        "title": t.title,
        "videoId": &*t.id,
        "thumbnail": r["thumbnail"],
        "shortBylineText": r["shortBylineText"],
    });
    if !r["lengthText"].is_null() {
        out["lengthText"] = r["lengthText"].clone();
    }
    Some(out)
}

async fn next_song(State(ctx): State<Ctx>) -> Response {
    match ctx.hub.read(next_song_json) {
        Some(v) => Json(v).into_response(),
        None => no_content(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddSong {
    video_id: String,
    #[serde(default)]
    insert_position: Option<String>,
}

async fn add_to_queue(State(ctx): State<Ctx>, body: Bytes) -> Response {
    let b = match parse::<AddSong>(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let after_current = match b.insert_position.as_deref() {
        None | Some("INSERT_AT_END") => false,
        Some("INSERT_AFTER_CURRENT_VIDEO") => true,
        Some(other) => {
            return bad_request(format!(
                "Invalid enum value. Expected 'INSERT_AT_END' | 'INSERT_AFTER_CURRENT_VIDEO', received '{other}'"
            ));
        }
    };
    // Pear answers before YouTube Music has fetched the item; we wait for the catalog so a
    // following GET /queue sees it, but still answer 204 if it can't be found (as Pear does).
    match ctx.host.track(&b.video_id).await {
        Ok(t) => ctx.hub.send(if after_current { Command::PlayNext(vec![t]) } else { Command::Enqueue(vec![t]) }),
        Err(e) => tracing::warn!("api-server: can't add {} to the queue: {e}", b.video_id),
    }
    no_content()
}

fn queue_index(raw: &str) -> Result<usize, Response> {
    raw.trim()
        .parse::<f64>()
        .ok()
        .filter(|f| f.fract() == 0.0 && *f >= 0.0)
        .map(|f| f as usize)
        .ok_or_else(|| bad_request(format!("Expected a non-negative integer, received '{raw}'")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToIndex {
    to_index: f64,
}

async fn move_in_queue(State(ctx): State<Ctx>, Path(index): Path<String>, body: Bytes) -> Response {
    let from = match queue_index(&index) {
        Ok(i) => i,
        Err(r) => return r,
    };
    match parse::<ToIndex>(&body) {
        Ok(b) => cmd(State(ctx), Command::MoveInQueue { from, to: b.to_index.max(0.0) as usize }).await,
        Err(r) => r,
    }
}

async fn remove_from_queue(State(ctx): State<Ctx>, Path(index): Path<String>) -> Response {
    match queue_index(&index) {
        Ok(i) => cmd(State(ctx), Command::RemoveFromQueue(i)).await,
        Err(r) => r,
    }
}

#[derive(Deserialize)]
struct SetIndex {
    index: f64,
}

async fn set_queue_index(State(ctx): State<Ctx>, body: Bytes) -> Response {
    match parse::<SetIndex>(&body) {
        Ok(b) if b.index >= 0.0 && b.index.fract() == 0.0 => cmd(State(ctx), Command::JumpTo(b.index as usize)).await,
        Ok(b) => bad_request(format!("Expected a non-negative integer, received {}", b.index)),
        Err(r) => r,
    }
}

#[derive(Deserialize)]
struct Search {
    query: String,
    params: Option<String>,
    continuation: Option<String>,
}

/// YouTube Music's raw search response, as Pear passes it through.
async fn search(State(ctx): State<Ctx>, body: Bytes) -> Response {
    let b = match parse::<Search>(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    match ctx.host.search_raw(&b.query, b.params.as_deref(), b.continuation.as_deref()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}
