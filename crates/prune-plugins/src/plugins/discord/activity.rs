//! What Pear's Discord plugin shows (discord-service.ts `buildActivityInfo`, utils.ts) and when it
//! sends it (`updateActivity`'s throttle), as pure code.

use prune_core::{PlaybackStatus, PlayerSnapshot};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

/// Pear's `PROGRESS_THROTTLE_MS`: at most one unforced update per 15 s.
pub const PROGRESS_THROTTLE: Duration = Duration::from_secs(15);
/// Pear's `TIME_UPDATE_DEBOUNCE_MS`: position heartbeats reach the throttle at most every 5 s.
pub const TIME_UPDATE_DEBOUNCE: Duration = Duration::from_secs(5);
/// Pear's `HANGUL_FILLER`, padding one-character fields (Discord wants at least two).
const HANGUL_FILLER: char = '\u{3164}';
/// Discord's activity type "Listening".
pub const ACTIVITY_LISTENING: u8 = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub play_on_button: bool,
    pub hide_github_button: bool,
    pub hide_duration_left: bool,
    /// Discord's `StatusDisplayType`: 0 app name, 1 state (artist), 2 details (title).
    pub status_display_type: u8,
    pub activity_timeout: Option<Duration>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            play_on_button: true,
            hide_github_button: false,
            hide_duration_left: false,
            status_display_type: 2,
            activity_timeout: Some(Duration::from_secs(600)),
        }
    }
}

/// The parts of Pear's `SongInfo` the presence uses.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub artist_url: Option<String>,
    pub album: Option<String>,
    pub image: Option<String>,
    pub url: String,
    pub paused: bool,
    pub elapsed: f64,
    pub duration: f64,
}

impl NowPlaying {
    pub fn from_snapshot(s: &PlayerSnapshot) -> Option<Self> {
        let t = s.track.as_ref()?;
        let artist = t.artist_line();
        if t.title.is_empty() && artist.is_empty() {
            return None;
        }
        Some(Self {
            video_id: t.id.to_string(),
            title: t.title.clone(),
            artist,
            artist_url: t
                .artists
                .first()
                .and_then(|a| a.id.as_ref())
                .map(|id| format!("https://music.youtube.com/channel/{id}")),
            album: t.album.as_ref().map(|a| a.name.clone()).filter(|a| !a.is_empty()),
            image: t.art_url(544),
            url: t.watch_url(),
            paused: s.status != PlaybackStatus::Playing,
            elapsed: s.clock.now(),
            duration: s.duration().unwrap_or(0.0),
        })
    }
}

/// Pear's `truncateString`.
fn truncate(s: &str, len: usize) -> String {
    if s.chars().count() > len { format!("{}...", s.chars().take(len - 3).collect::<String>()) } else { s.to_owned() }
}

/// Pear's `sanitizeActivityText`: trimmed, at most 128 chars, at least 2.
pub fn sanitize(input: &str, fallback: &str) -> String {
    let t = input.trim();
    let text = if t.is_empty() { fallback.trim() } else { t };
    let mut s = truncate(text, 128);
    if s.is_empty() {
        return fallback.to_owned();
    }
    while s.chars().count() < 2 {
        s.push('\u{2800}');
    }
    s
}

/// Pear's `padHangulFields`.
fn pad_short(s: &str) -> String {
    let n = s.chars().count();
    if n == 1 { format!("{s}{HANGUL_FILLER}") } else { s.to_owned() }
}

/// Pear's `buildDiscordButtons`.
pub fn buttons(cfg: &Config, info: &NowPlaying) -> Option<Value> {
    let mut b = Vec::new();
    if cfg.play_on_button && !info.url.is_empty() {
        b.push(json!({ "label": "Play on YouTube Music", "url": info.url }));
    }
    if !cfg.hide_github_button {
        b.push(json!({ "label": "View App On GitHub", "url": "https://github.com/bbedward/prune" }));
    }
    (!b.is_empty()).then_some(Value::Array(b))
}

