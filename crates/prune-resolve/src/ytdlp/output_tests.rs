//! Format selection and expiry on captured yt-dlp output, and yt-dlp's error and loudness parsing.

use crate::stream::from_unix_secs;
use crate::ytdlp::json::{apply_loudness, classify_error, parse_errors, parse_info, parse_player_dump};
use crate::*;
use std::time::SystemTime;

const VISIONOS: &str = include_str!("../../tests/fixtures/visionos_LUjGtyYEi90.json");
const TV_AD: &str = include_str!("../../tests/fixtures/tv_samsung_ad_LUjGtyYEi90.json");
const IOS_AAC: &str = include_str!("../../tests/fixtures/ios_producer_aac_only_LUjGtyYEi90.json");

fn info(fixture: &str) -> StreamInfo {
    let v: serde_json::Value = serde_json::from_str(fixture).unwrap();
    parse_info(&v, "test", SystemTime::now()).unwrap()
}

fn pick(info: &StreamInfo, q: Quality, p: CodecPreference) -> u32 {
    select_format(&info.formats, &q, p).unwrap().itag
}

#[test]
fn parses_audio_formats_only() {
    let i = info(VISIONOS);
    assert_eq!(&*i.video_id, "LUjGtyYEi90");
    assert_eq!(i.title.as_deref(), Some("Weird Fishes / Arpeggi"));
    assert_eq!(i.duration, Some(318.0));
    let mut itags: Vec<u32> = i.formats.iter().map(|f| f.itag).collect();
    itags.sort();
    assert_eq!(itags, vec![139, 140, 249, 250, 251], "video formats (18, 134, 137…) are skipped");

    let f251 = i.formats.iter().find(|f| f.itag == 251).unwrap();
    assert_eq!(f251.codec, Codec::Opus);
    assert_eq!(f251.mime, "audio/webm; codecs=\"opus\"");
    assert_eq!(f251.protocol, Protocol::Https);
    assert_eq!(f251.sample_rate, Some(48_000));
    assert_eq!(f251.channels, Some(2));
    assert_eq!(f251.content_length, Some(5_730_310));
    assert_eq!(f251.bitrate, Some(144_067));
    assert_eq!(f251.duration, Some(318.201));
    assert!(f251.headers.iter().any(|(k, v)| k == "User-Agent" && v.starts_with("Mozilla/5.0")));
    let f140 = i.formats.iter().find(|f| f.itag == 140).unwrap();
    assert_eq!(f140.codec, Codec::Aac);
    assert_eq!(f140.mime, "audio/mp4; codecs=\"mp4a.40.2\"");
}

#[test]
fn quality_and_codec_selection() {
    let i = info(VISIONOS);
    use CodecPreference::*;
    assert_eq!(pick(&i, Quality::Best, Opus), 251);
    assert_eq!(pick(&i, Quality::Best, Aac), 140);
    assert_eq!(pick(&i, Quality::High, Opus), 251);
    assert_eq!(pick(&i, Quality::High, Aac), 140);
    assert_eq!(pick(&i, Quality::Low, Opus), 249);
    assert_eq!(pick(&i, Quality::Low, Aac), 139);
    assert_eq!(pick(&i, Quality::Custom(vec![999, 250, 140]), Opus), 250);
    assert_eq!(pick(&i, Quality::Custom(vec![140]), Opus), 140, "custom itags override the codec preference");
    assert_eq!(pick(&i, Quality::Custom(vec![999]), Aac), 140, "unknown custom itags fall back to Best");
}

#[test]
fn falls_back_to_the_other_codec() {
    let i = info(IOS_AAC);
    // ios_producer offers AAC (139, 140) and HLS; asking for Opus still gets AAC over HTTPS.
    assert_eq!(pick(&i, Quality::Best, CodecPreference::Opus), 140);
    assert_eq!(pick(&i, Quality::Low, CodecPreference::Opus), 139);
}

#[test]
fn hls_only_when_nothing_else() {
    let i = info(TV_AD);
    assert!(i.formats.iter().any(|f| f.protocol == Protocol::Hls), "fixture has HLS audio (233/234)");
    let f = select_format(&i.formats, &Quality::Best, CodecPreference::Opus).unwrap();
    assert_eq!((f.itag, f.protocol), (251, Protocol::Https));

    let hls_only: Vec<AudioFormat> = i.formats.iter().filter(|f| f.protocol == Protocol::Hls).cloned().collect();
    let f = select_format(&hls_only, &Quality::Best, CodecPreference::Opus).unwrap();
    assert_eq!(f.protocol, Protocol::Hls);
    assert_eq!(f.itag, 234, "the higher of the two HLS audio streams");
    assert!(parse_expire(&f.url).is_some(), "manifest URLs carry /expire/<unix>/ in the path");
}

#[test]
fn premium_drc_and_dubs() {
    let mut i = info(VISIONOS);
    let base = i.formats.iter().find(|f| f.itag == 251).unwrap().clone();
    // Premium's 256k Opus.
    i.formats.push(AudioFormat { itag: 774, format_id: "774".into(), bitrate: Some(256_000), ..base.clone() });
    // A DRC variant with a higher reported bitrate must not win.
    i.formats.push(AudioFormat {
        itag: 251,
        format_id: "251-drc".into(),
        bitrate: Some(300_000),
        drc: true,
        ..base.clone()
    });
    assert_eq!(pick(&i, Quality::Best, CodecPreference::Opus), 774);
    assert_eq!(pick(&i, Quality::High, CodecPreference::Opus), 251);
    let best = select_format(&i.formats, &Quality::High, CodecPreference::Opus).unwrap();
    assert!(!best.drc);

    // A dubbed track (lower language preference) loses to the original.
    let mut j = info(VISIONOS);
    for f in &mut j.formats {
        f.language_preference = -1;
    }
    let mut dub = j.formats.iter().find(|f| f.itag == 251).unwrap().clone();
    dub.language_preference = -10;
    dub.bitrate = Some(999_000);
    dub.format_id = "251-1".into();
    j.formats.push(dub);
    assert_eq!(select_format(&j.formats, &Quality::Best, CodecPreference::Opus).unwrap().format_id, "251");
}

