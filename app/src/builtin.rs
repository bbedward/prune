//! Plugins that switch features of the audio engine and the player, plus SponsorBlock.
//! They're thin: each reads its settings and tells the host.

use prune_core::{Command, PlayerEvent};
use prune_plugins::{CompressorSettings, EqSettings, Plugin, PluginCx, PluginMeta, SettingSpec};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const EQ_PRESETS: &[(&str, &str)] = &[
    ("flat", "Flat"),
    ("bass", "Bass boost"),
    ("treble", "Treble boost"),
    ("vocal", "Vocal"),
    ("rock", "Rock"),
    ("pop", "Pop"),
    ("electronic", "Electronic"),
    ("jazz", "Jazz"),
    ("classical", "Classical"),
    ("custom", "Custom"),
];

pub const EQ_FREQS: [&str; 10] = ["32", "64", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];

pub fn eq_preset(name: &str) -> [f32; 10] {
    match name {
        "bass" => [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        "treble" => [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.5, 4.0, 5.0, 6.0],
        "vocal" => [-2.0, -2.0, -1.0, 1.0, 3.0, 3.5, 3.0, 1.5, 0.0, -1.0],
        "rock" => [4.5, 3.5, 2.0, -0.5, -1.0, 0.0, 2.0, 3.0, 3.5, 4.0],
        "pop" => [-1.0, 0.0, 1.5, 3.0, 3.5, 3.0, 1.5, 0.0, -0.5, -1.0],
        "electronic" => [4.0, 3.5, 1.0, 0.0, -1.5, 1.0, 0.5, 1.5, 3.5, 4.5],
        "jazz" => [3.0, 2.0, 1.0, 2.0, -1.5, -1.5, 0.0, 1.0, 2.0, 3.0],
        "classical" => [4.0, 3.0, 2.0, 1.0, -1.0, -1.0, 0.0, 2.0, 3.0, 3.5],
        _ => [0.0; 10],
    }
}

macro_rules! meta {
    ($id:literal, $name:literal, $desc:literal, $on:expr, $pear:expr) => {
        PluginMeta { id: $id, name: $name, description: $desc, default_enabled: $on, pear: $pear }
    };
}

// ---- Equalizer ----

#[derive(Default)]
pub struct Equalizer {
    cx: Option<PluginCx>,
}

impl Equalizer {
    fn apply(cx: &PluginCx, on: bool) {
        let Some(audio) = cx.host.audio() else { return };
        if !on {
            audio.set_equalizer(None);
            return;
        }
        let s = &cx.settings;
        let preset = s.str("preset");
        let bands = if preset == "custom" {
            let mut b = [0.0f32; 10];
            for (i, f) in EQ_FREQS.iter().enumerate() {
                b[i] = s.value(&format!("band_{f}")).as_f64().unwrap_or(0.0) as f32;
            }
            b
        } else {
            eq_preset(&preset)
        };
        audio.set_equalizer(Some(EqSettings { preamp_db: s.f64("preamp") as f32, bands_db: bands }));
    }
}

impl Plugin for Equalizer {
    fn meta(&self) -> PluginMeta {
        meta!("equalizer", "Equalizer", "A 10-band equalizer with presets.", false, &["equalizer"])
    }
    fn settings(&self) -> Vec<SettingSpec> {
        let mut v = vec![
            SettingSpec::choice("preset", "Preset", "", "flat", EQ_PRESETS),
            SettingSpec::number("preamp", "Preamp", "", 0.0, -12.0, 12.0, 0.5, "dB"),
        ];
        const BANDS: [&str; 10] = [
            "band_32", "band_64", "band_125", "band_250", "band_500", "band_1k", "band_2k", "band_4k", "band_8k",
            "band_16k",
        ];
        const LABELS: [&str; 10] =
            ["32 Hz", "64 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz", "16 kHz"];
        for i in 0..10 {
            v.push(SettingSpec::number(BANDS[i], LABELS[i], "Used by the Custom preset.", 0.0, -12.0, 12.0, 0.5, "dB"));
        }
        v
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        Self::apply(&cx, true);
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(cx) = self.cx.take() {
            Self::apply(&cx, false);
        }
    }
    fn settings_changed(&mut self, cx: PluginCx) {
        Self::apply(&cx, true);
        self.cx = Some(cx);
    }
}

// ---- Audio compressor ----

#[derive(Default)]
pub struct Compressor {
    cx: Option<PluginCx>,
}

impl Plugin for Compressor {
    fn meta(&self) -> PluginMeta {
        meta!("audio-compressor", "Audio compressor", "Evens out loud and quiet parts.", false, &["audio-compressor"])
    }
    fn settings(&self) -> Vec<SettingSpec> {
        let d = CompressorSettings::default();
        vec![
            SettingSpec::number("threshold", "Threshold", "", f64::from(d.threshold_db), -60.0, 0.0, 1.0, "dB"),
            SettingSpec::number("ratio", "Ratio", "", f64::from(d.ratio), 1.0, 20.0, 0.5, ":1"),
            SettingSpec::number("knee", "Knee", "", f64::from(d.knee_db), 0.0, 40.0, 1.0, "dB"),
            SettingSpec::number("attack", "Attack", "", f64::from(d.attack_s) * 1000.0, 0.0, 1000.0, 1.0, "ms"),
            SettingSpec::number("release", "Release", "", f64::from(d.release_s) * 1000.0, 0.0, 1000.0, 10.0, "ms"),
            SettingSpec::number("makeup", "Makeup gain", "", 0.0, 0.0, 24.0, 0.5, "dB"),
        ]
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(a) = cx.host.audio() {
            let s = &cx.settings;
            a.set_compressor(Some(CompressorSettings {
                threshold_db: s.f64("threshold") as f32,
                knee_db: s.f64("knee") as f32,
                ratio: s.f64("ratio") as f32,
                attack_s: (s.f64("attack") / 1000.0) as f32,
                release_s: (s.f64("release") / 1000.0) as f32,
                makeup_db: s.f64("makeup") as f32,
            }));
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(a) = self.cx.take().and_then(|cx| cx.host.audio()) {
            a.set_compressor(None);
        }
    }
}

// ---- Crossfade ----

#[derive(Default)]
pub struct Crossfade {
    cx: Option<PluginCx>,
}

impl Plugin for Crossfade {
    fn meta(&self) -> PluginMeta {
        meta!("crossfade", "Crossfade", "Fades one song into the next.", false, &["crossfade"])
    }
    fn settings(&self) -> Vec<SettingSpec> {
        vec![SettingSpec::number("seconds", "Fade length", "", 5.0, 1.0, 15.0, 0.5, "s")]
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(a) = cx.host.audio() {
            a.set_crossfade(Some(cx.settings.f64("seconds") as f32));
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(a) = self.cx.take().and_then(|cx| cx.host.audio()) {
            a.set_crossfade(None);
        }
    }
}

// ---- Skip silences ----

#[derive(Default)]
pub struct SkipSilences {
    cx: Option<PluginCx>,
}

impl Plugin for SkipSilences {
    fn meta(&self) -> PluginMeta {
        meta!("skip-silences", "Skip silences", "Skips silent stretches in songs.", false, &["skip-silences"])
    }
    fn settings(&self) -> Vec<SettingSpec> {
        vec![
            SettingSpec::number("threshold", "Silence below", "", -50.0, -80.0, -20.0, 1.0, "dB"),
            SettingSpec::number("min", "Longer than", "", 1.0, 0.2, 10.0, 0.1, "s"),
        ]
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(a) = cx.host.audio() {
            a.set_skip_silence(Some((cx.settings.f64("threshold") as f32, cx.settings.f64("min") as f32)));
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(a) = self.cx.take().and_then(|cx| cx.host.audio()) {
            a.set_skip_silence(None);
        }
    }
}

// ---- Playback speed ----

#[derive(Default)]
pub struct PlaybackSpeed {
    cx: Option<PluginCx>,
}

impl Plugin for PlaybackSpeed {
    fn meta(&self) -> PluginMeta {
        meta!(
            "playback-speed",
            "Playback speed",
            "Listen faster or slower, keeping the pitch.",
            false,
            &["playback-speed"]
        )
    }
    fn settings(&self) -> Vec<SettingSpec> {
        vec![
            SettingSpec::number("speed", "Speed", "", 1.0, 0.25, 2.0, 0.05, "×"),
            SettingSpec::toggle("pitch", "Keep pitch", "", true),
        ]
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(a) = cx.host.audio() {
            a.set_preserve_pitch(cx.settings.bool("pitch"));
        }
        cx.hub.send(Command::SetRate(cx.settings.f64("speed") as f32));
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(cx) = self.cx.take() {
            cx.hub.send(Command::SetRate(1.0));
        }
    }
}

// ---- Output device ----

#[derive(Default)]
pub struct OutputDevice {
    cx: Option<PluginCx>,
}

impl Plugin for OutputDevice {
    fn meta(&self) -> PluginMeta {
        meta!(
            "custom-output-device",
            "Output device",
            "Play through a chosen audio device instead of the system default.",
            false,
            &["custom-output-device"]
        )
    }
    fn settings(&self) -> Vec<SettingSpec> {
        vec![
            SettingSpec::text(
                "device",
                "Device",
                "The device's name as the Plugins page lists it. Empty means the system default.",
                "",
            ),
            SettingSpec::status("devices", "Devices"),
        ]
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(a) = cx.host.audio() {
            let list = a.output_devices();
            cx.settings.set(
                "devices",
                serde_json::Value::String(list.iter().map(|d| d.name.clone()).collect::<Vec<_>>().join(", ")),
            );
            let want = cx.settings.str("device");
            let id = list.into_iter().find(|d| !want.is_empty() && (d.name == want || d.id == want)).map(|d| d.id);
            a.set_output_device(id);
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(a) = self.cx.take().and_then(|cx| cx.host.audio()) {
            a.set_output_device(None);
        }
    }
}

// ---- Volume and player options ----

#[derive(Default)]
pub struct ExponentialVolume {
    cx: Option<PluginCx>,
}

impl Plugin for ExponentialVolume {
    fn meta(&self) -> PluginMeta {
        meta!(
            "exponential-volume",
            "Exponential volume",
            "Makes low volumes easier to pick.",
            false,
            &["exponential-volume"]
        )
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(p) = cx.host.player() {
            p.set_volume_exponent(Some(3.0));
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(p) = self.cx.take().and_then(|cx| cx.host.player()) {
            p.set_volume_exponent(None);
        }
    }
}

#[derive(Default)]
pub struct PreciseVolume {
    cx: Option<PluginCx>,
}

impl Plugin for PreciseVolume {
    fn meta(&self) -> PluginMeta {
        meta!(
            "precise-volume",
            "Precise volume",
            "Finer volume steps for the scroll wheel and shortcuts.",
            false,
            &["precise-volume"]
        )
    }
    fn settings(&self) -> Vec<SettingSpec> {
        vec![SettingSpec::number("step", "Step", "", 1.0, 1.0, 20.0, 1.0, "%")]
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(p) = cx.host.player() {
            p.set_volume_step((cx.settings.f64("step") / 100.0) as f32);
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(p) = self.cx.take().and_then(|cx| cx.host.player()) {
            p.set_volume_step(0.05);
        }
    }
}

#[derive(Default)]
pub struct SkipDisliked {
    cx: Option<PluginCx>,
}

impl Plugin for SkipDisliked {
    fn meta(&self) -> PluginMeta {
        meta!(
            "skip-disliked-songs",
            "Skip disliked songs",
            "Never plays songs you've disliked.",
            false,
            &["skip-disliked-songs"]
        )
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(p) = cx.host.player() {
            p.set_skip_disliked(true);
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(p) = self.cx.take().and_then(|cx| cx.host.player()) {
            p.set_skip_disliked(false);
        }
    }
}

#[derive(Default)]
pub struct DisableAutoplay {
    cx: Option<PluginCx>,
}

impl Plugin for DisableAutoplay {
    fn meta(&self) -> PluginMeta {
        meta!(
            "disable-autoplay",
            "Start paused",
            "Songs you pick load paused instead of playing.",
            false,
            &["disable-autoplay"]
        )
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        if let Some(p) = cx.host.player() {
            p.set_start_paused(true);
        }
        self.cx = Some(cx);
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(p) = self.cx.take().and_then(|cx| cx.host.player()) {
            p.set_start_paused(false);
        }
    }
}

// ---- SponsorBlock ----

#[derive(Default)]
pub struct SponsorBlock {
    stop: Option<Arc<AtomicBool>>,
}

const SB_CATEGORIES: &[(&str, &str)] = &[("music_offtopic", "Non-music parts")];

impl Plugin for SponsorBlock {
    fn meta(&self) -> PluginMeta {
        meta!(
            "sponsorblock",
            "SponsorBlock",
            "Skips the non-music parts of music videos, from SponsorBlock's crowd-sourced segments.",
            true,
            &["sponsorblock"]
        )
    }
    fn settings(&self) -> Vec<SettingSpec> {
        vec![
            SettingSpec::choice("category", "Skip", "", "music_offtopic", SB_CATEGORIES),
            SettingSpec::text("server", "Server", "", "https://sponsor.ajay.app"),
        ]
    }
    fn start(&mut self, cx: PluginCx) -> Result<(), String> {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let rx = cx.hub.subscribe();
        std::thread::Builder::new()
            .name("prune-sponsorblock".into())
            .spawn(move || {
                let mut segments: Vec<(f64, f64)> = Vec::new();
                let (seg_tx, seg_rx) = crossbeam_channel::unbounded::<(Arc<str>, Vec<(f64, f64)>)>();
                let mut current: Option<Arc<str>> = None;
                while !stop.load(Ordering::Relaxed) {
                    while let Ok((id, segs)) = seg_rx.try_recv() {
                        if current.as_ref() == Some(&id) {
                            segments = segs;
                        }
                    }
                    let Ok(ev) = rx.recv_timeout(std::time::Duration::from_millis(250)) else { continue };
                    match ev {
                        PlayerEvent::TrackChanged(Some(t)) => {
                            segments.clear();
                            current = Some(t.id.clone());
                            let (http, server, cat, tx, id) = (
                                cx.http.clone(),
                                cx.settings.str("server"),
                                cx.settings.str("category"),
                                seg_tx.clone(),
                                t.id.clone(),
                            );
                            cx.rt.spawn(async move {
                                let url = format!("{server}/api/skipSegments?videoID={id}&category={cat}");
                                let segs: Vec<(f64, f64)> = match http.get(&url).send().await {
                                    Ok(r) if r.status().is_success() => r
                                        .json::<serde_json::Value>()
                                        .await
                                        .ok()
                                        .and_then(|v| v.as_array().cloned())
                                        .unwrap_or_default()
                                        .iter()
                                        .filter_map(|s| {
                                            let seg = s.get("segment")?.as_array()?;
                                            Some((seg.first()?.as_f64()?, seg.get(1)?.as_f64()?))
                                        })
                                        .collect(),
                                    _ => Vec::new(),
                                };
                                let _ = tx.send((id, segs));
                            });
                        }
                        PlayerEvent::Tick(clock) => {
                            let now = clock.now();
                            if let Some(&(_, end)) = segments.iter().find(|(a, b)| now >= *a && now < *b - 0.5) {
                                cx.hub.send(Command::Seek(end));
                            }
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            s.store(true, Ordering::Relaxed);
        }
    }
}

/// A plugin whose whole effect is in how the app draws; the UI checks whether it's on.
pub struct UiPlugin(pub PluginMeta, pub fn() -> Vec<SettingSpec>);

impl Plugin for UiPlugin {
    fn meta(&self) -> PluginMeta {
        self.0
    }
    fn settings(&self) -> Vec<SettingSpec> {
        (self.1)()
    }
    fn start(&mut self, _cx: PluginCx) -> Result<(), String> {
        Ok(())
    }
    fn stop(&mut self) {}
}

pub fn all() -> Vec<Box<dyn Plugin>> {
    vec![
        Box::new(UiPlugin(
            meta!(
                "album-color-theme",
                "Album colour theme",
                "Tints Prune's accent with the playing song's cover art.",
                true,
                &["album-color-theme"]
            ),
            Vec::new,
        )),
        Box::new(UiPlugin(
            meta!(
                "ambient-mode",
                "Ambient light",
                "Casts a soft glow from the cover art across the window.",
                true,
                &["ambient-mode"]
            ),
            || vec![SettingSpec::number("strength", "Strength", "", 0.35, 0.05, 1.0, 0.05, "")],
        )),
        Box::new(UiPlugin(
            meta!(
                "visualizer",
                "Visualizer",
                "A spectrum visualizer behind the cover art in the player bar.",
                false,
                &["visualizer"]
            ),
            Vec::new,
        )),
        Box::new(UiPlugin(meta!("clock", "Clock", "Shows the time in the toolbar.", false, &["clock"]), Vec::new)),
        Box::new(Equalizer::default()),
        Box::new(Compressor::default()),
        Box::new(Crossfade::default()),
        Box::new(PlaybackSpeed::default()),
        Box::new(SkipSilences::default()),
        Box::new(OutputDevice::default()),
        Box::new(ExponentialVolume::default()),
        Box::new(PreciseVolume::default()),
        Box::new(SkipDisliked::default()),
        Box::new(DisableAutoplay::default()),
        Box::new(SponsorBlock::default()),
    ]
}
