//! The `/youtubei/v1/player` request of the InnerTube clients that need no player JS and no PO
//! token, and reading its response.

use crate::select::{parse_expire, url_param};
use crate::stream::{AudioFormat, Codec, Protocol, ResolveError, StreamInfo, classify_error};
use prune_ytm::auth::Cookies;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// One of yt-dlp's `INNERTUBE_CLIENTS` (yt_dlp/extractor/youtube/_base.py).
#[derive(Debug, PartialEq, Eq)]
pub struct Client {
    /// `StreamInfo::source` of what it extracts.
    pub source: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    /// `INNERTUBE_CONTEXT_CLIENT_NAME`, sent as `X-YouTube-Client-Name`.
    pub id: &'static str,
    pub user_agent: &'static str,
    pub device_make: &'static str,
    pub device_model: &'static str,
    pub os_name: &'static str,
    pub os_version: &'static str,
}

/// Every format, Opus and AAC. Not for "made for kids" videos.
pub const VISIONOS: Client = Client {
    source: "native/visionos",
    name: "VISIONOS",
    version: "1.02",
    id: "101",
    user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
    device_make: "Apple",
    device_model: "RealityDevice17,1",
    os_name: "visionOS",
    os_version: "26.5.23O471",
};

/// AAC only (139, 140).
pub const IOS_PRODUCER: Client = Client {
    source: "native/ios_producer",
    name: "IOS_PRODUCER",
    version: "0.147.945",
    id: "92",
    user_agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
    device_make: "Apple",
    device_model: "iPhone16,2",
    os_name: "iPhone",
    os_version: "18.3.2.22D82",
};

/// The clients the native backend asks, in order. yt-dlp's others don't work without the player
/// JS or a PO token: `android_vr`'s URLs answer 403, `ios` and `android` give no URLs (SABR only),
/// the `tv` and web clients need the player's signature timestamp.
pub const CLIENTS: [&Client; 2] = [&VISIONOS, &IOS_PRODUCER];

pub const PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
pub const ORIGIN: &str = "https://www.youtube.com";

/// googlevideo URLs last about 6 h; used only if neither the URL nor the response says.
const DEFAULT_LIFETIME: Duration = Duration::from_secs(5 * 3600);

/// The request body yt-dlp sends for `client` (`_extract_player_response`), without the
/// signature timestamp: these clients need no player JS.
pub fn player_body(client: &Client, video_id: &str) -> Value {
    json!({
        "context": {
            "client": {
                "clientName": client.name,
                "clientVersion": client.version,
                "deviceMake": client.device_make,
                "deviceModel": client.device_model,
                "userAgent": client.user_agent,
                "osName": client.os_name,
                "osVersion": client.os_version,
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

/// The headers of the player request (yt-dlp's `generate_api_headers`). Signed in, they carry
/// the cookies and their `SAPISIDHASH` for `unix_time`.
pub fn player_headers(
    client: &Client,
    visitor: &str,
    cookies: Option<&Cookies>,
    unix_time: u64,
) -> Vec<(&'static str, String)> {
    let mut h = vec![
        ("X-YouTube-Client-Name", client.id.to_owned()),
        ("X-YouTube-Client-Version", client.version.to_owned()),
        ("Origin", ORIGIN.to_owned()),
        ("X-Goog-Visitor-Id", visitor.to_owned()),
        ("User-Agent", client.user_agent.to_owned()),
    ];
    let Some(c) = cookies else { return h };
    let Some(auth) = c.authorization(unix_time, ORIGIN) else { return h };
    h.extend([
        ("Cookie", c.header()),
        ("Authorization", auth),
        ("X-Goog-AuthUser", "0".to_owned()),
        ("X-Origin", ORIGIN.to_owned()),
    ]);
    h
}

/// `client`'s player response → every audio format it offers with a URL we can play as is.
/// `now` stands in for URLs without `expire=`.
pub fn parse_player_response(
    v: &Value,
    video_id: &str,
    client: &Client,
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
        match parse_format(f, now + lifetime, track_db, client.user_agent) {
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
        source: client.source.to_owned(),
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

fn parse_format(f: &Value, default_expiry: SystemTime, track_db: Option<f32>, user_agent: &str) -> Parsed {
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
        headers: vec![("User-Agent".into(), user_agent.into())],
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
