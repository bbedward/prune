//! Parsing yt-dlp's `-j` output, its error lines and the player responses it dumps.

use crate::select::{parse_expire, percent_decode, url_param};
use crate::stream::{AudioFormat, Codec, Protocol, ResolveError, StreamInfo, from_unix_secs};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// googlevideo URLs last about 6 h; used only if a URL carries no `expire`.
const DEFAULT_LIFETIME: Duration = Duration::from_secs(5 * 3600);

/// One video's `-j` JSON → its audio-only formats. `now` stands in for URLs without `expire=`.
pub fn parse_info(v: &Value, source: &str, now: SystemTime) -> Result<StreamInfo, ResolveError> {
    let id = v.get("id").and_then(Value::as_str).ok_or_else(|| ResolveError::Extractor("JSON without an id".into()))?;
    let title = str_field(v, "title").or_else(|| str_field(v, "track")).map(str::to_owned);
    let duration = v.get("duration").and_then(Value::as_f64).filter(|d| *d > 0.0);
    let formats = v
        .get("formats")
        .and_then(Value::as_array)
        .map(|fs| fs.iter().filter_map(|f| parse_format(f, now)).collect())
        .unwrap_or_default();
    Ok(StreamInfo { video_id: Arc::from(id), title, duration, loudness_db: None, formats, source: source.to_owned() })
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn parse_format(f: &Value, now: SystemTime) -> Option<AudioFormat> {
    let vcodec = str_field(f, "vcodec");
    let acodec = str_field(f, "acodec");
    // Audio only: no video, and audio that isn't explicitly absent (HLS audio has acodec null).
    if vcodec != Some("none") || acodec == Some("none") {
        return None;
    }
    if f.get("has_drm").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let url = str_field(f, "url")?.to_owned();
    let format_id = str_field(f, "format_id").unwrap_or("").to_owned();
    let protocol = match str_field(f, "protocol").unwrap_or("https") {
        "https" | "http" => Protocol::Https,
        p if p.starts_with("m3u8") => Protocol::Hls,
        _ => Protocol::Other,
    };
    let itag = url_param(&url, "itag")
        .and_then(|s| s.parse().ok())
        .or_else(|| format_id.split(|c: char| !c.is_ascii_digit()).next().and_then(|s| s.parse().ok()))?;
    let codec = match acodec {
        Some(a) => Codec::from_codec_string(a),
        None => Codec::Other("unknown".into()),
    };
    let ext = str_field(f, "ext").unwrap_or("");
    let base_mime = url_param(&url, "mime").map(percent_decode).unwrap_or_else(|| {
        match ext {
            "webm" | "weba" => "audio/webm",
            "m4a" | "mp4" => "audio/mp4",
            _ if protocol == Protocol::Hls => "application/vnd.apple.mpegurl",
            _ => "application/octet-stream",
        }
        .to_owned()
    });
    let mime = match acodec {
        Some(a) => format!("{base_mime}; codecs=\"{a}\""),
        None => base_mime,
    };
    let kbps = f
        .get("abr")
        .and_then(Value::as_f64)
        .filter(|b| *b > 0.0)
        .or_else(|| f.get("tbr").and_then(Value::as_f64).filter(|b| *b > 0.0));
    let content_length =
        f.get("filesize").and_then(Value::as_u64).or_else(|| url_param(&url, "clen").and_then(|s| s.parse().ok()));
    let duration = url_param(&url, "dur").and_then(|s| s.parse::<f64>().ok()).filter(|d| *d > 0.0);
    let expires_at = parse_expire(&url).unwrap_or(now + DEFAULT_LIFETIME);
    let available_at = f.get("available_at").and_then(Value::as_u64).map(from_unix_secs);
    let mut headers: Vec<(String, String)> = f
        .get("http_headers")
        .and_then(Value::as_object)
        .map(|h| h.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect())
        .unwrap_or_default();
    headers.sort();
    let note = str_field(f, "format_note").unwrap_or("");
    let drc = format_id.contains("drc") || note.contains("DRC");
    Some(AudioFormat {
        itag,
        format_id,
        url,
        protocol,
        mime,
        codec,
        bitrate: kbps.map(|k| (k * 1000.0).round() as u32),
        sample_rate: f.get("asr").and_then(Value::as_u64).map(|v| v as u32),
        channels: f.get("audio_channels").and_then(Value::as_u64).map(|v| v as u32),
        content_length,
        duration,
        expires_at,
        available_at,
        headers,
        loudness_db: None,
        drc,
        language_preference: f.get("language_preference").and_then(Value::as_i64).unwrap_or(-1) as i32,
    })
}

/// `ERROR: [youtube] <id>: <message>` lines from stderr, by video id. Errors without an id go
/// under `""`.
pub fn parse_errors(stderr: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in stderr.lines() {
        let Some(rest) = line.strip_prefix("ERROR: ") else { continue };
        let (id, msg) = match rest.strip_prefix('[').and_then(|r| r.split_once("] ")) {
            Some((_, r)) => match r.split_once(": ") {
                Some((id, msg)) if is_video_id(id) => (id.to_owned(), msg),
                _ => (String::new(), r),
            },
            None => (String::new(), rest),
        };
        out.entry(id).or_insert_with(|| msg.trim().to_owned());
    }
    out
}

/// Sorts a yt-dlp error message into the error kinds the resolver acts on.
pub fn classify_error(msg: &str) -> ResolveError {
    let l = msg.to_lowercase();
    let has = |s: &str| l.contains(s);
    if has("not a bot") || has("confirm you") && has("bot") {
        ResolveError::Blocked(msg.to_owned())
    } else if has("confirm your age")
        || has("age-restricted")
        || has("age restricted")
        || has("members-only")
        || has("join this channel")
        || has("channel's members")
        || has("requires payment")
        || has("premium members")
    {
        ResolveError::LoginRequired(msg.to_owned())
    } else if has("video unavailable")
        || has("video is unavailable")
        || has("private video")
        || has("video is private")
        || has("has been removed")
        || has("no longer available")
        || has("not available in your country")
        || has("not made this video available")
        || has("does not exist")
        || has("premieres in")
        || has("live event will begin")
        || has("copyright")
        || has("terminated")
    {
        ResolveError::Unavailable(msg.to_owned())
    } else if has("requested format is not available") || has("no video formats found") {
        ResolveError::NoAudioFormat
    } else {
        ResolveError::Extractor(msg.to_owned())
    }
}

pub fn is_video_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Loudness from a player API response that yt-dlp wrote with `--write-pages`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerLoudness {
    pub video_id: String,
    /// The whole track, relative to the -14 LKFS target.
    pub track_db: Option<f32>,
    pub per_itag: HashMap<u32, f32>,
}

pub fn parse_player_dump(text: &str) -> Option<PlayerLoudness> {
    let v: Value = serde_json::from_str(text.trim_start_matches(")]}'").trim_start()).ok()?;
    let video_id = v.pointer("/videoDetails/videoId")?.as_str()?.to_owned();
    let ac = v.pointer("/playerConfig/audioConfig");
    let f32_at = |v: Option<&Value>, k: &str| v.and_then(|v| v.get(k)).and_then(Value::as_f64).map(|x| x as f32);
    let track_db = f32_at(ac, "loudnessDb").or_else(|| {
        let perceptual = f32_at(ac, "perceptualLoudnessDb")?;
        let target = f32_at(ac, "loudnessTargetLkfs").unwrap_or(-14.0);
        Some(perceptual - target)
    });
    let mut per_itag = HashMap::new();
    for key in ["/streamingData/adaptiveFormats", "/streamingData/formats"] {
        for f in v.pointer(key).and_then(Value::as_array).into_iter().flatten() {
            if let (Some(itag), Some(db)) =
                (f.get("itag").and_then(Value::as_u64), f.get("loudnessDb").and_then(Value::as_f64))
            {
                per_itag.entry(itag as u32).or_insert(db as f32);
            }
        }
    }
    Some(PlayerLoudness { video_id, track_db, per_itag })
}

/// Fills in loudness from the dumped player responses.
pub fn apply_loudness(info: &mut StreamInfo, dumps: &[PlayerLoudness]) {
    for d in dumps.iter().filter(|d| *d.video_id == *info.video_id) {
        if info.loudness_db.is_none() {
            info.loudness_db = d.track_db;
        }
        for f in &mut info.formats {
            if f.loudness_db.is_none() {
                f.loudness_db = d.per_itag.get(&f.itag).copied().or(d.track_db);
            }
        }
    }
}
