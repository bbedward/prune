//! Builds the lyrics view from a [`LyricsViewState`]: dux's `LyricsOverlay.qml` and
//! `LyricsLine.qml` in Rune elements.

use std::rc::Rc;

use rune::{
    Align, Anim, AnimExt, Color, Cursor, Curve, Easing, El, Icon, Key, KeyEvent, Spring, TextStyle, Tx, el, icon, text,
};
use rune_kit::{Kit, Menu, MenuItem};

use super::metrics as m;
use super::model::{self, ItemKind, Part};
use super::shapes;
use super::state::{LyricsStatus, LyricsViewState, RowMotion};
use crate::{Choice, Provider, Sync};

type Lens<S> = Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut LyricsViewState>;
type OnSeek<S> = Rc<dyn Fn(&mut S, f64, &mut Tx)>;
type OnTx<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
type OnChoose<S> = Rc<dyn Fn(&mut S, Provider, &mut Tx)>;

/// `my_location`, the "Follow playback" icon.
pub static FOLLOW_ICON: Icon = Icon {
    name: "prune-lyrics-follow",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="6.2" stroke="currentColor" stroke-width="1.9" fill="none"/><circle cx="12" cy="12" r="2.6" fill="currentColor"/><path d="M12 2.5v3.3M12 18.2v3.3M2.5 12h3.3M18.2 12h3.3" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
};
/// The sources menu trigger.
pub static SOURCES_ICON: Icon = Icon {
    name: "prune-lyrics-sources",
    view: 24.0,
    body: r#"<path d="M5 6.5h14M5 11h9M5 15.5h6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="17" cy="16.5" r="2.4" stroke="currentColor" stroke-width="1.6" fill="none"/><path d="M19.4 16.5V10l1.9.7" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static AUTO_ICON: Icon = Icon {
    name: "prune-lyrics-auto",
    view: 24.0,
    body: r#"<path d="M12 3.5l1.9 4.6 4.6 1.9-4.6 1.9L12 16.5l-1.9-4.6L5.5 10l4.6-1.9z" fill="currentColor"/><path d="M18.5 15l.8 2 2 .8-2 .8-.8 2-.8-2-2-.8 2-.8z" fill="currentColor"/>"#,
};
static FILE_ICON: Icon = Icon {
    name: "prune-lyrics-file",
    view: 24.0,
    body: r#"<path d="M7 3.5h7l4 4V20a.5.5 0 0 1-.5.5h-10A.5.5 0 0 1 7 20z" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linejoin="round"/><path d="M10 12h5M10 15.5h5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

/// The lyrics view over a [`LyricsViewState`] the app owns. `lens` finds the state in the app
/// state; seeks, retries and source picks come back through the callbacks.
///
/// ```ignore
/// LyricsView::new(|s: &mut App| &mut s.lyrics)
///     .on_seek(|s: &mut App, secs, _| s.hub.send(Command::Seek(secs)))
///     .on_sources(|s: &mut App, _| s.list_lyrics_sources(), |s: &mut App, source, _| s.choose_lyrics(source))
///     .build(&s.lyrics, &kit, &mut layer)
/// ```
pub struct LyricsView<S> {
    lens: Lens<S>,
    on_seek: Option<OnSeek<S>>,
    on_retry: Option<OnTx<S>>,
    on_list: Option<OnTx<S>>,
    on_choose: Option<OnChoose<S>>,
}

impl<S: 'static> LyricsView<S> {
    pub fn new(lens: impl for<'a> Fn(&'a mut S) -> &'a mut LyricsViewState + 'static) -> Self {
        LyricsView { lens: Rc::new(lens), on_seek: None, on_retry: None, on_list: None, on_choose: None }
    }

    /// A line was clicked: seek to `secs` (the view already follows playback again).
    pub fn on_seek(mut self, f: impl Fn(&mut S, f64, &mut Tx) + 'static) -> Self {
        self.on_seek = Some(Rc::new(f));
        self
    }

    /// "Retry" after a failed lookup.
    pub fn on_retry(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.on_retry = Some(Rc::new(f));
        self
    }

    /// The sources menu: `list` runs when it opens (fetch [`crate::Client::choices`] and hand them
    /// to [`LyricsViewState::set_choices`]); `choose` gets the picked source, empty for Auto
    /// ([`crate::Client::choose`], then look the track up again). Without this there is no menu.
    pub fn on_sources(
        mut self,
        list: impl Fn(&mut S, &mut Tx) + 'static,
        choose: impl Fn(&mut S, Provider, &mut Tx) + 'static,
    ) -> Self {
        self.on_list = Some(Rc::new(list));
        self.on_choose = Some(Rc::new(choose));
        self
    }

    pub fn build(self, s: &LyricsViewState, k: &Kit, layer: &mut Vec<El>) -> El {
        let o = &s.options;
        let key = o.key;
        let p = &o.palette;
        let lens = self.lens.clone();
        let mut root = el()
            .key(key)
            .w_full()
            .h_full()
            .fill(p.background)
            .radius(o.radius)
            .clip_soft(0.0)
            .focusable(true)
            .role("group")
            .label("Lyrics")
            .on_layout_tx(move |st: &mut S, [_, _, w, h], _: &mut Tx| {
                lens(st).set_size([w, h]);
            });
        let lens = self.lens.clone();
        root = root.on_key(move |st: &mut S, ev: &KeyEvent, tx: &mut Tx| key_scroll(lens(st), ev, tx));
        let Some(layout) = &s.layout else { return root };
        let [vx, vy, vw, vh] = layout.viewport;
        let [w0, h0] = layout.size;
        let animations = s.animations();
        let effects = if animations { Curve::tween(m::EFFECTS_DURATION, Easing::ENTER).into() } else { Anim::INSTANT };

        if layout.heading {
            root = root.child(
                text("Unsynced")
                    .key(format!("{key}/heading"))
                    .font(TextStyle::new(m::FONT_SIZE_SMALL, 400.0))
                    .color(p.on_surface_variant)
                    .align(Align::Center)
                    .absolute(m::SPACING_M, m::SPACING_M)
                    .w((w0 - 2.0 * m::SPACING_M).max(0.0)),
            );
        }

        if s.ready() {
            root = root.child(self.transcript(s, k).absolute(vx, vy).size(vw, vh));
        }

        if s.ready() && s.synced && !s.following {
            let label = if layout.compact { "" } else { "Follow playback" };
            let style = TextStyle::new(m::FONT_SIZE_MEDIUM, m::FONT_WEIGHT_MEDIUM);
            let text_w =
                if label.is_empty() { 0.0 } else { rune::text::measure(label, &[], style, None).0 + m::SPACING_S };
            let width = 12.0 + 18.0 + text_w + 14.0;
            let lens = self.lens.clone();
            let mut button = el()
                .key(format!("{key}/follow"))
                .role("button")
                .label("Follow playback")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .items_center()
                .pl(12.0)
                .h(m::BUTTON_HEIGHT_XS)
                .w(width)
                .radius(m::BUTTON_HEIGHT_XS / 2.0)
                .fill(s.accents.container)
                .press_scale(0.96)
                .absolute(((w0 - width) / 2.0).round(), h0 - m::SPACING_L - m::BUTTON_HEIGHT_XS)
                .on_press(move |st: &mut S, tx: &mut Tx| {
                    lens(st).resume();
                    tx.animated();
                })
                .child(icon(&FOLLOW_ICON, 18.0).color(s.accents.container_text));
            if !label.is_empty() {
                button = button.child(text(label).font(style).color(s.accents.container_text).ml(m::SPACING_S));
            }
            if layout.compact {
                button = button.help("Follow playback");
            }
            root = root.child(button);
        }

        if s.status == LyricsStatus::Loading {
            let size = 48.0;
            let (time, color) = (s.time.clone(), s.accents.container_text);
            let indicator = rune::canvas_with_live(&s.shapes, move |size, _, shape| {
                shapes::loading(shape, size, time.get(), 0.92, color)
            })
            .size(38.0, 38.0);
            root = root.child(
                el().key(format!("{key}/loading"))
                    .role("progressbar")
                    .label("Loading lyrics")
                    .size(size, size)
                    .radius(size / 2.0)
                    .fill(s.accents.container)
                    .center()
                    .absolute((vx + (vw - size) / 2.0).round(), (vy + (vh - size) / 2.0).round())
                    .opacity_motion(effects)
                    .child(indicator),
            );
        }

        let message = match &s.status {
            LyricsStatus::Instrumental => Some("Instrumental"),
            LyricsStatus::Error(_) => Some("Unavailable"),
            LyricsStatus::NotFound => Some("No results"),
            _ => None,
        };
        if let Some(message) = message {
            let width = (w0 - 2.0 * m::SPACING_L).max(0.0);
            let style = TextStyle::new(m::FONT_SIZE_MEDIUM, 400.0);
            let line = rune::text::measure(message, &[], style, Some(width)).1;
            let retry = matches!(s.status, LyricsStatus::Error(_)) && self.on_retry.is_some();
            let total = line + if retry { m::SPACING_M + m::BUTTON_HEIGHT_XS } else { 0.0 };
            let top = ((h0 - total) / 2.0).round();
            root = root.child(
                text(message)
                    .key(format!("{key}/message"))
                    .font(style)
                    .color(p.on_surface_variant)
                    .align(Align::Center)
                    .wrap()
                    .w(width)
                    .absolute(m::SPACING_L, top),
            );
            if retry && let Some(on_retry) = self.on_retry.clone() {
                let style = TextStyle::new(m::FONT_SIZE_MEDIUM, m::FONT_WEIGHT_MEDIUM);
                let bw = rune::text::measure("Retry", &[], style, None).0 + 2.0 * m::SPACING_L;
                root = root.child(
                    el().key(format!("{key}/retry"))
                        .role("button")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .center()
                        .size(bw, m::BUTTON_HEIGHT_XS)
                        .radius(m::BUTTON_HEIGHT_XS / 2.0)
                        .fill(s.accents.container)
                        .absolute(((w0 - bw) / 2.0).round(), top + line + m::SPACING_M)
                        .on_press(move |st: &mut S, tx: &mut Tx| on_retry(st, tx))
                        .child(text("Retry").font(style).color(s.accents.container_text)),
                );
            }
        }

        if let (Some(list), Some(choose)) = (self.on_list.clone(), self.on_choose.clone())
            && s.status != LyricsStatus::Idle
        {
            root = root.child(self.sources_menu(s, k, layer, list, choose));
        }
        root
    }

    /// The scrolling transcript: every row at its place relative to the scroll, faded at the
    /// edges, with the credit line after the last row.
    fn transcript(&self, s: &LyricsViewState, k: &Kit) -> El {
        let _ = k;
        let o = &s.options;
        let key = o.key;
        let layout = s.layout.as_ref().expect("laid out");
        let [_, _, vw, _] = layout.viewport;
        let lens = self.lens.clone();
        let drag_lens = self.lens.clone();
        let mut viewport = el()
            .key(format!("{key}/viewport"))
            .clip_soft(0.0)
            .on_wheel(move |st: &mut S, ev, tx: &mut Tx| {
                let state = lens(st);
                state.scroll_by(-ev.dy);
                tx.instant();
                true
            })
            .on_drag(move |st: &mut S, d: &mut rune::Drag, tx: &mut Tx| {
                let state = drag_lens(st);
                state.scroll_by(-d.dy);
                tx.instant();
            });
        if s.synced && layout.edge_fade > 0.0 {
            // A clip fade, not a mask: a mask isolates the transcript in a layer, which redraws
            // the whole window every frame.
            viewport = viewport.clip_fade_linear(0.0, layout.edge_fade, 0.0, layout.edge_fade);
        }
        let sweep_feathered = s.sweep();
        for (i, item) in s.items.iter().enumerate() {
            let y = layout.tops[i] - s.content_y;
            let h = layout.heights[i];
            let mut row = el()
                .key(format!("{key}/row/{i}"))
                .absolute(0.0, y)
                .size(vw, h)
                .frame_motion(row_anim(s.row_motion.get(i).copied().unwrap_or(RowMotion::Instant), s.animations()));
            if let Some(t) = s.seek_time(i) {
                let lens = self.lens.clone();
                let on_seek = self.on_seek.clone();
                row = row.cursor(Cursor::Pointer).on_press(move |st: &mut S, tx: &mut Tx| {
                    lens(st).resume();
                    if let Some(f) = &on_seek {
                        f(st, t, tx);
                    }
                    tx.animated();
                });
            }
            row = match &item.kind {
                ItemKind::Line => self.line_row(s, i, row, sweep_feathered),
                ItemKind::Break => self.break_row(s, i, row),
                ItemKind::Plain(line) => row.child(
                    text(if line.is_empty() { " " } else { line.as_str() })
                        .font(layout.fonts.plain_style())
                        .color(o.palette.on_surface_variant)
                        .align(Align::Center)
                        .wrap()
                        .w(vw)
                        .absolute(0.0, m::SPACING_S),
                ),
            };
            viewport = viewport.child(row);
        }
        let footer_y = layout.footer_top - s.content_y;
        viewport.child(self.credits(s).absolute(0.0, footer_y).w(vw).frame_motion(row_anim(s.motion, s.animations())))
    }

    fn line_row(&self, s: &LyricsViewState, i: usize, mut row: El, feathered: bool) -> El {
        let o = &s.options;
        let layout = s.layout.as_ref().expect("laid out");
        let [_, _, vw, _] = layout.viewport;
        let item = &s.items[i];
        let group = &s.prepared.lines[item.line];
        let clock = s.row_clock(i);
        let raw_clock = if s.holding.contains_key(&i) { s.now } else { clock };
        let lit = s.lit(i);
        let promoted = s.promoted(i);
        let live = (i as isize - s.centre_item).abs() <= 1;
        let following = s.following;
        let shrunk = s.synced && following && !promoted;
        let resting =
            o.palette.on_surface_variant.alpha(if s.synced && following { m::LINE_INACTIVE_ALPHA } else { 1.0 });
        let mv = item.mv as f32;
        let color_motion = if s.animations() { Spring::new(mv.max(0.05), 0.0) } else { Spring::NONE };
        let scale_anim: Anim = if s.animations() { Curve::tween(mv, track_easing()).into() } else { Anim::INSTANT };
        row = row.label(group.x.clone());
        for (pi, (pl, part)) in layout.parts[i].iter().zip(&group.parts).enumerate() {
            let timed = !part.w.is_empty();
            let sung = clock >= part.t;
            let part_lit = lit || (sung && clock < part.e);
            let accent = part_accent(s, part);
            let rest_color = if part_lit && following { accent.alpha(m::REST_ALPHA) } else { resting };
            let fill_color = if part_lit { accent } else { resting };
            let row_rest = if !timed && sung { fill_color } else { rest_color };
            let singing_backing = part.background && raw_clock >= part.t && raw_clock < part.e;
            let scale = if shrunk && !singing_backing { m::LINE_INACTIVE_SCALE } else { 1.0 };
            let rtl = model::is_rtl(&part.x);
            let style = if part.background { layout.fonts.background_style() } else { layout.fonts.lead_style() };
            let height = pl.rows.len() as f32 * pl.row_height;
            let mut part_el = el()
                .key(format!("{}/row/{i}/part/{pi}", o.key))
                .absolute(0.0, m::SPACING_S + pl.y)
                .size(vw, height)
                .scale(scale)
                .scale_motion(scale_anim);
            for (ri, r) in pl.rows.iter().enumerate() {
                let x = match (part.side, rtl) {
                    (0, _) => (vw - r.width) / 2.0,
                    (side, rtl) if (side < 0) != rtl => 0.0,
                    _ => vw - r.width,
                }
                .round();
                let mut cell = el().absolute(x, ri as f32 * pl.row_height).size(r.width, pl.row_height);
                let glyphs = |color: Color| {
                    text(r.text.clone())
                        .font(style)
                        .color(color)
                        .motion(color_motion)
                        .nowrap()
                        .size(r.width, pl.row_height)
                        .absolute(0.0, 0.0)
                };
                let sweep = s.sweeps.get(i).and_then(|p| p.get(pi)).and_then(|rows| rows.get(ri));
                match sweep {
                    Some(sweep) if timed && live && r.width > 0.0 => {
                        // Two copies of the row, each clipped to its side of the edge with a
                        // soft ramp over the lead; the clips follow the edge through `Live`
                        // widths, so a frame redraws only this row.
                        let feather = if feathered { sweep.lead } else { 0.0 };
                        let (start, end) = if rtl { (1.0, 0.0) } else { (0.0, 1.0) };
                        let side = |share: &rune::Live<f32>, anchor: f32, fade: [f32; 2], color: Color| {
                            el().absolute(0.0, 0.0)
                                .size(r.width, pl.row_height)
                                .origin(anchor, 0.5)
                                .live_w_frac(share)
                                .clip_fade_x_edges(fade[0], fade[1])
                                .child(glyphs(color))
                        };
                        let (lit_fade, rest_fade) =
                            if rtl { ([feather, 0.0], [0.0, feather]) } else { ([0.0, feather], [feather, 0.0]) };
                        cell = cell
                            .child(side(&sweep.rest, end, rest_fade, row_rest))
                            .child(side(&sweep.lit, start, lit_fade, fill_color));
                    }
                    _ => {
                        let color = if timed {
                            let edge = model::fill_edge(&r.segments, clock, false, 0.0);
                            if edge >= r.width - 0.5 { fill_color } else { row_rest }
                        } else {
                            row_rest
                        };
                        cell = cell.child(glyphs(color));
                    }
                }
                part_el = part_el.child(cell);
            }
            row = row.child(part_el);
        }
        row
    }

    fn break_row(&self, s: &LyricsViewState, i: usize, row: El) -> El {
        let o = &s.options;
        let layout = s.layout.as_ref().expect("laid out");
        let [_, _, vw, _] = layout.viewport;
        let item = &s.items[i];
        let size = layout.fonts.break_size;
        let lit = s.lit(i);
        let promoted = s.promoted(i);
        let following = s.following;
        let shrunk = s.synced && following && !promoted;
        let resting =
            o.palette.on_surface_variant.alpha(if s.synced && following { m::LINE_INACTIVE_ALPHA } else { 1.0 });
        let lead = s.accents.lead();
        let track = if following { lead.alpha(m::REST_ALPHA) } else { resting };
        let motion = if s.animations() { Spring::new((item.mv as f32).max(0.05), 0.0) } else { Spring::NONE };
        let scale_anim: Anim =
            if s.animations() { Curve::tween(item.mv as f32, track_easing()).into() } else { Anim::INSTANT };
        let moving = promoted && s.playing && s.animations();
        let progress = s.rings.get(&i).cloned().unwrap_or_else(|| rune::Live::new(0.0));
        // The ring drawn in its resting and its lit colours, dissolving from one to the other.
        let ring = |shown: bool, track: Color, wave: Color| {
            let (progress, time) = (progress.clone(), s.time.clone());
            rune::canvas_with_live(&s.shapes, move |[w, _], _, shape| {
                let phase = if moving { std::f32::consts::TAU * time.get().fract() } else { 0.0 };
                shapes::ring(shape, w, progress.get(), phase, track, wave)
            })
            .size(size, size)
            .absolute(0.0, 0.0)
            .opacity(if shown { 1.0 } else { 0.0 })
            .opacity_motion(motion)
        };
        row.label("Instrumental").child(
            el().key(format!("{}/row/{i}/ring", o.key))
                .absolute(((vw - size) / 2.0).round(), m::SPACING_S)
                .size(size, size)
                .scale(if shrunk { m::LINE_INACTIVE_SCALE } else { 1.0 })
                .scale_motion(scale_anim)
                .dissolve()
                .child(ring(!lit, resting, resting))
                .child(ring(lit, track, lead)),
        )
    }

    fn credits(&self, s: &LyricsViewState) -> El {
        let o = &s.options;
        let a = &s.attribution;
        let style = TextStyle::new(m::FONT_SIZE_SMALL, 400.0);
        let link = |label: String, url: &str, tip: &str| {
            let mut t = text(label).font(style).color(o.palette.outline).nowrap().truncate();
            if !url.is_empty() {
                let url = url.to_string();
                t = t
                    .cursor(Cursor::Pointer)
                    .role("link")
                    .help(if tip.is_empty() { url.clone() } else { tip.to_string() })
                    .on_press(move |_: &mut S, tx: &mut Tx| {
                        let _ = tx.open_url(&url);
                    });
            }
            t
        };
        let mut row =
            el().key(format!("{}/credits", o.key)).justify_center().items_center().gap(m::SPACING_XS).pt(m::SPACING_M);
        if !a.name.is_empty() {
            row = row.child(link(a.name.clone(), &a.url, if a.text.is_empty() { &a.url } else { &a.text }));
        }
        if !a.contributor.is_empty() {
            row = row.child(text("·").font(style).color(o.palette.outline)).child(link(
                format!("by {}", a.contributor),
                &a.contributor_url,
                &a.contributor_url,
            ));
        }
        row
    }

    fn sources_menu(
        &self,
        s: &LyricsViewState,
        k: &Kit,
        layer: &mut Vec<El>,
        list: OnTx<S>,
        choose: OnChoose<S>,
    ) -> El {
        let o = &s.options;
        let key = o.key;
        let [w0, _] = s.layout.as_ref().map_or([0.0; 2], |l| l.size);
        let size = 28.0;
        let lens = self.lens.clone();
        let trigger = el()
            .key(format!("{key}/sources"))
            .role("button")
            .label("Lyrics sources")
            .help("Lyrics sources")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .size(size, size)
            .radius(size / 2.0)
            .center()
            .hover_fill(o.palette.outline.alpha(0.16))
            .on_press(move |st: &mut S, tx: &mut Tx| {
                let state = lens(st);
                state.menu_open = !state.menu_open;
                if state.menu_open {
                    list(st, tx);
                }
            })
            .child(icon(&SOURCES_ICON, 18.0).color(o.palette.outline));
        let lens = self.lens.clone();
        let mut menu = Menu::new(format!("{key}/sources-menu"))
            .trigger(trigger)
            .open(s.menu_open)
            .label("Lyrics source")
            .min_width(240.0)
            .on_close(move |st: &mut S| lens(st).menu_open = false);
        match &s.choices {
            None => menu = menu.item(MenuItem::new("Loading…").description("Asking every source")),
            Some(choices) if choices.is_empty() => menu = menu.item(MenuItem::new("No results")),
            Some(choices) => {
                let chosen =
                    if choices.iter().any(|c| c.source == s.chosen) { s.chosen.clone() } else { Provider::default() };
                let entries = std::iter::once(None).chain(choices.iter().map(Some));
                for choice in entries {
                    let source = choice.map(|c| c.source.clone()).unwrap_or_default();
                    let (title, subtitle) = match choice {
                        None => {
                            let shown = choices.iter().find(|c| c.source == s.source);
                            let sub = if !chosen.is_empty() {
                                String::new()
                            } else if let Some(shown) = shown {
                                format!("{} · {}", source_title(shown), precision(shown))
                            } else {
                                s.attribution.name.clone()
                            };
                            ("Auto".to_string(), sub)
                        }
                        Some(c) => (source_title(c), precision(c).to_string()),
                    };
                    let mut entry = MenuItem::new(title).checked(source == chosen).icon(match choice {
                        None => &AUTO_ICON,
                        Some(c) if c.source == Provider::SIDECAR => &FILE_ICON,
                        Some(_) => &SOURCES_ICON,
                    });
                    if !subtitle.is_empty() {
                        entry = entry.description(subtitle);
                    }
                    if let Some(problem) = choice.and_then(|c| c.problem) {
                        entry = entry.badge(match problem {
                            crate::Problem::Length => "Different length",
                            crate::Problem::Overrun => "Runs past the end",
                        });
                    }
                    let choose = choose.clone();
                    let lens = self.lens.clone();
                    entry = entry.on_select_tx(move |st: &mut S, tx: &mut Tx| {
                        let state = lens(st);
                        state.menu_open = false;
                        state.chosen = source.clone();
                        choose(st, source.clone(), tx);
                    });
                    menu = menu.item(entry);
                }
            }
        }
        menu.build(k, layer).absolute(w0 - m::SPACING_S - size, m::SPACING_S)
    }
}

