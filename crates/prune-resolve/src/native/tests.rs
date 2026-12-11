//! Reading captured visionos player responses.

use super::SOURCE;
use super::player::parse_player_response;
use crate::stream::from_unix_secs;
use crate::*;
use serde_json::{Value, json};
use std::time::SystemTime;

const PLAYER: &str = include_str!("../../tests/fixtures/native_visionos_player_LUjGtyYEi90.json");
const ID: &str = "LUjGtyYEi90";

fn player() -> Value {
    serde_json::from_str(PLAYER).unwrap()
}

fn parse(v: &Value) -> Result<StreamInfo, ResolveError> {
    parse_player_response(v, ID, SOURCE, from_unix_secs(1_797_000_000))
}

fn adaptive(v: &mut Value, itag: u64) -> &mut Value {
    let formats = v.pointer_mut("/streamingData/adaptiveFormats").unwrap().as_array_mut().unwrap();
    formats.iter_mut().find(|f| f["itag"] == itag).unwrap()
}

#[test]
fn parses_audio_formats() {
    let i = parse(&player()).unwrap();
    assert_eq!(&*i.video_id, ID);
    assert_eq!(i.title.as_deref(), Some("Weird Fishes / Arpeggi"));
    assert_eq!(i.duration, Some(318.0));
    assert_eq!(i.source, "native/visionos");
    // perceptualLoudnessDb -7.16 against the -14 LKFS target.
    assert!((i.loudness_db.unwrap() - 6.84).abs() < 1e-4);
    let mut itags: Vec<u32> = i.formats.iter().map(|f| f.itag).collect();
    itags.sort();
    assert_eq!(itags, [139, 140, 249, 250, 251], "the video format (136) is skipped");

    let f = i.formats.iter().find(|f| f.itag == 251).unwrap();
    assert_eq!(f.format_id, "251");
    assert_eq!(f.mime, "audio/webm; codecs=\"opus\"");
    assert_eq!(f.codec, Codec::Opus);
    assert_eq!(f.protocol, Protocol::Https);
    assert_eq!(f.bitrate, Some(144_067), "averageBitrate");
    assert_eq!(f.sample_rate, Some(48_000));
    assert_eq!(f.channels, Some(2));
    assert_eq!(f.content_length, Some(5_730_310));
    assert_eq!(f.duration, Some(318.201));
    assert_eq!(f.expires_at, from_unix_secs(1_797_040_945));
    assert_eq!(f.available_at, None);
    assert!((f.loudness_db.unwrap() - 6.84).abs() < 1e-4);
    assert!(!f.drc);
    assert!(f.url.starts_with("https://") && f.url.contains("itag=251"));
    assert!(f.headers.iter().any(|(k, v)| k == "User-Agent" && v.contains("AppleWebKit")));

    let f = i.formats.iter().find(|f| f.itag == 139).unwrap();
    assert_eq!(f.codec, Codec::Aac, "mp4a.40.5 (HE-AAC)");
    assert_eq!(f.sample_rate, Some(22_050));

    use CodecPreference::*;
    let pick = |q, p| select_format(&i.formats, &q, p).unwrap().itag;
    assert_eq!(pick(Quality::Best, Opus), 251);
    assert_eq!(pick(Quality::Best, Aac), 140);
    assert_eq!(pick(Quality::Low, Opus), 249);
    assert_eq!(pick(Quality::Low, Aac), 139);
    let s = to_resolved(&i, select_format(&i.formats, &Quality::Best, Opus).unwrap());
    assert!(s.range_url(0, 65_535).ends_with("&range=0-65535"));
}

#[test]
fn ciphered_formats_are_unavailable() {
    let mut v = player();
    let f = adaptive(&mut v, 251);
    let url = f["url"].as_str().unwrap().to_owned();
    f.as_object_mut().unwrap().remove("url");
    f["signatureCipher"] = json!(format!("s=AOq0QJ8w&sp=sig&url={url}"));
    // An `n` challenge needs the player JS too.
    let f = adaptive(&mut v, 250);
    f["url"] = json!(format!("{}&n=abcdEFGH", f["url"].as_str().unwrap()));
    let i = parse(&v).unwrap();
    let mut itags: Vec<u32> = i.formats.iter().map(|f| f.itag).collect();
    itags.sort();
    assert_eq!(itags, [139, 140, 249]);
    assert_eq!(select_format(&i.formats, &Quality::Best, CodecPreference::Opus).unwrap().itag, 249);

    // Nothing playable left: a retryable error, so the resolver falls back to yt-dlp.
    for f in v.pointer_mut("/streamingData/adaptiveFormats").unwrap().as_array_mut().unwrap() {
        if let Some(url) = f.as_object_mut().unwrap().remove("url") {
            f["signatureCipher"] = json!(format!("s=x&sp=sig&url={}", url.as_str().unwrap()));
        }
    }
    let e = parse(&v).unwrap_err();
    assert!(matches!(e, ResolveError::Extractor(_)), "{e:?}");
    assert!(!e.is_permanent());
}

