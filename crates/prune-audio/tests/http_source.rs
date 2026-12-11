//! The HTTP range reader against a local server that speaks googlevideo's `range=` parameter.

mod support;

use prune_audio::StreamSource;
use prune_audio::source::{Source, SourceError, SourceOptions, SourceStatus, with_range};
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use support::Server;

fn test_data(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(31) ^ (i >> 8)) as u8)
        .collect()
}

fn opts(chunk: u64) -> SourceOptions {
    let mut o = SourceOptions::new("prune-test");
    o.chunk_size = chunk;
    o
}

#[test]
fn reads_everything_in_range_chunks() {
    let data = test_data(3_500_000);
    let server = Server::start(data.clone());
    let mut src = StreamSource::new(server.url("a.webm"));
    src.content_length = Some(data.len() as u64);
    let source = Source::open(&src, opts(1 << 20));
    let mut out = Vec::new();
    source.reader().read_to_end(&mut out).unwrap();
    assert_eq!(out.len(), data.len());
    assert!(out == data);

    let reqs = server.requests();
    assert!(
        reqs.iter().all(|r| !r.had_range_header),
        "never a Range header"
    );
    assert!(
        reqs.iter()
            .all(|r| r.range.is_some_and(|(a, b)| b - a < 1 << 20)),
        "{reqs:?}"
    );
    assert_eq!(reqs.len(), 4, "3.5 MB in 1 MiB chunks");
    // The query keeps its other parameters.
    assert!(
        reqs[0].path.contains("itag=251&range=0-1048575"),
        "{}",
        reqs[0].path
    );
}

#[test]
fn length_from_clen_or_short_read() {
    let data = test_data(300_000);
    let server = Server::start(data.clone());
    // No length at all: learned when a chunk comes back short.
    let source = Source::open(&StreamSource::new(server.url("b.webm")), opts(128 * 1024));
    let mut out = Vec::new();
    source.reader().read_to_end(&mut out).unwrap();
    assert!(out == data);
    assert_eq!(source.progress().total, Some(300_000));
    // `clen=` in the URL.
    let source = Source::open(
        &StreamSource::new(format!("{}&clen=300000", server.url("c.webm"))),
        opts(128 * 1024),
    );
    assert_eq!(source.reader().byte_len(), Some(300_000));
}

#[test]
fn seeking_far_ahead_restarts_the_download_there() {
    let data = test_data(8_000_000);
    let server = Server::start(data.clone());
    // ~2 MB/s, so a sequential download wouldn't reach the end for 4 s.
    server
        .throttle
        .store(2_000_000, std::sync::atomic::Ordering::Relaxed);
    let mut src = StreamSource::new(server.url("d.webm"));
    src.content_length = Some(data.len() as u64);
    let source = Source::open(&src, opts(1 << 20));
    let mut r = source.reader();
    let mut head = [0u8; 1000];
    r.read_exact(&mut head).unwrap();
    assert_eq!(&head[..], &data[..1000]);

    let t = Instant::now();
    r.seek(SeekFrom::Start(7_000_000)).unwrap();
    let mut buf = vec![0u8; 100_000];
    r.read_exact(&mut buf).unwrap();
    assert!(buf == data[7_000_000..7_100_000]);
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "took {:?}",
        t.elapsed()
    );
    assert!(
        server
            .requests()
            .iter()
            .any(|q| q.range.is_some_and(|(a, _)| a == 7_000_000))
    );

    // Seeking back reads what already arrived; the rest fills in.
    r.seek(SeekFrom::Start(500)).unwrap();
    r.read_exact(&mut head).unwrap();
    assert_eq!(&head[..], &data[500..1500]);
    r.seek(SeekFrom::End(-10)).unwrap();
    let mut tail = Vec::new();
    r.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, &data[data.len() - 10..]);
}

#[test]
fn expired_urls_report_and_resume_with_a_new_url() {
    let data = test_data(2_500_000);
    let server = Server::start(data.clone());
    server
        .forbid_from
        .store(1 << 20, std::sync::atomic::Ordering::Relaxed);
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let mut o = opts(1 << 20);
    let s2 = statuses.clone();
    o.on_status = Some(Arc::new(move |s| s2.lock().unwrap().push(s)));
    let mut src = StreamSource::new(server.url("e.webm"));
    src.content_length = Some(data.len() as u64);
    let source = Source::open(&src, o);

    // The first MiB arrives; then 403 (after retries) is reported as Expired.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !statuses
        .lock()
        .unwrap()
        .iter()
        .any(|s| matches!(s, SourceStatus::Failed(SourceError::Expired(403))))
    {
        assert!(
            Instant::now() < deadline,
            "no Expired status: {:?}",
            statuses.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let p = source.progress();
    assert_eq!(p.downloaded, 1 << 20);

    // A re-resolved URL lets it finish.
    server
        .forbid_from
        .store(usize::MAX, std::sync::atomic::Ordering::Relaxed);
    source.set_url(server.url("e2.webm"), vec![]);
    let mut out = Vec::new();
    source.reader().read_to_end(&mut out).unwrap();
    assert!(out == data);
    assert!(
        server
            .requests()
            .iter()
            .any(|q| q.path.starts_with("/e2.webm"))
    );
}

#[test]
fn forbidden_retries_then_waits_for_a_new_url() {
    let server = Server::start(test_data(1000));
    server
        .forbid
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let source = Source::open(&StreamSource::new(server.url("f.webm")), opts(1 << 20));
    // A 403 on every request: the reader blocks (waiting for a new URL), not errors.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(source.progress().waiting || source.progress().downloaded == 0);
    // 3 retries after the first attempt.
    assert_eq!(server.requests().len(), 4);
    source.close();
}

#[test]
fn range_query_formatting() {
    assert_eq!(
        with_range(
            "https://rr1.googlevideo.com/videoplayback?expire=1&itag=251",
            0,
            1048575
        ),
        "https://rr1.googlevideo.com/videoplayback?expire=1&itag=251&range=0-1048575"
    );
}
