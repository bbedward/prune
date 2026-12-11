//! The native menu bar (Pear's in-app-menu) with Prune's keyboard shortcuts.

use crate::route::Route;
use crate::state::{App, Side};
use prune_core::Command;
use rune::{MenuItem, Shortcut, Tx};

fn key(s: &str) -> Shortcut {
    s.parse().expect("valid shortcut")
}

fn item(menu: &str, title: &str, action: fn(&mut App, &mut Tx), shortcut: Option<&str>) -> MenuItem<App> {
    let mut m = MenuItem::new(title.to_owned(), action).menu(menu.to_owned());
    if let Some(s) = shortcut {
        m = m.key_equivalent(key(s));
    }
    m
}

pub fn items() -> Vec<MenuItem<App>> {
    vec![
        item("Playback", "Play/Pause", |s, _| s.send(Command::PlayPause), None),
        item("Playback", "Next", |s, _| s.send(Command::Next), Some("cmd+right")),
        item("Playback", "Previous", |s, _| s.send(Command::Previous), Some("cmd+left")),
        MenuItem::separator().menu("Playback"),
        item("Playback", "Seek Forward", |s, _| s.send(Command::SeekBy(10.0)), Some("cmd+shift+right")),
        item("Playback", "Seek Back", |s, _| s.send(Command::SeekBy(-10.0)), Some("cmd+shift+left")),
        MenuItem::separator().menu("Playback"),
        item("Playback", "Volume Up", |s, _| s.send(Command::VolumeBy(0.05)), Some("cmd+up")),
        item("Playback", "Volume Down", |s, _| s.send(Command::VolumeBy(-0.05)), Some("cmd+down")),
        item("Playback", "Mute", |s, _| s.send(Command::ToggleMute), Some("cmd+shift+m")),
        MenuItem::separator().menu("Playback"),
        item("Playback", "Shuffle", |s, _| s.send(Command::ToggleShuffle), Some("cmd+s")),
        item("Playback", "Repeat", |s, _| s.send(Command::CycleRepeat), Some("cmd+r")),
        MenuItem::separator().menu("Playback"),
        item("Playback", "Like", |s, _| s.send(Command::ToggleLike), Some("cmd+l")),
        item("Playback", "Dislike", |s, _| s.send(Command::ToggleDislike), Some("cmd+shift+l")),
        item("Go", "Home", |s, _| s.go(Route::Home), Some("cmd+1")),
        item("Go", "Explore", |s, _| s.go(Route::Explore), Some("cmd+2")),
        item("Go", "Library", |s, _| s.go(Route::Library), Some("cmd+3")),
        item("Go", "Plugins", |s, _| s.go(Route::Plugins), Some("cmd+4")),
        MenuItem::separator().menu("Go"),
        item("Go", "Back", |s, _| s.back(), Some("cmd+[")),
        item("Go", "Forward", |s, _| s.forward(), Some("cmd+]")),
        item("Go", "Search", |s, _| s.search.focused = true, Some("cmd+f")),
        item("View", "Up Next", |s, _| show_side(s, Side::Queue), Some("cmd+u")),
        item("View", "Lyrics", |s, _| show_side(s, Side::Lyrics), Some("cmd+y")),
        item("View", "Reload", |s, _| s.reload(), None),
    ]
}

fn show_side(s: &mut App, side: Side) {
    if s.inspector.is_open() && s.side == side {
        s.inspector.toggle();
        return;
    }
    s.side = side;
    if !s.inspector.is_open() {
        s.inspector.toggle();
    }
    if side == Side::Lyrics {
        s.ensure_lyrics();
    }
}