/// The raw `activity` object for `SET_ACTIVITY`. `now_unix` is the wall clock in seconds; the
/// timestamps are whole seconds, as Pear sends them.
pub fn build_activity(info: &NowPlaying, cfg: &Config, now_unix: f64) -> Value {
    let title = pad_short(&info.title);
    let artist = pad_short(&info.artist);
    let mut a = Map::new();
    a.insert("type".into(), json!(ACTIVITY_LISTENING));
    a.insert("status_display_type".into(), json!(cfg.status_display_type));
    a.insert("details".into(), json!(sanitize(&title, "undefined")));
    if !info.url.is_empty() {
        a.insert("details_url".into(), json!(info.url));
    }
    a.insert("state".into(), json!(sanitize(&artist, "undefined")));
    if let Some(u) = info.artist_url.as_ref().filter(|u| !u.is_empty()) {
        a.insert("state_url".into(), json!(u));
    }
    let mut assets = Map::new();
    if let Some(img) = &info.image {
        assets.insert("large_image".into(), json!(img));
    }
    if info.paused {
        assets.insert("large_text".into(), json!("\u{23F8}\u{FE0E}"));
    } else {
        if let Some(album) = &info.album {
            assets.insert("large_text".into(), json!(sanitize(&pad_short(album), "undefined")));
        }
        if !cfg.hide_duration_left && info.duration > 0.0 {
            let start = now_unix - info.elapsed;
            a.insert(
                "timestamps".into(),
                json!({ "start": start.floor() as i64, "end": (start + info.duration).floor() as i64 }),
            );
        }
    }
    if !assets.is_empty() {
        a.insert("assets".into(), Value::Object(assets));
    }
    if let Some(b) = buttons(cfg, info) {
        a.insert("buttons".into(), b);
    }
    a.insert("instance".into(), json!(false));
    Value::Object(a)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    /// Send the activity now.
    Send,
    /// Send it after this long, unless something newer comes first.
    Defer(Duration),
    /// Nothing is playing: clear the activity.
    Clear,
    Skip,
}

#[derive(Clone, Debug)]
struct Last {
    video_id: String,
    paused: bool,
    elapsed: f64,
    at: Instant,
}

/// Pear's `updateActivity` timing: send at once on a new song, play/pause or seek, else at most
/// every 15 s (deferring the rest); clear after a pause outlasts the activity timeout.
#[derive(Debug, Default)]
pub struct Throttle {
    last: Option<Last>,
    last_progress: Option<Instant>,
    last_time_update: Option<Instant>,
    /// When the paused-activity timeout fires.
    pub clear_at: Option<Instant>,
    /// When a deferred update is due.
    pub deferred_at: Option<Instant>,
}

impl Throttle {
    /// Pear's debounce of `TimeChanged` callbacks: does this heartbeat reach `update`?
    pub fn heartbeat_due(&mut self, now: Instant) -> bool {
        if self.last_time_update.is_none_or(|t| now.duration_since(t) > TIME_UPDATE_DEBOUNCE) {
            self.last_time_update = Some(now);
            true
        } else {
            false
        }
    }

    /// A non-heartbeat event (track, status, seek) is about to reach `update`.
    pub fn mark_event(&mut self, now: Instant) {
        self.last_time_update = Some(now);
    }

    pub fn update(&mut self, info: Option<&NowPlaying>, seeked: bool, cfg: &Config, now: Instant) -> Decision {
        self.clear_at = None;
        let Some(info) = info else {
            if self.last.is_some() {
                self.reset();
                return Decision::Clear;
            }
            return Decision::Skip;
        };
        let changed = match &self.last {
            None => false,
            Some(l) => {
                let song = l.video_id != info.video_id;
                // Pear's `isSeek` (> 2 s off), against where the last sample says we should be.
                let expected = if l.paused { l.elapsed } else { l.elapsed + now.duration_since(l.at).as_secs_f64() };
                song || l.paused != info.paused || seeked || (info.elapsed - expected).abs() > 2.0
            }
        };
        let since = self.last_progress.map(|t| now.duration_since(t));
        let d = if changed || since.is_none_or(|s| s > PROGRESS_THROTTLE) {
            self.deferred_at = None;
            self.last_progress = Some(now);
            self.arm_timeout(info.paused, cfg, now);
            Decision::Send
        } else {
            let wait = PROGRESS_THROTTLE - since.unwrap_or_default();
            self.deferred_at = Some(now + wait);
            Decision::Defer(wait)
        };
        self.last = Some(Last { video_id: info.video_id.clone(), paused: info.paused, elapsed: info.elapsed, at: now });
        d
    }

