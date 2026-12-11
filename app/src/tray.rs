//! The menu bar / notification area icon: transport controls without the window.

use crate::state::SERVICES;
use parking_lot::Mutex;
use prune_core::{Command, PlaybackStatus, PlayerEvent};
use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use std::sync::Arc;

static ICON: &[u8] = include_bytes!("../assets/tray.png");

fn item(id: &str, label: &str) -> TrayItem {
    TrayItem::Action { id: id.into(), label: label.into(), enabled: true }
}

fn menu() -> Vec<TrayItem> {
    let snap = SERVICES.get().map(|s| s.hub.snapshot());
    let now = snap
        .as_ref()
        .and_then(|s| s.track.as_ref().map(|t| format!("{} — {}", t.title, t.artist_line())))
        .unwrap_or_else(|| "Nothing playing".into());
    let playing = snap.as_ref().is_some_and(|s| s.status == PlaybackStatus::Playing);
    vec![
        TrayItem::Action { id: "now".into(), label: now, enabled: false },
        item("playpause", if playing { "Pause" } else { "Play" }),
        item("next", "Next"),
        item("previous", "Previous"),
        item("like", "Like"),
        item("show", "Show Prune"),
        item("quit", "Quit Prune"),
    ]
}

/// Installs the icon; call after the first frame.
pub fn install<S: 'static>(handle: AppHandle<S>) -> Option<Arc<Mutex<Option<Tray>>>> {
    let icon = TrayIcon::from_png_resized(ICON, 44).ok()?.point_size(18.0, 18.0).template(true);
    let spec = TraySpec::new("eat.prune.Prune", "Prune", icon).tooltip("Prune").menu(menu());
    let slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    let slot_cb = slot.clone();
    let hub = SERVICES.get()?.hub.clone();
    let tray = Tray::new(spec, move |ev| match ev {
        TrayEvent::Activate { token } => match token {
            Some(t) => handle.activate(t),
            None => handle.open(),
        },
        TrayEvent::MenuOpened => {
            if let Some(t) = slot_cb.lock().as_ref() {
                t.set_menu(menu());
            }
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "playpause" => hub.send(Command::PlayPause),
            "next" => hub.send(Command::Next),
            "previous" => hub.send(Command::Previous),
            "like" => hub.send(Command::ToggleLike),
            "show" => handle.open(),
            "quit" => std::process::exit(0),
            _ => {}
        },
        _ => {}
    })
    .ok()?;
    *slot.lock() = Some(tray);
    // Keep the tooltip current.
    let rx = SERVICES.get()?.hub.subscribe();
    let slot2 = slot.clone();
    std::thread::Builder::new()
        .name("prune-tray".into())
        .spawn(move || {
            for ev in rx {
                if matches!(ev, PlayerEvent::TrackChanged(_) | PlayerEvent::StatusChanged(_))
                    && let Some(t) = slot2.lock().as_ref()
                {
                    t.set_menu(menu());
                }
            }
        })
        .ok();
    Some(slot)
}
