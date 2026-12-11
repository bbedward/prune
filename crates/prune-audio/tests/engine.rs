//! Engine behaviour over Rune's silent (clock-paced) output: the clock, seeks, pause, gapless,
//! crossfade, rate, the processor chain, and streaming over HTTP with URL expiry.
//! Uses the real fixtures `/tmp/ydl.webm` and `/tmp/ydl.m4a`; skipped when missing.

mod support;

use crossbeam_channel::Receiver;
use prune_audio::{
    AudioProcessor, CrossfadeConfig, CrossfadeCurve, Engine, EngineConfig, EngineEvent, ErrorKind,
    OutputMode, StreamSource,
};
use std::time::{Duration, Instant};

const WEBM: &str = "/tmp/ydl.webm";
const M4A: &str = "/tmp/ydl.m4a";

fn fixtures() -> bool {
    let ok = std::path::Path::new(WEBM).exists() && std::path::Path::new(M4A).exists();
    if !ok {
        eprintln!("skipping: fixtures missing");
    }
    ok
}

fn engine() -> (Engine, Receiver<EngineEvent>) {
    let cfg = EngineConfig {
        output: OutputMode::Silent,
        ..Default::default()
    };
    let e = Engine::new(cfg).unwrap();
    let rx = e.events();
    (e, rx)
}

