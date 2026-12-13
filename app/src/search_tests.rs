//! The search field's suggestions, driven by keys and clicks in a headless window.

use crate::launch;
use crate::route::Route;
use crate::state::App;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::time::{Duration, Instant};

fn press(rt: &mut Runtime<App>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

/// Focuses the field, types `q` and waits for its suggestions.
fn type_query(rt: &mut Runtime<App>, q: &str) {
    rt.click("search-input");
    for c in q.chars() {
        press(rt, Key::Text(c.to_string()));
    }
    let started = Instant::now();
    while rt.state.suggestions.is_empty() && started.elapsed() < Duration::from_secs(10) {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(Duration::from_millis(5));
    }
    rt.frame(1.0 / 60.0);
}

#[test]
fn arrows_pick_a_suggestion() {
    let l = launch(true);
    let mut rt = l.app.headless_runtime((1280.0, 820.0), Env::new(true, 1.0));
    type_query(&mut rt, "or");
    assert_eq!(rt.state.suggestions, ["Low Orchard", "Nora Lune"]);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    assert_eq!(rt.state.sugg_active, Some(1));
    press(&mut rt, Key::Down);
    assert_eq!(rt.state.sugg_active, None, "past the last goes back to the typed text");
    press(&mut rt, Key::Up);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.nav.current, Route::Search("Nora Lune".into()));
    assert!(rt.state.suggestions.is_empty());
}

#[test]
fn clicking_picks_a_suggestion() {
    let l = launch(true);
    let mut rt = l.app.headless_runtime((1280.0, 820.0), Env::new(true, 1.0));
    type_query(&mut rt, "or");
    // A frame between press and release, as a hand gives: the press must not close the list.
    let (x, y) = rt.find("sugg-0").expect("the suggestions are open");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.nav.current, Route::Search("Low Orchard".into()));
}

#[test]
fn escape_closes_the_suggestions() {
    let l = launch(true);
    let mut rt = l.app.headless_runtime((1280.0, 820.0), Env::new(true, 1.0));
    type_query(&mut rt, "or");
    press(&mut rt, Key::Escape);
    assert!(rt.state.suggestions.is_empty());
    assert_eq!(rt.state.search.text, "or");
}
