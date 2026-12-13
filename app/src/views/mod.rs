//! The window.

pub mod chrome;
pub mod common;
pub mod pages;
pub mod settings;

use crate::state::App;
use rune::{Cx, El, Spring, col, el, text};
use rune_kit::Kit;
use rune_kit::shell::{PaneMotion, SidebarToggle, SplitView, Toolbar};
use std::time::Duration;

pub fn kit(dark: bool) -> Kit {
    // Prune's own palette: near-black with a plum accent.
    if dark {
        Kit::from_palette(rune_kit::PaletteSeed {
            bg: rune::oklch(0.16, 0.006, 300.0),
            fg: rune::oklch(0.96, 0.004, 300.0),
            accent: rune::oklch(0.68, 0.16, 318.0),
        })
    } else {
        Kit::from_palette(rune_kit::PaletteSeed {
            bg: rune::oklch(0.985, 0.003, 300.0),
            fg: rune::oklch(0.2, 0.01, 300.0),
            accent: rune::oklch(0.52, 0.18, 318.0),
        })
    }
}

/// The cover-art colour of what's playing, once its art has loaded.
pub fn now_color(s: &App) -> Option<rune::Color> {
    let t = s.snap.track.as_ref()?;
    let px = (56.0 * s.scale).ceil() as u32;
    let url = prune_core::best_thumbnail(&t.thumbnails, px)
        .map(|th| prune_core::resize_thumbnail_url(&th.url, px.max(120)))?;
    let [r, g, b] = s.art.as_ref()?.color(&url)?;
    rune_core::color::hex(&format!("#{:02x}{:02x}{:02x}", (r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8))
}

/// The window's width class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Width {
    /// A phone: bottom tabs, mini player.
    Compact,
    /// A small window: a slimmer player bar.
    Medium,
    Wide,
}

impl Width {
    pub fn of(w: f32) -> Width {
        if w < 640.0 {
            Width::Compact
        } else if w < 1040.0 {
            Width::Medium
        } else {
            Width::Wide
        }
    }
}

/// The narrowest the page gets beside the queue/lyrics pane.
const MAIN_MIN: f32 = 520.0;

pub fn plugin_on(s: &App, id: &str) -> bool {
    s.sv.extras.plugins.as_ref().is_some_and(|r| r.lock().is_enabled(id))
}

