//! Reading captured player responses, and the order the clients are asked in.

use super::player::{CLIENTS, IOS_PRODUCER, ORIGIN, VISIONOS, parse_player_response, player_headers};
use super::{first_working, load_cookies};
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
    parse_player_response(v, ID, &VISIONOS, from_unix_secs(1_797_000_000))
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
    let e = parse_player_response(&v, "dQw4w9WgXcQ", &VISIONOS, SystemTime::now()).unwrap_err();
    assert!(matches!(e, ResolveError::Blocked(_)), "{e:?}");
}

#[test]
fn ios_producer_is_aac_only() {
    let v: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/native_ios_producer_player_LUjGtyYEi90.json")).unwrap();
    let i = parse_player_response(&v, ID, &IOS_PRODUCER, from_unix_secs(1_797_000_000)).unwrap();
    assert_eq!(i.source, "native/ios_producer");
    let mut itags: Vec<u32> = i.formats.iter().map(|f| f.itag).collect();
    itags.sort();
    assert_eq!(itags, [139, 140]);
    let f = select_format(&i.formats, &Quality::Best, CodecPreference::Opus).unwrap();
    assert_eq!(f.itag, 140, "no Opus: the best AAC");
    assert_eq!(f.content_length, Some(5_152_490));
    assert!(f.headers.iter().any(|(k, v)| k == "User-Agent" && v.starts_with("com.google.ios.youtubeproducer/")));
}

#[test]
fn signed_in_headers() {
    let header = "SID=s; __Secure-3PAPISID=abc; SAPISID=abc";
    let cookies = prune_ytm::auth::Cookies::from_header(header).unwrap();
    let h = player_headers(&IOS_PRODUCER, "Cgvisitor", Some(&cookies), 1_700_000_000);
    let get = |k: &str| h.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
    assert_eq!(get("X-YouTube-Client-Name"), Some("92"));
    assert_eq!(get("Cookie"), Some(header));
    assert_eq!(get("Authorization"), cookies.authorization(1_700_000_000, ORIGIN).as_deref());
    assert!(get("Authorization").unwrap().starts_with("SAPISIDHASH 1700000000_"));
    assert_eq!(get("X-Goog-AuthUser"), Some("0"));
    let anon = player_headers(&VISIONOS, "Cgvisitor", None, 1_700_000_000);
    assert!(anon.iter().all(|(k, _)| *k != "Cookie" && *k != "Authorization"));
    assert!(anon.iter().any(|(k, v)| *k == "X-Goog-Visitor-Id" && v == "Cgvisitor"));
}

#[test]
fn cookies_from_either_file() {
    let dir = tempfile::tempdir().unwrap();
    let header = dir.path().join("ytm-cookies.txt");
    std::fs::write(&header, "SAPISID=abc; SID=s\n").unwrap();
    assert_eq!(load_cookies(&header).unwrap().get("SID"), Some("s"));
    let netscape = dir.path().join("cookies.txt");
    std::fs::write(&netscape, "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc\n").unwrap();
    assert_eq!(load_cookies(&netscape).unwrap().sapisid(), Some("abc"));
    std::fs::write(&header, "NOT=signed-in").unwrap();
    assert!(load_cookies(&header).is_none());
    assert!(load_cookies(&dir.path().join("missing")).is_none());
}

/// Runs [`first_working`] with each (client, signed in) attempt answered by `answer`; returns the
/// result and the attempts made.
fn chain(
    cookies: bool,
    answer: impl Fn(&str, bool) -> Result<&'static str, ResolveError>,
) -> (Result<&'static str, ResolveError>, Vec<String>) {
    let tried = std::cell::RefCell::new(Vec::new());
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let r = rt.block_on(first_working(cookies, |client, signed_in| {
        let who = format!("{}{}", client.source, if signed_in { "+cookies" } else { "" });
        tried.borrow_mut().push(who);
        let r = answer(client.source, signed_in);
        async move { r }
    }));
    (r, tried.into_inner())
}

#[test]
fn clients_in_order() {
    assert_eq!(CLIENTS.map(|c| c.source), ["native/visionos", "native/ios_producer"]);
    let bot = || ResolveError::Blocked("Sign in to confirm you're not a bot".into());

    // The first that works wins.
    let (r, tried) = chain(true, |_, _| Ok("ok"));
    assert_eq!((r.unwrap(), tried.len()), ("ok", 1));
    let (r, tried) = chain(false, |c, _| if c == "native/visionos" { Err(bot()) } else { Ok("aac") });
    assert_eq!(r.unwrap(), "aac");
    assert_eq!(tried, ["native/visionos", "native/ios_producer"]);

    // Bot-checked everywhere: signed in when there are cookies, else blocked.
    let (r, tried) = chain(false, |_, _| Err(bot()));
    assert!(matches!(r, Err(ResolveError::Blocked(_))), "{r:?}");
    assert_eq!(tried.len(), 2);
    let (r, tried) = chain(true, |_, signed_in| if signed_in { Ok("signed in") } else { Err(bot()) });
    assert_eq!(r.unwrap(), "signed in");
    assert_eq!(tried, ["native/visionos", "native/ios_producer", "native/visionos+cookies"]);
    let (r, tried) = chain(true, |_, _| Err(bot()));
    assert!(matches!(r, Err(ResolveError::Blocked(_))), "{r:?}");
    assert_eq!(tried.len(), 4);
    // Blocked wins over the other client's failure.
    let (r, _) =
        chain(false, |c, _| if c == "native/visionos" { Err(bot()) } else { Err(ResolveError::Rejected(403)) });
    assert!(matches!(r, Err(ResolveError::Blocked(_))), "{r:?}");

    // The video itself: no other client.
    let (r, tried) = chain(true, |_, _| Err(ResolveError::Unavailable("Video unavailable".into())));
    assert!(matches!(r, Err(ResolveError::Unavailable(_))));
    assert_eq!(tried.len(), 1);
    // An age gate: straight to signed in, if possible.
    let age = || ResolveError::LoginRequired("Sign in to confirm your age".into());
    let (r, tried) = chain(false, |_, _| Err(age()));
    assert!(matches!(r, Err(ResolveError::LoginRequired(_))));
    assert_eq!(tried.len(), 1);
    let (r, tried) = chain(true, |_, signed_in| if signed_in { Ok("adult") } else { Err(age()) });
    assert_eq!(r.unwrap(), "adult");
    assert_eq!(tried, ["native/visionos", "native/visionos+cookies"]);

    // Other failures move on, without signing in.
    let (r, tried) = chain(true, |_, _| Err(ResolveError::Rejected(403)));
    assert!(matches!(r, Err(ResolveError::Rejected(403))));
    assert_eq!(tried.len(), 2);
}
