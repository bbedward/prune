//! The registry: every plugin, whether it's on, and starting/stopping them.

use crate::api::{Host, Plugin, PluginCx, PluginMeta, PluginSettings, SettingSpec};
use prune_core::{Hub, Settings};
use std::collections::BTreeMap;
use std::sync::Arc;

const ENABLED_KEY: &str = "plugins.enabled";

struct Entry {
    plugin: Box<dyn Plugin>,
    meta: PluginMeta,
    specs: Vec<SettingSpec>,
    running: bool,
    error: Option<String>,
}

pub struct Registry {
    entries: Vec<Entry>,
    hub: Hub,
    settings: Settings,
    rt: tokio::runtime::Handle,
    http: reqwest::Client,
    host: Arc<dyn Host>,
}

#[derive(Clone, Debug)]
pub struct PluginInfo {
    pub meta: PluginMeta,
    pub enabled: bool,
    pub running: bool,
    pub error: Option<String>,
    pub specs: Vec<SettingSpec>,
}

impl Registry {
    pub fn new(
        hub: Hub,
        settings: Settings,
        rt: tokio::runtime::Handle,
        host: Arc<dyn Host>,
        plugins: Vec<Box<dyn Plugin>>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(format!("Prune/{} (+https://prune.eat)", host.app_version()))
            .build()
            .unwrap_or_default();
        let entries = plugins
            .into_iter()
            .map(|p| {
                let meta = p.meta();
                let specs = p.settings();
                Entry { plugin: p, meta, specs, running: false, error: None }
            })
            .collect();
        Self { entries, hub, settings, rt, http, host }
    }

    fn enabled_map(&self) -> BTreeMap<String, bool> {
        self.settings.get(ENABLED_KEY)
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        let map = self.enabled_map();
        let default = self.entries.iter().find(|e| e.meta.id == id).is_some_and(|e| e.meta.default_enabled);
        map.get(id).copied().unwrap_or(default)
    }

    fn cx(&self, e: &Entry) -> PluginCx {
        PluginCx {
            hub: self.hub.clone(),
            settings: PluginSettings::new(self.settings.clone(), e.meta.id, e.specs.clone()),
            rt: self.rt.clone(),
            http: self.http.clone(),
            host: self.host.clone(),
        }
    }

    /// Start every enabled plugin.
    pub fn start_enabled(&mut self) {
        for i in 0..self.entries.len() {
            let id = self.entries[i].meta.id;
            if self.is_enabled(id) {
                self.start_at(i);
            }
        }
    }

    fn start_at(&mut self, i: usize) {
        let cx = self.cx(&self.entries[i]);
        let e = &mut self.entries[i];
        if e.running {
            return;
        }
        let _guard = self.rt.enter();
        match e.plugin.start(cx) {
            Ok(()) => {
                e.running = true;
                e.error = None;
            }
            Err(err) => e.error = Some(err),
        }
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        let mut map = self.enabled_map();
        map.insert(id.to_owned(), on);
        self.settings.set(ENABLED_KEY, &map);
        let Some(i) = self.entries.iter().position(|e| e.meta.id == id) else { return };
        if on {
            self.start_at(i);
        } else if self.entries[i].running {
            self.entries[i].plugin.stop();
            self.entries[i].running = false;
        }
    }

    pub fn settings_for(&self, id: &str) -> Option<PluginSettings> {
        self.entries
            .iter()
            .find(|e| e.meta.id == id)
            .map(|e| PluginSettings::new(self.settings.clone(), id, e.specs.clone()))
    }

    /// Store a setting and tell the plugin if it's running.
    pub fn set_setting(&mut self, id: &str, key: &str, value: serde_json::Value) {
        let Some(i) = self.entries.iter().position(|e| e.meta.id == id) else { return };
        let cx = self.cx(&self.entries[i]);
        cx.settings.set(key, value);
        let _guard = self.rt.enter();
        if self.entries[i].running {
            self.entries[i].plugin.settings_changed(cx);
        }
    }

    pub fn action(&mut self, id: &str, key: &str) {
        let Some(i) = self.entries.iter().position(|e| e.meta.id == id) else { return };
        let cx = self.cx(&self.entries[i]);
        let _guard = self.rt.enter();
        self.entries[i].plugin.action(key, &cx);
    }

    pub fn list(&self) -> Vec<PluginInfo> {
        self.entries
            .iter()
            .map(|e| PluginInfo {
                meta: e.meta,
                enabled: self.is_enabled(e.meta.id),
                running: e.running,
                error: e.error.clone(),
                specs: e.specs.clone(),
            })
            .collect()
    }

    pub fn stop_all(&mut self) {
        for e in &mut self.entries {
            if e.running {
                e.plugin.stop();
                e.running = false;
            }
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.stop_all();
    }
}
