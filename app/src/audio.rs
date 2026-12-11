//! prune-audio behind the player's `Audio` trait and the plugins' `AudioHost`.

use crossbeam_channel::{Receiver, unbounded};
use parking_lot::Mutex;
use prune_audio::{
    CodecHint, Compressor, CompressorParams, CrossfadeConfig, CrossfadeCurve, Engine, EngineEvent, Equalizer,
    ErrorKind, SkipSilenceConfig, StreamSource,
};
use prune_core::PositionClock;
use prune_player::{Audio, AudioEvent, LoadId, Playable};
use prune_plugins::{AudioHost, CompressorSettings, EqSettings, OutputDevice};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn source(p: Playable) -> StreamSource {
    let mut s = StreamSource::new(p.url);
    s.headers = p.headers;
    s.content_length = p.content_length;
    s.codec = match p.codec.as_str() {
        "opus" => CodecHint::Opus,
        "aac" => CodecHint::Aac,
        _ => CodecHint::Unknown,
    };
    s.cache_key = Some(p.video_id.to_string());
    s.loudness_db = p.loudness_db;
    s
}

pub struct EngineAudio {
    engine: Engine,
    rx: Receiver<AudioEvent>,
    preserve_pitch: Arc<AtomicBool>,
}

impl EngineAudio {
    pub fn new(engine: Engine, preserve_pitch: Arc<AtomicBool>) -> Self {
        let events = engine.events();
        let (tx, rx) = unbounded();
        std::thread::Builder::new()
            .name("prune-audio-events".into())
            .spawn(move || {
                for e in events {
                    let mapped = match e {
                        EngineEvent::Ready { id, duration } => AudioEvent::Ready { id: id.0, duration },
                        EngineEvent::Playing => AudioEvent::Playing,
                        EngineEvent::Paused => AudioEvent::Paused,
                        EngineEvent::Buffering(b) => AudioEvent::Buffering(b),
                        EngineEvent::Seeked(s) => AudioEvent::Seeked(s),
                        EngineEvent::NearEnd { id, remaining } => AudioEvent::NearEnd { id: id.0, remaining },
                        EngineEvent::Ended(id) => AudioEvent::Ended(id.0),
                        EngineEvent::SwitchedToPreloaded(id) => AudioEvent::SwitchedToPreloaded(id.0),
                        EngineEvent::Error { id, kind, message } => {
                            AudioEvent::Error { id: id.0, message, expired: kind == ErrorKind::Expired }
                        }
                        _ => continue,
                    };
                    if tx.send(mapped).is_err() {
                        break;
                    }
                }
            })
            .ok();
        Self { engine, rx, preserve_pitch }
    }
}

impl Audio for EngineAudio {
    fn load(&mut self, src: Playable, start_at: f64, autoplay: bool) -> LoadId {
        self.engine.load(source(src), start_at, autoplay).0
    }
    fn preload(&mut self, src: Playable) -> LoadId {
        self.engine.preload(source(src)).0
    }
    fn play_preloaded(&mut self) {
        self.engine.play_preloaded();
    }
    fn play(&mut self) {
        self.engine.play();
    }
    fn pause(&mut self) {
        self.engine.pause();
    }
    fn stop(&mut self) {
        self.engine.stop();
    }
    fn seek(&mut self, seconds: f64) {
        self.engine.seek(seconds);
    }
    fn set_gain(&mut self, gain: f32) {
        self.engine.set_volume(gain);
    }
    fn set_muted(&mut self, muted: bool) {
        self.engine.set_muted(muted);
    }
    fn set_rate(&mut self, rate: f32) {
        self.engine.set_rate(rate, self.preserve_pitch.load(Ordering::Relaxed));
    }
    fn clock(&self) -> PositionClock {
        self.engine.clock()
    }
    fn duration(&self) -> Option<f64> {
        self.engine.duration()
    }
    fn events(&self) -> Receiver<AudioEvent> {
        self.rx.clone()
    }
}

pub struct EngineHost {
    engine: Engine,
    preserve_pitch: Arc<AtomicBool>,
    spectrum: Mutex<Vec<f32>>,
}

impl EngineHost {
    pub fn new(engine: Engine, preserve_pitch: Arc<AtomicBool>) -> Self {
        Self { engine, preserve_pitch, spectrum: Mutex::new(Vec::new()) }
    }
}

const EQ_ID: &str = "prune.equalizer";
const COMP_ID: &str = "prune.compressor";

impl AudioHost for EngineHost {
    fn set_equalizer(&self, eq: Option<EqSettings>) {
        let chain = self.engine.processors();
        match eq {
            None => {
                chain.remove(EQ_ID);
            }
            Some(s) => {
                let e = Equalizer::new().with_id(EQ_ID);
                let h = e.handle();
                h.set_gains(s.bands_db);
                h.set_preamp(s.preamp_db);
                let _ = if chain.contains(EQ_ID) { chain.replace(EQ_ID, Box::new(e)) } else { chain.add(Box::new(e)) };
            }
        }
    }

    fn set_compressor(&self, c: Option<CompressorSettings>) {
        let chain = self.engine.processors();
        match c {
            None => {
                chain.remove(COMP_ID);
            }
            Some(c) => {
                let p = CompressorParams {
                    threshold_db: c.threshold_db,
                    knee_db: c.knee_db,
                    ratio: c.ratio,
                    attack: c.attack_s,
                    release: c.release_s,
                    makeup_db: if c.makeup_db > 0.0 { Some(c.makeup_db) } else { None },
                };
                let comp = Compressor::new(p).with_id(COMP_ID);
                let _ = if chain.contains(COMP_ID) {
                    chain.replace(COMP_ID, Box::new(comp))
                } else {
                    chain.add(Box::new(comp))
                };
            }
        }
    }

    fn set_crossfade(&self, seconds: Option<f32>) {
        self.engine.set_crossfade(
            seconds.map(|s| CrossfadeConfig { duration: f64::from(s), curve: CrossfadeCurve::EqualPower }),
        );
    }

    fn set_skip_silence(&self, cfg: Option<(f32, f32)>) {
        self.engine.set_skip_silence(cfg.map(|(threshold_db, min)| SkipSilenceConfig {
            threshold_db,
            min_duration: f64::from(min),
            only_beginning: false,
        }));
    }

    fn set_preserve_pitch(&self, on: bool) {
        self.preserve_pitch.store(on, Ordering::Relaxed);
    }

    fn set_loudness_normalization(&self, on: bool) {
        self.engine.set_loudness_normalization(if on { Some(0.0) } else { None });
    }

    fn output_devices(&self) -> Vec<OutputDevice> {
        Engine::output_devices().into_iter().map(|d| OutputDevice { id: d.id, name: d.name }).collect()
    }

    fn set_output_device(&self, id: Option<String>) {
        self.engine.set_output_device(id);
    }

    fn spectrum(&self, bands: usize) -> Vec<f32> {
        let mut buf = self.spectrum.lock();
        self.engine.analyser().spectrum(bands.next_power_of_two().max(32) * 2, &mut buf);
        let n = buf.len().max(1);
        // Fold linear FFT bins into `bands` log-spaced bands.
        let mut out = vec![0.0f32; bands];
        for (b, o) in out.iter_mut().enumerate() {
            let lo = ((n as f32).powf(b as f32 / bands as f32)) as usize;
            let hi = ((n as f32).powf((b + 1) as f32 / bands as f32)) as usize;
            let (lo, hi) = (lo.min(n - 1), hi.clamp(lo + 1, n));
            *o = buf[lo..hi].iter().copied().fold(0.0, f32::max).clamp(0.0, 1.0);
        }
        out
    }
}
