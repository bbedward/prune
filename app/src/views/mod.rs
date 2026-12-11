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
        Kit::from_palette(rune_kit::PaletteSeed { bg: rune::oklch(0.16, 0.006, 300.0), fg: rune::oklch(0.96, 0.004, 300.0), accent: rune::oklch(0.68, 0.16, 318.0) })
    } else {
        Kit::from_palette(rune_kit::PaletteSeed { bg: rune::oklch(0.985, 0.003, 300.0), fg: rune::oklch(0.2, 0.01, 300.0), accent: rune::oklch(0.52, 0.18, 318.0) })
    }
}

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let dark = cx.system_dark();
    let k = kit(dark);
    let c = &k.c;
    let mut layer = Vec::new();
    let main = col().key("main-scroll").w_full().h_full().min_h(0.0).scroll(rune::ScrollSpec { stick_bottom: false }).child(pages::page(s, &k));
    if let Some(sugg) = chrome::suggestions(s, &k) {
        layer.push(sugg.anchored("search", rune::Side::Bottom, rune::Align::Start, 6.0));
    }
    let toolbar = Toolbar::new().leading(chrome::toolbar(s, &k));
    let split = SplitView::new(main)
        .sidebar(&s.sidebar, |s: &mut App| &mut s.sidebar, chrome::sidebar(s, &k))
        .inspector(&s.inspector, |s: &mut App| &mut s.inspector, chrome::side_pane(s, &k))
        .toolbar(toolbar)
        .titlebar_inset(cx.titlebar_inset())
        .frame_inset(8.0)
        .toolbar_in_panel()
        .sidebar_padding(18.0, 10.0)
        .sidebar_toggle(SidebarToggle::new().past_lights(16.0).edge(18.0).gap(4.0).in_header())
        .pane_motion(PaneMotion::new().spring(Spring::new(0.3, 0.0)))
        .reduced_motion(cx.is_reduced_motion())
        .build(&k);
    let root = col().w_full().h_full().fill(c.bg_base).child(el().w_full().grow(1.0).min_h(0.0).child(split)).child(chrome::player_bar(s, &k));
    if let Some((msg, at)) = &s.toast {
        if at.elapsed() < Duration::from_secs(3) {
            layer.push(
                el().key("toast").px(16.0).py(10.0).radius(10.0).fill(c.bg_contrast)
                    .child(text(msg.clone()).font(k.ty.ui_medium).color(c.text_contrast))
                    .anchored("player-bar", rune::Side::Top, rune::Align::Center, 12.0),
            );
        }
    }
    rune_kit::root(root, layer)
}
