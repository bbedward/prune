//! What plugs into the app: player options, the plugin registry and its settings UI.

use crate::state::App;
use crate::views::common::TITLE_M;
use crate::views::settings::setting_row;
use parking_lot::{Mutex, RwLock};
use prune_player::PlayerOptions;
use prune_plugins::{Registry, SettingKind};
use rune::{El, TextEdit, col, row, text, text_input};
use rune_kit::{Button, Kit, Slider, Switch};
use serde_json::Value;
use std::sync::Arc;

#[derive(Default)]
pub struct Extras {
    pub player_options: Option<Arc<RwLock<PlayerOptions>>>,
    pub plugins: Option<Arc<Mutex<Registry>>>,
    pub host: Option<Arc<crate::host::AppHost>>,
}

pub fn settings_sections(_s: &App, _k: &Kit) -> El {
    col()
}

fn set(s: &mut App, id: &'static str, key: &'static str, v: Value) {
    if let Some(r) = &s.sv.extras.plugins {
        r.lock().set_setting(id, key, v);
    }
}

pub fn plugins_page(s: &App, k: &Kit) -> El {
    let c = &k.c;
    let Some(reg) = &s.sv.extras.plugins else {
        return text("Plugins aren't available in this mode.").font(k.ty.body).color(c.text_muted);
    };
    let reg = reg.lock();
    let mut list = col().w_full().max_w(760.0).gap(14.0);
    for p in reg.list() {
        let id = p.meta.id;
        let on = p.enabled;
        let mut card = col()
            .key(format!("plugin-{id}"))
            .w_full()
            .padding(16.0)
            .gap(12.0)
            .radius(k.radius.md)
            .fill(c.layer_01)
            .border(1.0, c.border_weak);
        let mut desc = p.meta.description.to_owned();
        if let Some(e) = &p.error {
            desc = format!("{desc}\nCouldn't start: {e}");
        }
        card = card.child(
            row()
                .w_full()
                .gap(16.0)
                .center_y()
                .child(
                    col().gap(3.0).grow(1.0).shrink().child(text(p.meta.name).font(TITLE_M).color(c.text_base)).child(
                        text(desc)
                            .font(k.ty.small)
                            .color(if p.error.is_some() { c.danger.fg } else { c.text_muted })
                            .wrap(),
                    ),
                )
                .child(
                    Switch::new(on)
                        .label(p.meta.name)
                        .on_toggle(move |s: &mut App| {
                            if let Some(r) = &s.sv.extras.plugins {
                                r.lock().set_enabled(id, !on);
                            }
                        })
                        .build(k)
                        .cursor(rune::Cursor::Pointer),
                ),
        );
        if on && !p.specs.is_empty() {
            let Some(ps) = reg.settings_for(id) else { continue };
            let mut fields = col().w_full().gap(8.0);
            for spec in &p.specs {
                let key = spec.key;
                let cur = ps.value(key);
                let control: El = match &spec.kind {
                    SettingKind::Toggle => {
                        let b = cur.as_bool().unwrap_or(false);
                        Switch::new(b)
                            .label(spec.label)
                            .on_toggle(move |s: &mut App| set(s, id, key, Value::Bool(!b)))
                            .build(k)
                            .cursor(rune::Cursor::Pointer)
                    }
                    SettingKind::Number { min, max, step, unit } => {
                        let (min, max, step) = (*min, *max, *step);
                        let v = cur.as_f64().unwrap_or(min);
                        let unit = *unit;
                        row()
                            .gap(10.0)
                            .center_y()
                            .child(
                                Slider::new(format!("{id}-{key}"), ((v - min) / (max - min)) as f32)
                                    .label(spec.label)
                                    .hide_label()
                                    .width(180.0)
                                    .on_change(move |s: &mut App, f: f32, _| {
                                        let raw = min + f64::from(f) * (max - min);
                                        let snapped = (raw / step).round() * step;
                                        set(s, id, key, Value::from(snapped));
                                    })
                                    .build(k)
                                    .cursor(rune::Cursor::Pointer),
                            )
                            .child(
                                text(format!("{} {unit}", trim_num(v)))
                                    .font(k.ty.small.features("'tnum' 1"))
                                    .color(c.text_muted)
                                    .w(70.0),
                            )
                    }
                    SettingKind::Choice(opts) => {
                        let curs = cur.as_str().unwrap_or("").to_owned();
                        let mut r = row().gap(4.0).flex_wrap().max_w(380.0);
                        for (val, label) in opts.iter() {
                            let selected = curs == *val;
                            let val: &'static str = val;
                            r = r.child(
                                rune::el()
                                    .key(format!("{id}-{key}-{val}"))
                                    .h(28.0)
                                    .px(10.0)
                                    .center()
                                    .radius(14.0)
                                    .fill(if selected { c.bg_contrast } else { c.layer_02 })
                                    .hover_fill(if selected { c.bg_contrast } else { c.hover })
                                    .role("radio")
                                    .checked(selected)
                                    .label((*label).to_owned())
                                    .child(text((*label).to_owned()).font(k.ty.small_medium).color(if selected {
                                        c.text_contrast
                                    } else {
                                        c.text_base
                                    }))
                                    .cursor(rune::Cursor::Pointer)
                                    .on_press(move |s: &mut App| set(s, id, key, Value::String(val.into()))),
                            );
                        }
                        r
                    }
                    SettingKind::Text { secret, placeholder } => {
                        let field_key = format!("{id}.{key}");
                        let edit = s.fields.get(&field_key);
                        let shown = edit.cloned().unwrap_or_else(|| TextEdit::new(cur.as_str().unwrap_or("")));
                        let fk = field_key.clone();
                        let fk2 = field_key.clone();
                        let mut input = text_input(&shown, k.ty.ui)
                            .key(format!("field-{field_key}"))
                            .label(spec.label)
                            .placeholder((*placeholder).to_owned(), c.text_faint)
                            .color(c.text_base)
                            .w(260.0)
                            .h(32.0)
                            .px(10.0)
                            .radius(8.0)
                            .fill(c.layer_02)
                            .on_edit(rune::edit_access(move |s: &mut App| {
                                let initial = s.field_initial(&fk, id, key);
                                s.fields.entry(fk.clone()).or_insert(initial)
                            }))
                            .on_submit(move |s: &mut App, _| {
                                if let Some(e) = s.fields.get(&fk2) {
                                    let v = e.text.clone();
                                    set(s, id, key, Value::String(v));
                                    s.toast("Saved");
                                }
                            });
                        if *secret {
                            input = input.secure();
                        }
                        input
                    }
                    SettingKind::Action => Button::new(spec.label)
                        .on_press(move |s: &mut App| {
                            if let Some(r) = &s.sv.extras.plugins {
                                r.lock().action(id, key);
                            }
                        })
                        .build(k)
                        .cursor(rune::Cursor::Pointer)
                        .key(format!("{id}-{key}-btn")),
                    SettingKind::Status => text(cur.as_str().unwrap_or("").to_owned())
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap()
                        .max_w(380.0),
                };
                let label = if matches!(spec.kind, SettingKind::Action) { "" } else { spec.label };
                fields = fields.child(setting_row(k, &format!("{id}-{key}"), label, spec.help, control));
            }
            card = card.child(fields);
        }
        list = list.child(card);
    }
    list
}

fn trim_num(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}