fn wait_for(
    rx: &Receiver<EngineEvent>,
    secs: f64,
    mut pred: impl FnMut(&EngineEvent) -> bool,
) -> Option<EngineEvent> {
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(ev) if pred(&ev) => return Some(ev),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn wait_moving(e: &Engine, secs: f64) {
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    while e.clock().rate == 0.0 {
        assert!(Instant::now() < deadline, "clock never started moving");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn clock_follows_heard_frames() {
    if !fixtures() {
        return;
    }
    let (e, rx) = engine();
    let id = e.load(StreamSource::new(WEBM), 0.0, true);
    assert!(
        wait_for(
            &rx,
            5.0,
            |ev| matches!(ev, EngineEvent::Ready { id: i, .. } if *i == id)
        )
        .is_some()
    );
    wait_moving(&e, 5.0);
    let c1 = e.clock();
    std::thread::sleep(Duration::from_millis(1500));
    let c2 = e.clock();
    let wall = c2.at.duration_since(c1.at).as_secs_f64();
    let moved = c2.position - c1.position;
    assert!((moved - wall).abs() < 0.03, "moved {moved} s in {wall} s");
    // Extrapolating the first sample lands on the second.
    assert!(c1.drift(&c2) < 0.03, "drift {}", c1.drift(&c2));
    assert_eq!(e.duration().map(|d| d.round()), Some(318.0));
}

#[test]
fn seek_is_immediate_and_sample_accurate() {
    if !fixtures() {
        return;
    }
    let (e, rx) = engine();
    e.load(StreamSource::new(WEBM), 0.0, true);
    wait_moving(&e, 5.0);
    e.seek(100.25);
    let c = e.clock();
    assert_eq!(c.position, 100.25, "the clock jumps at once");
    assert!(wait_for(&rx, 2.0, |ev| *ev == EngineEvent::Seeked(100.25)).is_some());
    wait_moving(&e, 5.0);
    let t = Instant::now();
    let c = e.clock();
    assert!(
        c.position >= 100.25 && c.position < 100.3,
        "resumed at {}",
        c.position
    );
    std::thread::sleep(Duration::from_millis(500));
    let p = e.clock().now();
    let expect = c.position + t.elapsed().as_secs_f64();
    assert!((p - expect).abs() < 0.03, "{p} vs {expect}");
}

#[test]
fn pause_freezes_and_play_resumes() {
    if !fixtures() {
        return;
    }
    let (e, rx) = engine();
    e.load(StreamSource::new(M4A), 30.0, true);
    wait_moving(&e, 5.0);
    std::thread::sleep(Duration::from_millis(300));
    e.pause();
    assert!(wait_for(&rx, 1.0, |ev| *ev == EngineEvent::Paused).is_some());
    std::thread::sleep(Duration::from_millis(100));
    let c1 = e.clock();
    assert_eq!(c1.rate, 0.0);
    assert!(
        c1.position > 30.25 && c1.position < 30.5,
        "paused at {}",
        c1.position
    );
    std::thread::sleep(Duration::from_millis(300));
    let c2 = e.clock();
    assert!(
        (c2.position - c1.position).abs() < 1e-9,
        "moved while paused"
    );
    e.play();
    wait_moving(&e, 2.0);
    std::thread::sleep(Duration::from_millis(300));
    let c3 = e.clock();
    // Nothing skipped: resumes right where it paused.
    assert!(
        c3.position - c1.position > 0.2 && c3.position - c1.position < 0.4,
        "{} -> {}",
        c1.position,
        c3.position
    );
}

#[test]
fn gapless_into_the_preloaded_track() {
    if !fixtures() {
        return;
    }
    let (e, rx) = engine();
    let a = e.load(StreamSource::new(WEBM), 316.5, true);
    let b = e.preload(StreamSource::new(M4A));
    let mut saw = Vec::new();
    let ev = wait_for(&rx, 6.0, |ev| {
        saw.push(ev.clone());
        matches!(ev, EngineEvent::SwitchedToPreloaded(_))
    });
    assert_eq!(
        ev,
        Some(EngineEvent::SwitchedToPreloaded(b)),
        "events: {saw:?}"
    );
    assert!(
        !saw.contains(&EngineEvent::Ended(a)),
        "no Ended on a gapless switch"
    );
    assert!(
        saw.iter()
            .any(|e| matches!(e, EngineEvent::NearEnd { id, .. } if *id == a))
    );
    assert_eq!(e.current(), Some(b));
    let c = e.clock();
    assert!(
        c.position < 0.2 && c.rate == 1.0,
        "new track at {} rate {}",
        c.position,
        c.rate
    );
    std::thread::sleep(Duration::from_millis(400));
    assert!((e.clock().now() - c.now()).abs() < 0.03);
    assert!(e.clock().now() > 0.35);
    assert_eq!(e.duration().map(|d| d.round()), Some(318.0));
}

#[test]
fn ends_without_a_preload() {
    if !fixtures() {
        return;
    }
    let (e, rx) = engine();
    let a = e.load(StreamSource::new(WEBM), 317.4, true);
    assert_eq!(
        wait_for(&rx, 5.0, |ev| matches!(ev, EngineEvent::Ended(_))),
        Some(EngineEvent::Ended(a))
    );
    let c = e.clock();
    assert_eq!(c.rate, 0.0);
    assert!((c.position - 318.2).abs() < 0.05, "ended at {}", c.position);
    assert!(!e.is_playing());
}

#[test]
fn crossfades_into_the_preloaded_track() {
    if !fixtures() {
        return;
    }
    let (e, rx) = engine();
    e.set_crossfade(Some(CrossfadeConfig {
        duration: 1.5,
        curve: CrossfadeCurve::EqualPower,
    }));
    e.load(StreamSource::new(WEBM), 314.0, true);
    let b = e.preload(StreamSource::new(M4A));
    wait_moving(&e, 5.0);
    let t = Instant::now();
    assert_eq!(
        wait_for(&rx, 6.0, |ev| matches!(
            ev,
            EngineEvent::SwitchedToPreloaded(_)
        )),
        Some(EngineEvent::SwitchedToPreloaded(b))
    );
    // 4.2 s were left; the switch comes 1.5 s before the end.
    let at = t.elapsed().as_secs_f64();
    assert!((at - 2.7).abs() < 0.25, "switched after {at} s");
}

#[test]
fn rate_moves_the_clock() {
    if !fixtures() {
        return;
    }
    let (e, _rx) = engine();
    e.load(StreamSource::new(WEBM), 50.0, true);
    wait_moving(&e, 5.0);
    for (rate, pitch) in [(2.0f32, true), (0.5, false)] {
        e.set_rate(rate, pitch);
        std::thread::sleep(Duration::from_millis(300));
        let c1 = e.clock();
        assert_eq!(c1.rate, f64::from(rate));
        std::thread::sleep(Duration::from_millis(1000));
        let c2 = e.clock();
        let moved = c2.position - c1.position;
        let wall = c2.at.duration_since(c1.at).as_secs_f64();
        assert!(
            (moved - wall * f64::from(rate)).abs() < 0.06,
            "rate {rate}: moved {moved} in {wall}"
        );
    }
}

struct Mute;
impl AudioProcessor for Mute {
    fn id(&self) -> &str {
        "mute"
    }
    fn prepare(&mut self, _: u32, _: u16) {}
    fn process(&mut self, b: &mut [f32]) {
        b.iter_mut().for_each(|s| *s = 0.0);
    }
}

#[test]
fn processors_and_analyser() {
    if !fixtures() {
        return;
    }
    let (e, _rx) = engine();
    e.load(StreamSource::new(WEBM), 60.0, true);
    wait_moving(&e, 5.0);
    std::thread::sleep(Duration::from_millis(300));
    let a = e.analyser();
    let mut wave = vec![0.0; 4096];
    a.waveform(&mut wave);
    assert!(
        wave.iter().any(|s| s.abs() > 0.05),
        "analyser sees the music"
    );
    let mut spec = Vec::new();
    a.spectrum(2048, &mut spec);
    assert_eq!(spec.len(), 1024);
    assert!(spec.iter().sum::<f32>() > 0.1);

    e.processors().add(Box::new(Mute)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    a.waveform(&mut wave);
    assert!(wave.iter().all(|s| s.abs() < 1e-6), "muted by the chain");
    e.processors().set_bypassed("mute", true);
    std::thread::sleep(Duration::from_millis(300));
    a.waveform(&mut wave);
    assert!(wave.iter().any(|s| s.abs() > 0.05));
}

#[test]
fn streams_over_http_and_recovers_from_expiry() {
    if !fixtures() {
        return;
    }
    let data = std::fs::read(WEBM).unwrap();
    let len = data.len();
    let server = support::Server::start(data);
    server
        .forbid_from
        .store(2 << 20, std::sync::atomic::Ordering::Relaxed);
    let (e, rx) = engine();
    let mut src = StreamSource::new(format!(
        "{}&mime=audio%2Fwebm&clen={len}",
        server.url("v.webm")
    ));
    src.cache_key = None;
    let id = e.load(src, 0.0, true);
    wait_moving(&e, 5.0);
    let err = wait_for(&rx, 10.0, |ev| matches!(ev, EngineEvent::Error { .. }));
    assert!(
        matches!(err, Some(EngineEvent::Error { id: i, kind: ErrorKind::Expired, .. }) if i == id),
        "{err:?}"
    );
    // Playback carries on from what's buffered; a fresh URL completes the download.
    assert!(e.clock().rate > 0.0);
    server
        .forbid_from
        .store(usize::MAX, std::sync::atomic::Ordering::Relaxed);
    e.update_url(id, format!("{}&clen={len}", server.url("v2.webm")), vec![]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !e.buffered().is_some_and(|b| b.complete) {
        assert!(
            Instant::now() < deadline,
            "download never finished: {:?}",
            e.buffered()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // A far seek needs the bytes fetched after the new URL.
    e.seek(300.0);
    wait_moving(&e, 5.0);
    assert!(e.clock().position >= 300.0);
    assert!(server.requests().iter().all(|r| !r.had_range_header));
}
