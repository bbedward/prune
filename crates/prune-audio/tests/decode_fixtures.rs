//! Decodes the real YouTube fixtures end to end: `/tmp/ydl.webm` (Opus, itag 251) and
//! `/tmp/ydl.m4a` (AAC, itag 140). Skipped when the files aren't there.

use prune_audio::decode::TrackDecoder;
use prune_audio::source::{Source, SourceOptions};
use prune_audio::{CodecHint, StreamSource};

fn open(path: &str) -> Option<(Source, TrackDecoder)> {
    if !std::path::Path::new(path).exists() {
        eprintln!("skipping: {path} missing");
        return None;
    }
    let src = StreamSource::new(path);
    let source = Source::open(&src, SourceOptions::new("test"));
    let dec = TrackDecoder::open(source.reader(), CodecHint::Unknown, 48_000).expect("open");
    Some((source, dec))
}

fn decode_all(dec: &mut TrackDecoder) -> Vec<f32> {
    let mut out = Vec::new();
    while dec.next_chunk(&mut out).expect("decode").is_some() {}
    out
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

fn check(path: &str) {
    let Some((_source, mut dec)) = open(path) else {
        return;
    };
    let duration = dec.duration().expect("duration");
    assert!(
        (duration - 318.2).abs() < 0.5,
        "container duration {duration}"
    );
    let t = std::time::Instant::now();
    let all = decode_all(&mut dec);
    let secs = all.len() as f64 / 2.0 / 48_000.0;
    eprintln!(
        "{path}: decoded {secs:.3} s (container says {duration:.3} s) in {:?}, rms {}",
        t.elapsed(),
        rms(&all)
    );
    assert!((secs - 318.2).abs() < 0.5, "decoded {secs} s");
    assert!(rms(&all) > 0.05, "silent?");
    assert!(
        (dec.position() - secs).abs() < 0.01,
        "position {} vs {secs}",
        dec.position()
    );

    // Sample-accurate seeks: the audio after a seek matches the straight decode.
    for target in [100.0f64, 31.337, 250.5, 3.0] {
        dec.seek(target).unwrap();
        let mut out = Vec::new();
        let first = loop {
            if let Some(p) = dec.next_chunk(&mut out).unwrap()
                && !out.is_empty()
            {
                break p;
            }
        };
        while out.len() < 48_000 {
            dec.next_chunk(&mut out).unwrap();
        }
        assert!(
            (first - target).abs() < 1.0 / 44_100.0 + 1e-6,
            "seek {target} landed at {first}"
        );
        // Skip the first 20 ms (decoder/resampler settling), then compare 0.25 s.
        let off = (target * 48_000.0).round() as usize + 960;
        let b = &out[960 * 2..(960 + 12_000) * 2];
        let lag = (-500i64..500)
            .min_by_key(|lag| {
                let o = (off as i64 + lag) as usize;
                let a = &all[o * 2..(o + 2000) * 2];
                (a.iter()
                    .zip(&b[..4000])
                    .map(|(x, y)| (x - y) * (x - y))
                    .sum::<f32>()
                    * 1e6) as i64
            })
            .unwrap();
        let a = &all[(off as i64 + lag) as usize * 2..][..12_000 * 2];
        let err = rms(&a.iter().zip(b).map(|(x, y)| x - y).collect::<Vec<_>>());
        eprintln!(
            "  seek {target}: {lag} frames off, diff rms {err:.5} (signal {:.4})",
            rms(a)
        );
        // WebM timestamps are whole milliseconds, so allow ±1.5 ms; MP4 is exact.
        assert!(lag.abs() <= 72, "seek {target} is {lag} frames off");
        assert!(
            err < rms(a) * 0.1 + 1e-3,
            "seek {target}: diff rms {err} vs signal {}",
            rms(a)
        );
    }
}

#[test]
fn opus_webm_fixture() {
    check("/tmp/ydl.webm");
}

#[test]
fn aac_m4a_fixture() {
    check("/tmp/ydl.m4a");
}