/// The lyrics view without a sources menu: `lyrics_view(&s.lyrics, |s| &mut s.lyrics, seek)`.
pub fn lyrics_view<S: 'static>(
    state: &LyricsViewState,
    k: &Kit,
    lens: impl for<'a> Fn(&'a mut S) -> &'a mut LyricsViewState + 'static,
    on_seek: impl Fn(&mut S, f64) + Clone + 'static,
) -> El {
    let mut layer = Vec::new();
    LyricsView::new(lens).on_seek(move |s: &mut S, t, _: &mut Tx| on_seek(s, t)).build(state, k, &mut layer)
}

fn source_title(choice: &Choice) -> String {
    match choice.source.as_str() {
        "sidecar" => "Local".into(),
        "betterlyrics" => "Better Lyrics".into(),
        "unison" => "Unison".into(),
        "lyricsplus" => "LyricsPlus".into(),
        "kugou" => "KuGou".into(),
        "lrclib" => "LRCLIB".into(),
        "youtubemusic" => "YouTube Music".into(),
        other if !choice.attribution.name.is_empty() => {
            let _ = other;
            choice.attribution.name.clone()
        }
        other => other.to_string(),
    }
}

fn precision(choice: &Choice) -> &'static str {
    if choice.instrumental {
        return "Instrumental";
    }
    match choice.sync {
        Sync::Word => "Word synced",
        Sync::Line => "Line synced",
        Sync::None => "Unsynced",
    }
}

