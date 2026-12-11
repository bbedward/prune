//! Plays a URL or a local file, printing the clock every 250 ms.
//!
//! ```text
//! cargo run -p prune-audio --example play -- <url-or-path> [seconds] [--seek S] [--rate R] [--eq PRESET] [--silent]
//! ```

use prune_audio::{
    Engine, EngineConfig, EngineEvent, EqPreset, Equalizer, OutputMode, StreamSource,
};
use std::time::{Duration, Instant};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(target) = args.first() else {
        eprintln!(
            "usage: play <url-or-path> [seconds] [--seek S] [--rate R] [--eq PRESET] [--silent]"
        );
        std::process::exit(2);
    };
    let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let mut cfg = EngineConfig::default();
    if args.iter().any(|a| a == "--silent") {
        cfg.output = OutputMode::Silent;
    }
    let engine = Engine::new(cfg).expect("engine");
    let events = engine.events();
    if let Some(p) = flag("--eq") {
        let preset = EqPreset::ALL
            .into_iter()
            .find(|e| e.name().eq_ignore_ascii_case(&p))
            .unwrap_or(EqPreset::BassBoost);
        engine
            .processors()
            .add(Box::new(Equalizer::with_preset(preset)))
            .unwrap();
    }
    if let Some(r) = flag("--rate").and_then(|r| r.parse().ok()) {
        engine.set_rate(r, true);
    }
    let start: f64 = flag("--seek").and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let id = engine.load(StreamSource::new(target.clone()), start, true);
    println!("loading {target} as {id:?}");

    let t0 = Instant::now();
    let mut next_print = Duration::ZERO;
    let mut spectrum = Vec::new();
    while t0.elapsed().as_secs_f64() < secs {
        while let Ok(ev) = events.try_recv() {
            println!("[{:7.3}] event {ev:?}", t0.elapsed().as_secs_f64());
            if matches!(ev, EngineEvent::Ended(_)) {
                return;
            }
        }
        if t0.elapsed() >= next_print {
            next_print += Duration::from_millis(250);
            let c = engine.clock();
            engine.analyser().spectrum(1024, &mut spectrum);
            let level: f32 = spectrum.iter().sum();
            println!(
                "[{:7.3}] position {:8.3} s  rate {:.2}  latency {:5.1} ms  duration {:?}  spectrum sum {:6.2}",
                t0.elapsed().as_secs_f64(),
                c.now(),
                c.rate,
                engine.output_latency().as_secs_f64() * 1000.0,
                engine.duration().map(|d| (d * 1000.0).round() / 1000.0),
                level
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    engine.pause();
    std::thread::sleep(Duration::from_millis(100));
}
