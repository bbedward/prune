//! The plugin API: what a plugin is, what it gets, and how its settings are described so the app
//! can draw them.

use futures_util::future::BoxFuture;
use prune_core::{Hub, Settings};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct PluginMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub default_enabled: bool,
    /// Pear Desktop plugin(s) this replaces, for the migration notes.
    pub pear: &'static [&'static str],
}

#[derive(Clone, Debug)]
pub enum SettingKind {
    Toggle,
    Text {
        secret: bool,
        placeholder: &'static str,
    },
    Number {
        min: f64,
        max: f64,
        step: f64,
        unit: &'static str,
    },
    Choice(&'static [(&'static str, &'static str)]),
    /// A button; pressing it calls `Plugin::action(key)`.
    Action,
    /// Read-only status text the plugin keeps current (e.g. "Connected as …").
    Status,
}

#[derive(Clone, Debug)]
pub struct SettingSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: SettingKind,
    pub default: Value,
}

impl SettingSpec {
    pub fn toggle(key: &'static str, label: &'static str, help: &'static str, default: bool) -> Self {
        Self { key, label, help, kind: SettingKind::Toggle, default: Value::Bool(default) }
    }
    pub fn text(key: &'static str, label: &'static str, help: &'static str, default: &str) -> Self {
        Self {
            key,
            label,
            help,
            kind: SettingKind::Text { secret: false, placeholder: "" },
            default: Value::String(default.into()),
        }
    }
    pub fn secret(key: &'static str, label: &'static str, help: &'static str) -> Self {
        Self {
            key,
            label,
            help,
            kind: SettingKind::Text { secret: true, placeholder: "" },
            default: Value::String(String::new()),
        }
    }
    pub fn number(
        key: &'static str,
        label: &'static str,
        help: &'static str,
        default: f64,
        min: f64,
        max: f64,
        step: f64,
        unit: &'static str,
    ) -> Self {
        Self { key, label, help, kind: SettingKind::Number { min, max, step, unit }, default: Value::from(default) }
    }
    pub fn choice(
        key: &'static str,
        label: &'static str,
        help: &'static str,
        default: &str,
        options: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self { key, label, help, kind: SettingKind::Choice(options), default: Value::String(default.into()) }
    }
    pub fn action(key: &'static str, label: &'static str, help: &'static str) -> Self {
        Self { key, label, help, kind: SettingKind::Action, default: Value::Null }
    }
    pub fn status(key: &'static str, label: &'static str) -> Self {
        Self { key, label, help: "", kind: SettingKind::Status, default: Value::String(String::new()) }
    }
}

/// One plugin's settings: a JSON object at `plugins.<id>` in Prune's settings file.
#[derive(Clone)]
pub struct PluginSettings {
    settings: Settings,
    section: String,
    specs: Arc<[SettingSpec]>,
}

impl PluginSettings {
    pub fn new(settings: Settings, id: &str, specs: Vec<SettingSpec>) -> Self {
        Self { settings, section: format!("plugins.{id}"), specs: specs.into() }
    }

    pub fn value(&self, key: &str) -> Value {
        self.settings
            .get_value(&self.section)
            .and_then(|v| v.get(key).cloned())
            .or_else(|| self.specs.iter().find(|s| s.key == key).map(|s| s.default.clone()))
            .unwrap_or(Value::Null)
    }

    pub fn bool(&self, key: &str) -> bool {
        self.value(key).as_bool().unwrap_or(false)
    }

    pub fn str(&self, key: &str) -> String {
        self.value(key).as_str().map(str::to_owned).unwrap_or_default()
    }

    pub fn f64(&self, key: &str) -> f64 {
        self.value(key).as_f64().unwrap_or(0.0)
    }

