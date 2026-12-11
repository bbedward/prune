//! The `visionos` client's `/youtubei/v1/player` request, and reading its response.

use crate::select::{parse_expire, url_param};
use crate::stream::{AudioFormat, Codec, Protocol, ResolveError, StreamInfo, classify_error};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

// yt-dlp's `visionos` client (`INNERTUBE_CLIENTS` in yt_dlp/extractor/youtube/_base.py).
pub const CLIENT_NAME: &str = "VISIONOS";
pub const CLIENT_VERSION: &str = "1.02";
/// `INNERTUBE_CONTEXT_CLIENT_NAME`, sent as `X-YouTube-Client-Name`.
pub const CLIENT_ID: &str = "101";
pub const CLIENT_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const DEVICE_MAKE: &str = "Apple";
const DEVICE_MODEL: &str = "RealityDevice17,1";
const OS_NAME: &str = "visionOS";
const OS_VERSION: &str = "26.5.23O471";

pub const PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const ORIGIN: &str = "https://www.youtube.com";

/// googlevideo URLs last about 6 h; used only if neither the URL nor the response says.
const DEFAULT_LIFETIME: Duration = Duration::from_secs(5 * 3600);

/// The request body yt-dlp sends for this client (`_extract_player_response`), without the
/// signature timestamp: visionos needs no player JS.
pub fn player_body(video_id: &str) -> Value {
    json!({
        "context": {
            "client": {
                "clientName": CLIENT_NAME,
                "clientVersion": CLIENT_VERSION,
                "deviceMake": DEVICE_MAKE,
                "deviceModel": DEVICE_MODEL,
                "userAgent": CLIENT_USER_AGENT,
                "osName": OS_NAME,
                "osVersion": OS_VERSION,
                "hl": "en",
                "timeZone": "UTC",
                "utcOffsetMinutes": 0,
            }
        },
        "videoId": video_id,
        "playbackContext": { "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS" } },
        "contentCheckOk": true,
        "racyCheckOk": true,
    })
}

