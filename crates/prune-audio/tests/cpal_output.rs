//! The cpal output on this machine's real default device: plays `/tmp/ydl.webm` for 3 s, printing
//! the clock, and checks it keeps wall-clock time, then that a pause (which stops the stream)
//! freezes it and a resume carries on from there. Skipped without the fixture or a device.
//!
//! cargo test -p prune-audio --no-default-features --features cpal-output --test cpal_output -- --nocapture

use prune_audio::{Engine, EngineConfig, EngineEvent, StreamSource};
use std::time::{Duration, Instant};

const WEBM: &str = "/tmp/ydl.webm";

fn wait_moving(e: &Engine) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while e.clock().rate == 0.0 {
        assert!(Instant::now() < deadline, "clock never started moving");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn cpal_clock_keeps_wall_clock_time() {
    if prune_audio::output::BACKEND != "cpal" {
        eprintln!("skipping: the output is {}, not cpal", prune_audio::output::BACKEND);
        return;
    }
    if !std::path::Path::new(WEBM).exists() {
        eprintln!("skipping: {WEBM} missing");
        return;
    }
    let e = match Engine::new(EngineConfig { volume: 0.2, ..Default::default() }) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("skipping: {err}");
            return;
        }
    };
    let rx = e.events();
    e.load(StreamSource::new(WEBM), 30.0, true);
    wait_moving(&e);
    println!("sample rate {} Hz, latency {:?}", e.sample_rate(), e.output_latency());

    let first = e.clock();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(250));
        let c = e.clock();
        let wall = c.at.duration_since(first.at).as_secs_f64();
        let moved = c.position - first.position;
        println!(
            "wall {wall:6.3} s  position {:8.3} s  moved {moved:6.3} s  off {:+6.1} ms  latency {:5.1} ms",
            c.position,
            (moved - wall) * 1000.0,
            e.output_latency().as_secs_f64() * 1000.0
        );
        assert!((moved - wall).abs() < 0.03, "moved {moved} s in {wall} s");
        assert!(first.drift(&c) < 0.03, "drift {}", first.drift(&c));
    }

    // Pause: fades, stops the stream, and the clock stops with it.
    e.pause();
    std::thread::sleep(Duration::from_millis(300));
    let p1 = e.clock();
    std::thread::sleep(Duration::from_millis(500));
    let p2 = e.clock();
    println!("paused at {:.3} s, {:.3} s after 500 ms", p1.position, p2.position);
    assert_eq!(p1.rate, 0.0);
    assert!((p2.position - p1.position).abs() < 1e-9);

    // Resume from the same place, at wall-clock speed again.
    e.play();
    wait_moving(&e);
    let r1 = e.clock();
    assert!((r1.position - p2.position).abs() < 0.03, "resumed at {} after pausing at {}", r1.position, p2.position);
    std::thread::sleep(Duration::from_millis(1000));
    let r2 = e.clock();
    let wall = r2.at.duration_since(r1.at).as_secs_f64();
    let moved = r2.position - r1.position;
    println!("resumed at {:.3} s; moved {moved:.3} s in {wall:.3} s", r1.position);
    assert!((moved - wall).abs() < 0.03, "moved {moved} s in {wall} s after resuming");

    let errors: Vec<_> = rx.try_iter().filter(|ev| matches!(ev, EngineEvent::Error { .. })).collect();
    assert!(errors.is_empty(), "{errors:?}");
    e.stop();
}