#[test]
fn expiry_without_expire_param() {
    let mut v = player();
    let f = adaptive(&mut v, 251);
    f["url"] = json!("https://x.googlevideo.com/videoplayback?itag=251");
    let i = parse(&v).unwrap();
    let f = i.formats.iter().find(|f| f.itag == 251).unwrap();
    assert_eq!(f.expires_at, from_unix_secs(1_797_000_000 + 21_540), "now + expiresInSeconds");
    assert_eq!(f.content_length, Some(5_730_310), "contentLength, not the URL's clen");
}

#[test]
fn drc_and_audio_tracks() {
    let mut v = player();
    let mut drc = adaptive(&mut v, 251).clone();
    drc["isDrc"] = json!(true);
    drc["averageBitrate"] = json!(300_000);
    let mut dub = adaptive(&mut v, 251).clone();
    dub["audioTrack"] = json!({"displayName": "French", "id": "fr.3", "audioIsDefault": false});
    dub["averageBitrate"] = json!(400_000);
    let original = adaptive(&mut v, 251);
    original["audioTrack"] = json!({"displayName": "English (original)", "id": "en.4", "audioIsDefault": true});
    let formats = v.pointer_mut("/streamingData/adaptiveFormats").unwrap().as_array_mut().unwrap();
    formats.extend([drc, dub]);
    let i = parse(&v).unwrap();
    let ids: Vec<&str> = i.formats.iter().filter(|f| f.itag == 251).map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["251-en.4", "251-drc", "251-fr.3"]);
    let f = select_format(&i.formats, &Quality::Best, CodecPreference::Opus).unwrap();
    assert_eq!(f.format_id, "251-en.4", "the original track, not the DRC variant or the dub");
}

#[test]
fn playability_errors() {
    let status = |status: &str, reason: &str| {
        let v = json!({"playabilityStatus": {"status": status, "reason": reason}});
        parse(&v).unwrap_err()
    };
    let e = status("ERROR", "This video is unavailable");
    assert!(matches!(e, ResolveError::Unavailable(_)) && e.is_permanent(), "{e:?}");
    let e = status("LOGIN_REQUIRED", "Sign in to confirm you\u{2019}re not a bot");
    assert!(matches!(e, ResolveError::Blocked(_)) && !e.is_permanent(), "{e:?}");
    assert!(matches!(status("LOGIN_REQUIRED", "This video is private"), ResolveError::Unavailable(_)));
    assert!(matches!(
        status("LOGIN_REQUIRED", "Sign in to confirm your age. This video may be inappropriate for some users."),
        ResolveError::LoginRequired(_)
    ));
    assert!(matches!(status("LOGIN_REQUIRED", "Please sign in"), ResolveError::LoginRequired(_)));
    assert!(matches!(status("AGE_CHECK_REQUIRED", ""), ResolveError::LoginRequired(_)));
    assert!(matches!(
        status("UNPLAYABLE", "The uploader has not made this video available in your country"),
        ResolveError::Unavailable(_)
    ));
    assert!(matches!(
        status("UNPLAYABLE", "Join this channel to get access to members-only content like this video."),
        ResolveError::LoginRequired(_)
    ));
    // Unknown reasons stay retryable.
    let e = status("UNPLAYABLE", "Something new");
    assert!(matches!(e, ResolveError::Extractor(_)) && !e.is_permanent(), "{e:?}");
    assert!(matches!(parse(&json!({})).unwrap_err(), ResolveError::Extractor(_)));

    // The reason can also sit in the error screen.
    let v = json!({"playabilityStatus": {"status": "ERROR", "errorScreen": {"playerErrorMessageRenderer": {"reason": {"simpleText": "Video unavailable"}}}}});
    assert!(matches!(parse(&v).unwrap_err(), ResolveError::Unavailable(m) if m == "Video unavailable"));
}

#[test]
fn another_videos_player_is_a_block() {
    let v = player();
    let e = parse_player_response(&v, "dQw4w9WgXcQ", SOURCE, SystemTime::now()).unwrap_err();
    assert!(matches!(e, ResolveError::Blocked(_)), "{e:?}");
}