/// The headers of the player request (yt-dlp's `generate_api_headers`).
pub fn player_headers(visitor: &str) -> [(&'static str, &str); 5] {
    [
        ("X-YouTube-Client-Name", CLIENT_ID),
        ("X-YouTube-Client-Version", CLIENT_VERSION),
        ("Origin", ORIGIN),
        ("X-Goog-Visitor-Id", visitor),
        ("User-Agent", CLIENT_USER_AGENT),
    ]
}

/// A player response → every audio format it offers with a URL we can play as is. `now` stands
/// in for URLs without `expire=`.
pub fn parse_player_response(
    v: &Value,
    video_id: &str,
    source: &str,
    now: SystemTime,
) -> Result<StreamInfo, ResolveError> {
    playability(v)?;
    let details = v.get("videoDetails");
    if let Some(got) = details.and_then(|d| d.get("videoId")).and_then(Value::as_str)
        && got != video_id
    {
        // yt-dlp sees this when YouTube blocks an IP: it answers with some other video.
        return Err(ResolveError::Blocked(format!("asked for {video_id}, got the player for {got}")));
    }
    let Some(sd) = v.get("streamingData") else {
        return Err(ResolveError::Extractor("player response without streamingData".into()));
    };
    let lifetime = num(sd.get("expiresInSeconds")).map(Duration::from_secs).unwrap_or(DEFAULT_LIFETIME);
    let track_db = track_loudness(v);

    let mut formats = Vec::new();
    let mut needs_js = 0;
    for f in sd.get("adaptiveFormats").and_then(Value::as_array).into_iter().flatten() {
        match parse_format(f, now + lifetime, track_db) {
            Parsed::Audio(a) => formats.push(*a),
            Parsed::NeedsJs(itag) => {
                tracing::debug!("{video_id}: format {itag} needs the player JS (signatureCipher or n); skipped");
                needs_js += 1;
            }
            Parsed::Skip => {}
        }
    }
    if formats.is_empty() {
        return Err(match needs_js {
            0 => ResolveError::NoAudioFormat,
            n => ResolveError::Extractor(format!("all {n} audio formats need their signature deciphered")),
        });
    }
    let title = details.and_then(|d| d.get("title")).and_then(Value::as_str).filter(|s| !s.is_empty());
    Ok(StreamInfo {
        video_id: Arc::from(video_id),
        title: title.map(str::to_owned),
        duration: num(details.and_then(|d| d.get("lengthSeconds"))).filter(|&s| s > 0).map(|s| s as f64),
        loudness_db: track_db,
        formats,
        source: source.to_owned(),
    })
}

/// `playabilityStatus` → an error unless it is `OK`.
fn playability(v: &Value) -> Result<(), ResolveError> {
    let ps = v.get("playabilityStatus");
    let status = ps.and_then(|p| p.get("status")).and_then(Value::as_str).unwrap_or("");
    if status == "OK" {
        return Ok(());
    }
    let reason = ps
        .and_then(|p| p.get("reason"))
        .and_then(Value::as_str)
        .or_else(|| ps?.pointer("/errorScreen/playerErrorMessageRenderer/reason/simpleText").and_then(Value::as_str))
        .filter(|r| !r.is_empty())
        .unwrap_or(status)
        .to_owned();
    let unknown = |e: &ResolveError| matches!(e, ResolveError::Extractor(_) | ResolveError::NoAudioFormat);
    Err(match status {
        "" => ResolveError::Extractor("player response without playabilityStatus".into()),
        "AGE_CHECK_REQUIRED" | "AGE_VERIFICATION_REQUIRED" | "CONTENT_CHECK_REQUIRED" => {
            ResolveError::LoginRequired(reason)
        }
        // "Sign in to confirm you're not a bot", "This video is private", age gates.
        "LOGIN_REQUIRED" => match classify_error(&reason) {
            e if unknown(&e) => ResolveError::LoginRequired(reason),
            e => e,
        },
        "LIVE_STREAM_OFFLINE" => ResolveError::Unavailable(reason),
        // ERROR ("This video is unavailable"), UNPLAYABLE (region locks, members-only…). Reasons
        // we don't recognise stay retryable, so yt-dlp's other clients get a go.
        _ => match classify_error(&reason) {
            e if unknown(&e) => ResolveError::Extractor(format!("{status}: {reason}")),
            e => e,
        },
    })
}

enum Parsed {
    Audio(Box<AudioFormat>),
    /// Has a `signatureCipher` instead of a `url`, or an `n` challenge: playing it needs the
    /// player JS, which this backend doesn't run.
    NeedsJs(u64),
    Skip,
}

fn parse_format(f: &Value, default_expiry: SystemTime, track_db: Option<f32>) -> Parsed {
    let mime = f.get("mimeType").and_then(Value::as_str).unwrap_or("");
    let Some(itag) = f.get("itag").and_then(Value::as_u64) else { return Parsed::Skip };
    if !mime.starts_with("audio/") || f.get("drmFamilies").is_some_and(|d| d.as_array().is_none_or(|a| !a.is_empty())) {
        return Parsed::Skip;
    }
    let Some(url) = f.get("url").and_then(Value::as_str) else {
        return if f.get("signatureCipher").is_some() { Parsed::NeedsJs(itag) } else { Parsed::Skip };
    };
    if url_param(url, "n").is_some() {
        return Parsed::NeedsJs(itag);
    }
    let codecs = mime.split_once("codecs=").map(|(_, c)| c.trim_matches(|c| c == '"' || c == ' ')).unwrap_or("");
    let codec = match codecs.split(',').next().map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => Codec::from_codec_string(c),
        None => Codec::Other("unknown".into()),
    };
    let audio_track = f.get("audioTrack");
    let drc = f.get("isDrc").and_then(Value::as_bool) == Some(true);
    let track_id = audio_track.and_then(|t| t.get("id")).and_then(Value::as_str);
    let mut format_id = itag.to_string();
    for part in [track_id, drc.then_some("drc")].into_iter().flatten() {
        format_id.push('-');
        format_id.push_str(part);
    }
    let duration = num(f.get("approxDurationMs"))
        .map(|ms| ms as f64 / 1000.0)
        .or_else(|| url_param(url, "dur").and_then(|s| s.parse().ok()))
        .filter(|d| *d > 0.0);
    Parsed::Audio(Box::new(AudioFormat {
        itag: itag as u32,
        format_id,
        url: url.to_owned(),
        protocol: Protocol::Https,
        mime: mime.to_owned(),
        codec,
        bitrate: num(f.get("averageBitrate")).or_else(|| num(f.get("bitrate"))).map(|b| b as u32),
        sample_rate: num(f.get("audioSampleRate")).map(|r| r as u32),
        channels: num(f.get("audioChannels")).map(|c| c as u32),
        content_length: num(f.get("contentLength")).or_else(|| url_param(url, "clen").and_then(|s| s.parse().ok())),
        duration,
        expires_at: parse_expire(url).unwrap_or(default_expiry),
        available_at: None,
        headers: vec![("User-Agent".into(), CLIENT_USER_AGENT.into())],
        loudness_db: f.get("loudnessDb").and_then(Value::as_f64).map(|d| d as f32).or(track_db),
        drc,
        language_preference: language_preference(audio_track),
    }))
}

/// yt-dlp's ranking of audio tracks: the original over the default over dubs, descriptive last.
fn language_preference(track: Option<&Value>) -> i32 {
    let Some(track) = track else { return -1 };
    let name = track.get("displayName").and_then(Value::as_str).unwrap_or("").to_lowercase();
    if name.contains("descriptive") {
        -10
    } else if name.contains("original") {
        10
    } else if track.get("audioIsDefault").and_then(Value::as_bool) == Some(true) {
        5
    } else {
        -1
    }
}

/// The track's loudness relative to the -14 LKFS target, in dB, from `playerConfig.audioConfig`.
pub(crate) fn track_loudness(player: &Value) -> Option<f32> {
    let ac = player.pointer("/playerConfig/audioConfig")?;
    let get = |k: &str| ac.get(k).and_then(Value::as_f64).map(|x| x as f32);
    get("loudnessDb").or_else(|| Some(get("perceptualLoudnessDb")? - get("loudnessTargetLkfs").unwrap_or(-14.0)))
}

/// InnerTube sends 64-bit numbers as strings (`"contentLength": "5730310"`), small ones as numbers.
fn num(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}