fn plugin_f64(s: &App, id: &str, key: &str) -> f64 {
    s.sv.extras.plugins.as_ref().and_then(|r| r.lock().settings_for(id)).map_or(0.0, |p| p.f64(key))
}

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    if let Some(art) = &s.art {
        art.begin_view();
    }
    // Everything you can press shows the pointing hand, like a web page.
    cx.press_cursor(rune::Cursor::Pointer);
    let dark = cx.system_dark();
    let art_color = now_color(s);
    let k = match art_color.filter(|_| plugin_on(s, "album-color-theme")) {
        Some(c) => {
            let [_, a, b, _] = c.to_oklab();
            let accent = rune::Color::from_oklab_mapped([if dark { 0.74 } else { 0.55 }, a * 1.2, b * 1.2, 1.0]);
            let base = if dark { (0.16, 0.96) } else { (0.985, 0.2) };
            Kit::from_palette(rune_kit::PaletteSeed {
                bg: rune::oklch(base.0, 0.006, 300.0),
                fg: rune::oklch(base.1, 0.004, 300.0),
                accent,
            })
        }
        None => kit(dark),
    };
    // Hovers change at once, never fade: kit controls through the kit's motion tokens, everything
    // else through the root's `hover_motion_within`.
    let mut k = k;
    k.motion.hover = Some((rune::Anim::INSTANT, rune::Anim::INSTANT));
    let k = k;
    let c = &k.c;
    let (win_w, _) = cx.window_size();
    let width = Width::of(win_w);
    let compact = width == Width::Compact;
    s.width.set(width);
    let sidebar_w = if compact { 0.0 } else { s.sidebar.shown_width() };
    let narrow = compact || win_w - sidebar_w - s.inspector.width() < MAIN_MIN;
    s.narrow.set(narrow);
    // Without room beside the page, the pane covers it on a phone and floats over it otherwise.
    let covering = compact && s.cover;
    let floating = narrow && !compact && s.cover;
    let mut layer = Vec::new();
    let main = if covering {
        chrome::side_pane(s, &k, &mut layer, true)
    } else {
        col()
            .key("main-scroll")
            .w_full()
            .h_full()
            .min_h(0.0)
            .scroll(rune::ScrollSpec { stick_bottom: false })
            .child(pages::page(s, &k))
    };
    if floating && let Some([_, _, main_w, main_h]) = cx.layout("main-scroll") {
        let pane = el()
            .key("side-float")
            .w(s.inspector.width().min(main_w))
            .h(main_h)
            .radius(12.0)
            .clip_rounded(12.0)
            .fill(c.bg_base)
            .padding(1.0)
            .border(1.0, c.border_base)
            .child(chrome::side_pane(s, &k, &mut layer, true));
        layer.push(k.elevate(pane, &k.elevation.floating).anchored(
            "toolbar",
            rune::Side::Bottom,
            rune::Align::End,
            0.0,
        ));
    }
    if let Some(sugg) = chrome::suggestions(s, &k, cx.layout_size("search").map(|[w, _]| w)) {
        layer.push(sugg.anchored("search", rune::Side::Bottom, rune::Align::Start, 6.0));
    }
    // The search field fills the toolbar's spare width, up to 420.
    let field_w = match (cx.layout("toolbar"), cx.layout("search")) {
        (Some(bar), Some(field)) => (bar[0] + bar[2] - field[0] - 16.0).clamp(120.0, 420.0),
        _ => 420.0,
    };
    let toolbar = Toolbar::new().leading(chrome::toolbar(s, &k, width, field_w));
    let mut split = SplitView::new(main);
    if compact {
        split = split.hide_sidebar_toggle();
    } else {
        split = split
            .sidebar(&s.sidebar, |s: &mut App| &mut s.sidebar, chrome::sidebar(s, &k))
            .sidebar_toggle(SidebarToggle::new().past_lights(16.0).edge(18.0).gap(4.0).in_header());
    }
    if !narrow {
        split =
            split.inspector(&s.inspector, |s: &mut App| &mut s.inspector, chrome::side_pane(s, &k, &mut layer, false));
    }
    let split = split
        .toolbar(toolbar)
        .titlebar_inset(cx.titlebar_inset())
        .frame_inset(if compact { 4.0 } else { 8.0 })
        .toolbar_in_panel()
        .sidebar_padding(18.0, 10.0)
        .pane_motion(PaneMotion::new().spring(Spring::new(0.3, 0.0)))
        .reduced_motion(cx.is_reduced_motion())
        .build(&k);
    let mut bar = chrome::player_bar(s, &k, width, cx.layout_size("seek-track").map(|[w, _]| w));
    if let Some(glow) = art_color.filter(|_| plugin_on(s, "ambient-mode")) {
        // The cover art's light spills from the player bar's left edge.
        let strength = plugin_f64(s, "ambient-mode", "strength").clamp(0.0, 1.0) as f32;
        bar = bar.radial_gradient(
            [0.0, 0.5],
            [760.0, 240.0],
            [(0.0, glow.alpha(strength)), (0.55, glow.alpha(strength * 0.25)), (1.0, glow.alpha(0.0))],
        );
    }
    let root = col()
        .w_full()
        .h_full()
        .fill(c.bg_base)
        .hover_motion_within(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .child(el().w_full().grow(1.0).min_h(0.0).child(split))
        .child(bar);
    let root = if compact { root.child(chrome::tab_bar(s, &k)) } else { root };
    if let Some((msg, at)) = &s.toast
        && at.elapsed() < Duration::from_secs(3)
    {
        layer.push(
            el().key("toast")
                .px(16.0)
                .py(10.0)
                .radius(10.0)
                .fill(c.bg_contrast)
                .child(text(msg.clone()).font(k.ty.ui_medium).color(c.text_contrast))
                .anchored("player-bar", rune::Side::Top, rune::Align::Center, 12.0),
        );
    }
    rune_kit::root(root, layer)
}