    /// The deferred update is due: send if it's still the same song and play state.
    pub fn deferred_due(&mut self, info: Option<&NowPlaying>, cfg: &Config, now: Instant) -> bool {
        self.deferred_at = None;
        let (Some(info), Some(l)) = (info, self.last.as_mut()) else { return false };
        if l.video_id != info.video_id || l.paused != info.paused {
            return false;
        }
        l.elapsed = info.elapsed;
        l.at = now;
        self.last_progress = Some(now);
        self.arm_timeout(info.paused, cfg, now);
        true
    }

    fn arm_timeout(&mut self, paused: bool, cfg: &Config, now: Instant) {
        self.clear_at = match cfg.activity_timeout {
            Some(t) if paused && !t.is_zero() => Some(now + t),
            _ => None,
        };
    }

    /// Pear's `clearActivity` / `resetInfo`.
    pub fn reset(&mut self) {
        self.last = None;
        self.last_progress = None;
        self.clear_at = None;
        self.deferred_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> NowPlaying {
        NowPlaying {
            video_id: "vid".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            artist_url: Some("https://music.youtube.com/channel/UC1".into()),
            album: Some("Album".into()),
            image: Some("https://lh3.googleusercontent.com/x=w544-h544-l90-rj".into()),
            url: "https://music.youtube.com/watch?v=vid".into(),
            paused: false,
            elapsed: 30.5,
            duration: 200.0,
        }
    }

    #[test]
    fn playing_activity() {
        let a = build_activity(&info(), &Config::default(), 1_700_000_000.0);
        assert_eq!(a["type"], 2);
        assert_eq!(a["status_display_type"], 2);
        assert_eq!(a["details"], "Song");
        assert_eq!(a["state"], "Artist");
        assert_eq!(a["details_url"], "https://music.youtube.com/watch?v=vid");
        assert_eq!(a["state_url"], "https://music.youtube.com/channel/UC1");
        assert_eq!(a["assets"]["large_image"], "https://lh3.googleusercontent.com/x=w544-h544-l90-rj");
        assert_eq!(a["assets"]["large_text"], "Album");
        // Started 30.5 s ago, ends 200 s after that.
        assert_eq!(a["timestamps"]["start"], 1_699_999_969i64);
        assert_eq!(a["timestamps"]["end"], 1_700_000_169i64);
        assert_eq!(a["buttons"][0]["label"], "Play on YouTube Music");
        assert_eq!(a["buttons"][0]["url"], "https://music.youtube.com/watch?v=vid");
        assert_eq!(a["buttons"][1]["label"], "View App On GitHub");
        assert_eq!(a["instance"], false);
    }

    #[test]
    fn paused_activity_has_no_timestamps() {
        let mut i = info();
        i.paused = true;
        let a = build_activity(&i, &Config::default(), 1_700_000_000.0);
        assert!(a.get("timestamps").is_none());
        assert_eq!(a["assets"]["large_text"], "\u{23F8}\u{FE0E}");
    }

    #[test]
    fn hide_duration_and_buttons() {
        let cfg =
            Config { hide_duration_left: true, hide_github_button: true, play_on_button: false, ..Default::default() };
        let a = build_activity(&info(), &cfg, 1_700_000_000.0);
        assert!(a.get("timestamps").is_none());
        assert!(a.get("buttons").is_none());
        let mut i = info();
        i.duration = 0.0;
        assert!(build_activity(&i, &Config::default(), 1e9).get("timestamps").is_none());
    }

    #[test]
    fn text_rules() {
        assert_eq!(sanitize("  ", "undefined"), "undefined");
        assert_eq!(sanitize("a", "x"), "a\u{2800}");
        let long = "x".repeat(200);
        let s = sanitize(&long, "");
        assert_eq!(s.chars().count(), 128);
        assert!(s.ends_with("..."));
        let mut i = info();
        i.title = "가".into();
        let a = build_activity(&i, &Config::default(), 0.0);
        assert_eq!(a["details"], "가\u{3164}");
    }

    #[test]
    fn throttle_sends_on_changes_and_defers_progress() {
        let cfg = Config::default();
        let t0 = Instant::now();
        let mut th = Throttle::default();
        let mut i = info();
        assert_eq!(th.update(Some(&i), false, &cfg, t0), Decision::Send);
        // Same song, 3 s later, position moved 3 s: no change, inside the throttle.
        i.elapsed += 3.0;
        let d = th.update(Some(&i), false, &cfg, t0 + Duration::from_secs(3));
        assert_eq!(d, Decision::Defer(Duration::from_secs(12)));
        assert!(th.deferred_due(Some(&i), &cfg, t0 + Duration::from_secs(15)));
        // Pause: immediate, and arms the clear timeout.
        i.paused = true;
        assert_eq!(th.update(Some(&i), false, &cfg, t0 + Duration::from_secs(16)), Decision::Send);
        assert_eq!(th.clear_at, Some(t0 + Duration::from_secs(16 + 600)));
        // Resume: immediate, disarms it.
        i.paused = false;
        assert_eq!(th.update(Some(&i), false, &cfg, t0 + Duration::from_secs(20)), Decision::Send);
        assert_eq!(th.clear_at, None);
        // A seek (position jumped) is immediate.
        i.elapsed = 150.0;
        assert_eq!(th.update(Some(&i), false, &cfg, t0 + Duration::from_secs(21)), Decision::Send);
        // A Seeked event is immediate even for a small jump.
        assert_eq!(th.update(Some(&i), true, &cfg, t0 + Duration::from_secs(22)), Decision::Send);
        // New song.
        i.video_id = "other".into();
        assert_eq!(th.update(Some(&i), false, &cfg, t0 + Duration::from_secs(23)), Decision::Send);
        // Nothing playing: clear once.
        assert_eq!(th.update(None, false, &cfg, t0 + Duration::from_secs(24)), Decision::Clear);
        assert_eq!(th.update(None, false, &cfg, t0 + Duration::from_secs(25)), Decision::Skip);
    }

    #[test]
    fn deferred_update_dropped_after_song_change() {
        let cfg = Config::default();
        let t0 = Instant::now();
        let mut th = Throttle::default();
        let mut i = info();
        th.update(Some(&i), false, &cfg, t0);
        th.update(Some(&i), false, &cfg, t0 + Duration::from_secs(1));
        i.video_id = "x".into();
        assert!(!th.deferred_due(Some(&i), &cfg, t0 + Duration::from_secs(15)));
    }

    #[test]
    fn timeout_disabled() {
        let cfg = Config { activity_timeout: None, ..Default::default() };
        let mut th = Throttle::default();
        let mut i = info();
        i.paused = true;
        th.update(Some(&i), false, &cfg, Instant::now());
        assert_eq!(th.clear_at, None);
    }

    #[test]
    fn heartbeat_debounce() {
        let t0 = Instant::now();
        let mut th = Throttle::default();
        assert!(th.heartbeat_due(t0));
        assert!(!th.heartbeat_due(t0 + Duration::from_secs(4)));
        assert!(th.heartbeat_due(t0 + Duration::from_millis(5001)));
        th.mark_event(t0 + Duration::from_secs(6));
        assert!(!th.heartbeat_due(t0 + Duration::from_secs(10)));
    }
}