#[test]
fn expiry_parsing() {
    let i = info(VISIONOS);
    let f = i.formats.iter().find(|f| f.itag == 251).unwrap();
    assert_eq!(f.expires_at, from_unix_secs(1_797_036_641));
    assert_eq!(i.expires_at(), Some(from_unix_secs(1_797_036_641)));

    assert_eq!(
        parse_expire("https://x.googlevideo.com/videoplayback?expire=1797036392&ei=a&itag=251"),
        Some(from_unix_secs(1_797_036_392))
    );
    assert_eq!(parse_expire("https://x/videoplayback?ei=a&expire=1797036392"), Some(from_unix_secs(1_797_036_392)));
    assert_eq!(
        parse_expire(
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/expire/1797036392/ei/x/file/index.m3u8"
        ),
        Some(from_unix_secs(1_797_036_392))
    );
    assert_eq!(parse_expire("https://x/videoplayback?itag=251"), None);
    assert_eq!(parse_expire("https://x/videoplayback?expire=soon"), None);
    // "expired=" isn't "expire=".
    assert_eq!(parse_expire("https://x/videoplayback?expired=1797036392"), None);

    // Missing expire: assume a ~5 h lifetime from now.
    let v = serde_json::json!({"id": "LUjGtyYEi90", "formats": [{"format_id": "251", "vcodec": "none", "acodec": "opus", "protocol": "https", "url": "https://x/videoplayback?itag=251"}]});
    let now = from_unix_secs(1_000_000);
    let i = parse_info(&v, "t", now).unwrap();
    assert_eq!(i.formats[0].expires_at, from_unix_secs(1_000_000 + 5 * 3600));
}

#[test]
fn freshness_margin() {
    let exp = from_unix_secs(10_000);
    assert!(is_fresh(exp, from_unix_secs(10_000 - 61)));
    assert!(!is_fresh(exp, from_unix_secs(10_000 - 60)));
    assert!(!is_fresh(exp, from_unix_secs(10_001)));
}

#[test]
fn ad_gated_available_at() {
    let i = info(TV_AD);
    let f = select_format(&i.formats, &Quality::Best, CodecPreference::Opus).unwrap();
    // Captured at epoch 1797014859, with a 5 s skippable pre-roll ad: the URL is live 5 s later.
    assert_eq!(f.available_at, Some(from_unix_secs(1_797_014_864)));
    assert!(url_param(&f.url, "c") == Some("TVHTML5"));
}

#[test]
fn range_urls() {
    let i = info(VISIONOS);
    let s = to_resolved(&i, select_format(&i.formats, &Quality::Best, CodecPreference::Opus).unwrap());
    assert!(s.range_url(0, 65535).ends_with("&range=0-65535"));
    assert!(s.is_https());
    assert_eq!(s.bitrate, Some(144_067));
    assert_eq!(s.duration, Some(318.201));
    assert_eq!(s.title.as_deref(), Some("Weird Fishes / Arpeggi"));
}

#[test]
fn yt_dlp_errors() {
    let stderr = "WARNING: something\nERROR: [youtube] xxxxxxxxxxx: Video unavailable. This video is private\nERROR: [youtube] LUjGtyYEi90: Sign in to confirm you’re not a bot. Use --cookies-from-browser or --cookies for the authentication.\nERROR: Unable to download webpage: timed out\n";
    let e = parse_errors(stderr);
    assert!(matches!(classify_error(&e["xxxxxxxxxxx"]), ResolveError::Unavailable(_)));
    assert!(matches!(classify_error(&e["LUjGtyYEi90"]), ResolveError::Blocked(_)));
    assert!(matches!(classify_error(&e[""]), ResolveError::Extractor(_)));
    assert!(matches!(
        classify_error("Sign in to confirm your age. This video may be inappropriate"),
        ResolveError::LoginRequired(_)
    ));
    assert!(matches!(
        classify_error("[youtube] x: Requested format is not available. Use --list-formats"),
        ResolveError::NoAudioFormat
    ));
    assert!(matches!(classify_error("The page needs to be reloaded."), ResolveError::Extractor(_)));
    assert!(ResolveError::Unavailable(String::new()).is_permanent());
    assert!(!ResolveError::Blocked(String::new()).is_permanent());
}

#[test]
fn loudness_from_player_dump() {
    let dump = r#"{"responseContext":{},"videoDetails":{"videoId":"LUjGtyYEi90"},
        "playerConfig":{"audioConfig":{"perceptualLoudnessDb":-7.16,"loudnessTargetLkfs":-14}},
        "streamingData":{"adaptiveFormats":[{"itag":251,"loudnessDb":6.84},{"itag":140,"loudnessDb":6.9}]}}"#;
    let d = parse_player_dump(dump).unwrap();
    assert!((d.track_db.unwrap() - 6.84).abs() < 1e-4);
    let mut i = info(VISIONOS);
    apply_loudness(&mut i, &[d]);
    let s = to_resolved(&i, select_format(&i.formats, &Quality::Best, CodecPreference::Aac).unwrap());
    assert_eq!(s.loudness_db, Some(6.9));
    assert!((i.loudness_db.unwrap() - 6.84).abs() < 1e-4);
    // Formats without their own value get the track's.
    assert!((i.formats.iter().find(|f| f.itag == 249).unwrap().loudness_db.unwrap() - 6.84).abs() < 1e-4);
}