fn part_accent(s: &LyricsViewState, part: &Part) -> Color {
    if part.chorus {
        s.accents.group
    } else if part.side != 0 {
        s.accents.lyrics[part.voice_index % s.accents.lyrics.len()]
    } else {
        s.accents.lead()
    }
}

fn track_easing() -> Easing {
    let (x1, y1, x2, y2) = m::TRACK_CURVE;
    Easing::cubic(x1, y1, x2, y2)
}

fn row_anim(motion: RowMotion, animations: bool) -> Anim {
    if !animations {
        return Anim::INSTANT;
    }
    match motion {
        RowMotion::Instant => Anim::INSTANT,
        RowMotion::Push { duration, delay } => Curve::tween(duration.max(0.01), track_easing()).delay(delay),
        RowMotion::Spring => Spring::new(m::SCROLL_SPRING_DURATION, 0.0).into(),
    }
}

/// Arrow, page and Home/End keys browse the lyrics (`Keys.onPressed`).
fn key_scroll(state: &mut LyricsViewState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(layout) = &state.layout else { return false };
    let page = layout.viewport[3];
    let max = layout.max_scroll();
    match ev.key {
        Key::Up => state.scroll_by(-m::LIST_ITEM_HEIGHT),
        Key::Down => state.scroll_by(m::LIST_ITEM_HEIGHT),
        Key::PageUp => state.scroll_by(-page),
        Key::PageDown => state.scroll_by(page),
        Key::Home => state.scroll_to(0.0),
        Key::End => state.scroll_to(max),
        _ => return false,
    }
    tx.instant();
    true
}
