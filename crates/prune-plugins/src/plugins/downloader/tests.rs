//! End-to-end tests: a local HTTP server stands in for googlevideo.

use super::*;
use crate::api::Plugin;
use crate::plugins::util::testing::{MockHost, cx as test_cx};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::prelude::Accessor;
use prune_core::{AlbumRef, ArtistRef, Hub, PositionClock, Thumbnail};
use std::collections::HashMap;
use std::time::Duration;

const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xFF, 0xD9];

struct Served {
    file: Vec<u8>,
    /// (`range` query parameter, whether a Range header was sent)
    log: Mutex<Vec<(Option<String>, bool)>>,
}

async fn videoplayback(
    State(s): State<Arc<Served>>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> axum::response::Response {
    let has_header = headers.contains_key("range");
    s.log.lock().push((q.get("range").cloned(), has_header));
    if has_header {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((a, b)) = q.get("range").and_then(|r| r.split_once('-')) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
    let end = (b + 1).min(s.file.len());
    let body = if a < end { s.file[a..end].to_vec() } else { Vec::new() };
    (StatusCode::OK, body).into_response()
}

async fn serve(file: Vec<u8>) -> (String, Arc<Served>) {
    let state = Arc::new(Served { file, log: Mutex::new(Vec::new()) });
    let app = axum::Router::new()
        .route("/videoplayback", get(videoplayback))
        .route("/cover.jpg", get(|| async { JPEG.to_vec() }))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

/// A WebM with `n` 20 ms Opus packets across clusters of 50.
fn synthetic_webm(n: usize) -> Vec<u8> {
    use webm::build::*;
    let head = ogg::opus_head(2, 48000, 312);
    let packets: Vec<Vec<u8>> = (0..n).map(|i| vec![31 << 3, i as u8, 0xAA, 0x55, (i * 7) as u8]).collect();
    let clusters: Vec<Vec<Vec<u8>>> = packets
        .chunks(50)
        .map(|c| c.iter().enumerate().map(|(i, p)| simple_block(1, i as i16 * 20, &[p], 0)).collect())
        .collect();
    webm(&head, &clusters, false)
}

fn track(id: &str, title: &str, base: &str) -> Track {
    let mut t = Track::new(id, title);
    t.artists = vec![ArtistRef { id: None, name: "Some Artist".into() }];
    t.album = Some(AlbumRef { id: "MPREb_1".into(), name: "The Album".into() });
    t.thumbnails = vec![Thumbnail { url: format!("{base}/cover.jpg"), width: 544, height: 544 }];
    t
}

fn host_for(base: &str, len: usize) -> Arc<MockHost> {
    let host = MockHost::new();
    let base = base.to_owned();
    *host.stream_fn.lock() = Some(Arc::new(move |id: &str| {
        Ok((
            format!("{base}/videoplayback?id={id}&itag=251&clen={len}"),
            vec![("User-Agent".into(), "test".into())],
            "audio/webm; codecs=\"opus\"".into(),
        ))
    }));
    host
}

#[tokio::test]
async fn chunked_with_range_query_never_a_header() {
    let file: Vec<u8> = (0..2500u32).map(|i| i as u8).collect();
    let (base, served) = serve(file.clone()).await;
    let http = reqwest::Client::new();
    // With clen: exactly three requests.
    let url = format!("{base}/videoplayback?clen=2500");
    let got = fetch::fetch_all(&http, &url, &[("Range".into(), "bytes=0-".into())], 1000, &|_, _| {}).await.unwrap();
    assert_eq!(got, file);
    let log = served.log.lock().clone();
    assert_eq!(
        log,
        vec![(Some("0-999".into()), false), (Some("1000-1999".into()), false), (Some("2000-2499".into()), false)]
    );
    // Without clen: until a short chunk.
    served.log.lock().clear();
    let got = fetch::fetch_all(&http, &format!("{base}/videoplayback"), &[], 1000, &|_, _| {}).await.unwrap();
    assert_eq!(got, file);
    assert_eq!(served.log.lock().len(), 3);
}

#[tokio::test]
async fn downloads_remuxes_and_tags_opus() {
    let file = synthetic_webm(120);
    let (base, served) = serve(file.clone()).await;
    let host = host_for(&base, file.len());
    let dir = host.dir.join("dl");
    let opts =
        DownloadOptions { folder: dir.clone(), preset: Preset::Opus, skip_existing: false, track_number: Some(3) };
    let t = track("vid00000001", "Song (Official Video)", &base);
    let progress = Mutex::new(Vec::new());
    let path = download_track(&reqwest::Client::new(), &*host, &t, &opts, &|f| progress.lock().push(f)).await.unwrap();
    assert_eq!(path, dir.join("Some Artist - Song.opus"));
    assert!(served.log.lock().iter().all(|(r, h)| r.is_some() && !h));
    assert_eq!(progress.lock().last(), Some(&1.0));
    assert!(!dir.join("Some Artist - Song.part.opus").exists());

    let bytes = std::fs::read(&path).unwrap();
    let pages = ogg::parse_pages(&bytes).unwrap();
    assert!(pages.iter().all(|p| p.crc_ok), "every page's CRC checks out");
    assert_eq!(pages.last().unwrap().granule, 120 * 960);

    let tagged = lofty::read_from_path(&path).unwrap();
    assert_eq!(tagged.file_type(), lofty::file::FileType::Opus);
    let props = tagged.properties();
    assert_eq!(props.channels(), Some(2));
    let ms = props.duration().as_millis() as i64;
    assert!((ms - (120 * 20 - 312 / 48)).abs() < 20, "duration {ms} ms");
    let tag = tagged.primary_tag().unwrap();
    assert_eq!(tag.title().as_deref(), Some("Song"));
    assert_eq!(tag.artist().as_deref(), Some("Some Artist"));
    assert_eq!(tag.album().as_deref(), Some("The Album"));
    assert_eq!(tag.track(), Some(3));
    assert_eq!(tag.pictures().len(), 1);
    assert_eq!(tag.pictures()[0].data(), JPEG);

    // skip_existing: no new requests.
    let before = served.log.lock().len();
    let opts2 = DownloadOptions { skip_existing: true, ..opts };
    assert_eq!(download_track(&reqwest::Client::new(), &*host, &t, &opts2, &|_| {}).await.unwrap(), path);
    assert_eq!(served.log.lock().len(), before);
}

#[tokio::test]
async fn source_preset_keeps_webm() {
    let file = synthetic_webm(10);
    let (base, _served) = serve(file.clone()).await;
    let host = host_for(&base, file.len());
    let opts = DownloadOptions { folder: host.dir.join("src"), preset: Preset::Source, ..Default::default() };
    let p = download_track(&reqwest::Client::new(), &*host, &track("vid00000002", "Raw", &base), &opts, &|_| {})
        .await
        .unwrap();
    assert_eq!(p.extension().unwrap(), "webm");
    assert_eq!(std::fs::read(p).unwrap(), file);
}

#[tokio::test]
async fn album_download_numbers_tracks_and_guards_the_folder() {
    let file = synthetic_webm(20);
    let (base, _served) = serve(file.clone()).await;
    let host = host_for(&base, file.len());
    let opts = DownloadOptions { folder: host.dir.join("albums"), ..Default::default() };
    let tracks = vec![track("vid0000000a", "One", &base), track("vid0000000b", "Two", &base)];
    let http = reqwest::Client::new();
    let r = download_tracks(&http, &*host, &tracks, "Best Of: Vol/1", true, &opts, &|_, _, _| {}).await.unwrap();
    assert_eq!(r.folder, opts.folder.join("Best Of Vol 1"));
    assert_eq!(r.files.len(), 2);
    assert!(r.failed.is_empty());
    let t2 = lofty::read_from_path(&r.files[1]).unwrap();
    assert_eq!(t2.primary_tag().unwrap().track(), Some(2));
    // Pear: an existing playlist folder is an error unless skipping existing files.
    assert!(download_tracks(&http, &*host, &tracks, "Best Of: Vol/1", true, &opts, &|_, _, _| {}).await.is_err());
    let skip = DownloadOptions { skip_existing: true, ..opts.clone() };
    assert_eq!(
        download_tracks(&http, &*host, &tracks, "Best Of: Vol/1", true, &skip, &|_, _, _| {})
            .await
            .unwrap()
            .files
            .len(),
        2
    );
    // A one-song playlist goes straight into the download folder.
    let one = download_tracks(&http, &*host, &tracks[..1], "Single", false, &opts, &|_, _, _| {}).await.unwrap();
    assert_eq!(one.files, vec![opts.folder.join("Some Artist - One.opus")]);
}

#[tokio::test]
async fn failures_are_reported() {
    let host = MockHost::new();
    let opts = DownloadOptions { folder: host.dir.join("x"), ..Default::default() };
    assert!(download_track(&reqwest::Client::new(), &*host, &Track::new("v", "t"), &opts, &|_| {}).await.is_err());
}

#[tokio::test]
async fn plugin_downloads_on_finish_and_current_track() {
    let file = synthetic_webm(20);
    let (base, _served) = serve(file.clone()).await;
    let host = host_for(&base, file.len());
    let hub = Hub::new();
    let mut p = Downloader::default();
    let cx = test_cx(&hub, host.clone(), ID, p.settings());
    let dir = host.dir.join("finish");
    cx.settings.set("downloadFolder", Value::String(dir.to_string_lossy().into()));
    cx.settings.set("downloadOnFinish", Value::Bool(true));
    p.start(cx.clone()).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut a = track("vid0000000c", "Heard", &base);
    a.duration = Some(200.0);
    let mut b = track("vid0000000d", "Skipped", &base);
    b.duration = Some(200.0);
    let c = track("vid0000000e", "Next", &base);
    hub.publish(PlayerEvent::TrackChanged(Some(Arc::new(a))));
    hub.publish(PlayerEvent::Tick(PositionClock::new(185.0, 1.0)));
    hub.publish(PlayerEvent::TrackChanged(Some(Arc::new(b))));
    hub.publish(PlayerEvent::Tick(PositionClock::new(30.0, 1.0)));
    hub.publish(PlayerEvent::TrackChanged(Some(Arc::new(c.clone()))));
    let heard = dir.join("Some Artist - Heard.opus");
    for _ in 0..100 {
        if heard.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(heard.exists());
    assert!(!dir.join("Some Artist - Skipped.opus").exists());

    hub.update(|s| s.track = Some(Arc::new(c)));
    p.action("downloadCurrent", &cx);
    let next = dir.join("Some Artist - Next.opus");
    for _ in 0..100 {
        if next.exists() && cx.settings.str("status").starts_with("Saved") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(next.exists());
    assert!(cx.settings.str("status").starts_with("Saved"), "{}", cx.settings.str("status"));
    assert!(host.toasts.lock().iter().any(|t| t.contains("Next")));
    p.stop();
}

#[test]
fn pure_rules() {
    assert!(should_download_on_finish("seconds", 20.0, 10.0, 200.0, 185.0));
    assert!(!should_download_on_finish("seconds", 20.0, 10.0, 200.0, 170.0));
    assert!(should_download_on_finish("percent", 20.0, 10.0, 200.0, 25.0));
    assert!(!should_download_on_finish("percent", 20.0, 50.0, 200.0, 25.0));
    assert!(!should_download_on_finish("seconds", 20.0, 10.0, 0.0, 0.0));
    assert_eq!(extension_for("audio/webm; codecs=\"opus\"", Preset::Opus), "opus");
    assert_eq!(extension_for("opus", Preset::Source), "webm");
    assert_eq!(extension_for("audio/mp4; codecs=\"mp4a.40.2\"", Preset::Opus), "m4a");
    assert_eq!(expand_folder(""), DownloadOptions::default_folder());
    assert!(DownloadOptions::default_folder().ends_with("Music/Prune"));
    assert_eq!(expand_folder("/tmp/x"), PathBuf::from("/tmp/x"));
    if let Some(h) = home_dir() {
        assert_eq!(expand_folder("~/Songs"), h.join("Songs"));
    }
    let m4a = b"\0\0\0\x20ftypM4A \0\0\0\0".to_vec();
    assert_eq!(convert(m4a.clone(), Preset::Opus, "v", "Prune").unwrap(), (m4a, "m4a", true));
    assert!(convert(b"garbage!".to_vec(), Preset::Opus, "v", "Prune").is_err());
}