    pub fn set(&self, key: &str, v: Value) {
        let mut obj = match self.settings.get_value(&self.section) {
            Some(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        };
        obj.insert(key.to_owned(), v);
        self.settings.set_value(&self.section, Value::Object(obj));
    }

    pub fn specs(&self) -> &[SettingSpec] {
        &self.specs
    }
}

/// Equalizer bands as Pear's equalizer plugin exposes them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EqSettings {
    pub preamp_db: f32,
    /// Gain per band in dB, at 32, 64, 125, 250, 500, 1k, 2k, 4k, 8k, 16k Hz.
    pub bands_db: [f32; 10],
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompressorSettings {
    pub threshold_db: f32,
    pub knee_db: f32,
    pub ratio: f32,
    pub attack_s: f32,
    pub release_s: f32,
    pub makeup_db: f32,
}

impl Default for CompressorSettings {
    /// WebAudio DynamicsCompressor's defaults, which Pear's audio-compressor used.
    fn default() -> Self {
        Self { threshold_db: -24.0, knee_db: 30.0, ratio: 12.0, attack_s: 0.003, release_s: 0.25, makeup_db: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
}

/// The audio engine, as plugins see it. The app implements this over `prune-audio`.
pub trait AudioHost: Send + Sync {
    fn set_equalizer(&self, eq: Option<EqSettings>);
    fn set_compressor(&self, c: Option<CompressorSettings>);
    /// Seconds of crossfade between tracks, `None` for gapless.
    fn set_crossfade(&self, seconds: Option<f32>);
    /// Skip silences longer than `min_s` quieter than `threshold_db`.
    fn set_skip_silence(&self, cfg: Option<(f32, f32)>);
    fn set_preserve_pitch(&self, on: bool);
    fn set_loudness_normalization(&self, on: bool);
    fn output_devices(&self) -> Vec<OutputDevice>;
    fn set_output_device(&self, id: Option<String>);
    /// Latest spectrum magnitudes, 0..=1, for visualizers.
    fn spectrum(&self, bands: usize) -> Vec<f32>;
}

/// Player options plugins may change (skip-disliked, disable-autoplay, exponential volume…).
pub trait PlayerHost: Send + Sync {
    fn set_skip_disliked(&self, on: bool);
    fn set_start_paused(&self, on: bool);
    fn set_volume_exponent(&self, exponent: Option<f32>);
    fn set_volume_step(&self, step: f32);
    fn set_seek_step(&self, seconds: f64);
    fn set_autoplay_radio(&self, on: bool);
}

/// Everything else a plugin can ask the app for.
pub trait Host: Send + Sync {
    /// A desktop notification.
    fn notify(&self, title: &str, body: &str, image_url: Option<&str>);
    /// A short in-app message.
    fn toast(&self, message: &str);
    fn data_dir(&self) -> PathBuf;
    fn cache_dir(&self) -> PathBuf;
    fn app_version(&self) -> &str;
    fn audio(&self) -> Option<Arc<dyn AudioHost>>;
    fn player(&self) -> Option<Arc<dyn PlayerHost>>;
    /// A playable audio URL for a video id (downloader), with the headers to send.
    fn resolve_stream(
        &self,
        video_id: &str,
    ) -> BoxFuture<'static, Result<(String, Vec<(String, String)>, String), String>>;
    /// The YouTube Music catalog: track metadata by id (API server's queue endpoints, music-together).
    fn track(&self, video_id: &str) -> BoxFuture<'static, Result<prune_core::Track, String>>;
    /// Search, for the API server.
    fn search(&self, query: &str) -> BoxFuture<'static, Result<Value, String>>;
    /// YouTube Music's raw InnerTube `search` response (with optional `params` filter and
    /// `continuation`), which Pear's `POST /api/v1/search` passes through to API clients.
    /// Default: `search(query)`, ignoring `params` and `continuation`.
    fn search_raw(
        &self,
        query: &str,
        params: Option<&str>,
        continuation: Option<&str>,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let _ = (params, continuation);
        self.search(query)
    }
    /// Ask the UI to redraw (status settings changed).
    fn refresh(&self);
}

/// What a plugin gets when it starts.
#[derive(Clone)]
pub struct PluginCx {
    pub hub: Hub,
    pub settings: PluginSettings,
    pub rt: tokio::runtime::Handle,
    pub http: reqwest::Client,
    pub host: Arc<dyn Host>,
}

pub trait Plugin: Send {
    fn meta(&self) -> PluginMeta;
    fn settings(&self) -> Vec<SettingSpec> {
        Vec::new()
    }
    /// Begin work. Long-running work goes on `cx.rt` or its own thread, and stops in `stop`.
    fn start(&mut self, cx: PluginCx) -> Result<(), String>;
    fn stop(&mut self);
    /// A setting changed while running. Default: restart.
    fn settings_changed(&mut self, cx: PluginCx) {
        self.stop();
        let _ = self.start(cx);
    }
    /// An `Action` setting was pressed.
    fn action(&mut self, _key: &str, _cx: &PluginCx) {}
}
