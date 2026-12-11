//! [`LyricsViewState`]: what the lyrics view shows and where it is. The playback side ports
//! dux-connect's `LyricsController` (the clock anchor, `resync` at every cue, the lead-in that
//! follows the next line early, seeks told apart from drift); the scrolling side ports
//! `LyricsOverlay` (the centred line, the backstep slack, follow with staggered pushes or a
//! spring, browsing and resuming) and `LyricsLine` (lingering and held lines).

use std::collections::HashMap;

use prune_core::PositionClock;
use rune::{Live, LiveRev, TextStyle, Tx};

use super::accent::{Accents, Palette};
use super::metrics as m;
use super::model::{self, Item, ItemKind, PartLayout, Prepared};
use crate::{Attribution, Choice, LyricsResult, Provider};

/// How the view is configured. Keep one in the state with [`LyricsViewState::set_options`].
#[derive(Clone, Debug, PartialEq)]
pub struct LyricsViewOptions {
    pub palette: Palette,
    /// Word sweeps glide (dux's `smoothLyrics`); off, words light at once.
    pub smooth: bool,
    /// Reduce motion: no sweeps, pushes or springs; lines land in place.
    pub reduced_motion: bool,
    /// The background's corner radius.
    pub radius: f32,
    /// Lines can be clicked to seek.
    pub seekable: bool,
    /// Prefix of every element key the view mounts, so two views can share a window.
    pub key: &'static str,
}

impl Default for LyricsViewOptions {
    fn default() -> Self {
        LyricsViewOptions {
            palette: Palette::dark(),
            smooth: true,
            reduced_motion: false,
            radius: 16.0,
            seekable: true,
            key: "lyrics",
        }
    }
}

/// Where the lyrics for the current track stand.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum LyricsStatus {
    /// No track.
    #[default]
    Idle,
    /// A lookup is running.
    Loading,
    /// No source has lyrics ("No results").
    NotFound,
    /// The lookup failed ("Unavailable", with Retry).
    Error(String),
    /// A track without vocals ("Instrumental").
    Instrumental,
    /// Lyrics to show.
    Ready,
}

/// How rows move to their new place in this commit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RowMotion {
    Instant,
    /// The staggered catch-up: the row's own move, after `delay`.
    Push {
        duration: f32,
        delay: f32,
    },
    /// A seek further than a view: every row on the scroll spring.
    Spring,
}

/// One wrapped row's sweep, as shares of its width: how much of it the lit copy shows (up to
/// the edge, plus the soft lead after it) and how much the resting copy shows (from the edge).
pub(crate) struct Sweep {
    pub lit: Live<f32>,
    pub rest: Live<f32>,
    pub segments: Vec<model::Segment>,
    pub width: f32,
    pub lead: f32,
    pub timed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Fonts {
    pub lead: f32,
    pub background: f32,
    pub lead_line: f32,
    pub background_line: f32,
    pub small_line: f32,
    pub break_size: f32,
}

impl Fonts {
    pub fn lead_style(&self) -> TextStyle {
        TextStyle::new(self.lead, m::FONT_WEIGHT_BOLD)
    }
    pub fn background_style(&self) -> TextStyle {
        TextStyle::new(self.background, m::FONT_WEIGHT_MEDIUM)
    }
    pub fn plain_style(&self) -> TextStyle {
        TextStyle::new(self.lead, m::FONT_WEIGHT_MEDIUM)
    }
}

/// Where everything sits, for one view size.
#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
    /// The whole view, from `on_layout`.
    pub size: [f32; 2],
    /// The scrolling viewport inside it: `[x, y, w, h]` from the view's top-left.
    pub viewport: [f32; 4],
    pub heading: bool,
    pub compact: bool,
    pub fonts: Fonts,
    #[allow(dead_code)]
    pub end_padding: f32,
    pub edge_fade: f32,
    /// Per item: its parts' layouts (empty for breaks and plain lines), height and top.
    pub parts: Vec<Vec<PartLayout>>,
    pub heights: Vec<f32>,
    pub tops: Vec<f32>,
    pub footer_top: f32,
    #[allow(dead_code)]
    pub footer_height: f32,
    pub content_height: f32,
}

impl Layout {
    pub fn max_scroll(&self) -> f32 {
        (self.content_height - self.viewport[3]).max(0.0)
    }
}

/// The lyrics view's state. Own one per view in the app state, feed it lyrics with
/// [`Self::set_result`], call [`Self::poll`] from the app's `poll` every frame, and build the view
/// with [`super::LyricsView`].
pub struct LyricsViewState {
    pub(crate) options: LyricsViewOptions,
    pub(crate) accents: Accents,
    pub(crate) status: LyricsStatus,
    pub(crate) track: String,
    /// Track length in whole seconds, 0 when unknown.
    pub(crate) duration: f64,
    pub(crate) source: Provider,
    pub(crate) attribution: Attribution,
    pub(crate) prepared: Prepared,
    pub(crate) plain_lines: Vec<String>,
    pub(crate) synced: bool,
    pub(crate) items: Vec<Item>,

    // Playback (LyricsController).
    anchor: Option<PositionClock>,
    pub(crate) playing: bool,
    pub(crate) sample_time: f64,
    pub(crate) now: f64,
    follow_index: isize,
    jumping: bool,
    tick_due: Option<f64>,
    pub(crate) loading_since: Option<f64>,

    // Scrolling (LyricsOverlay).
    pub(crate) layout: Option<Layout>,
    pub(crate) centre_item: isize,
    centre_time: f64,
    pub(crate) following: bool,
    pub(crate) content_y: f32,
    pushed_item: isize,
    follow_request: Option<bool>,
    spring_until: f64,
    pub(crate) motion: RowMotion,
    pub(crate) row_motion: Vec<RowMotion>,

    // Rows (LyricsLine).
    pub(crate) lingering: HashMap<usize, f64>,
    pub(crate) holding: HashMap<usize, f64>,
    /// Per item, per part, per row.
    pub(crate) sweeps: Vec<Vec<Vec<Sweep>>>,
    /// Per break item, its ring's progress.
    pub(crate) rings: HashMap<usize, Live<f32>>,
    ring_resets: Vec<(f64, Live<f32>)>,
    /// Bumped when a ring or the loading indicator has to be drawn again.
    pub(crate) shapes: LiveRev,
    /// The clock the moving shapes are drawn at.
    pub(crate) time: Live<f32>,
    shapes_drawn: u64,
    visual: u64,
    pub(crate) clock_t: f64,

    // Sources.
    pub(crate) menu_open: bool,
    pub(crate) choices: Option<Vec<Choice>>,
    pub(crate) chosen: Provider,
}

impl Default for LyricsViewState {
    fn default() -> Self {
        LyricsViewState::new(LyricsViewOptions::default())
    }
}

impl LyricsViewState {
    pub fn new(options: LyricsViewOptions) -> Self {
        LyricsViewState {
            accents: Accents::from_palette(&options.palette),
            options,
            status: LyricsStatus::Idle,
            track: String::new(),
            duration: 0.0,
            source: Provider::default(),
            attribution: Attribution::default(),
            prepared: Prepared::default(),
            plain_lines: Vec::new(),
            synced: false,
            items: Vec::new(),
            anchor: None,
            playing: false,
            sample_time: 0.0,
            now: 0.0,
            follow_index: -1,
            jumping: false,
            tick_due: None,
            loading_since: None,
            layout: None,
            centre_item: -1,
            centre_time: f64::NEG_INFINITY,
            following: true,
            content_y: 0.0,
            pushed_item: -1,
            follow_request: None,
            spring_until: f64::NEG_INFINITY,
            motion: RowMotion::Instant,
            row_motion: Vec::new(),
            lingering: HashMap::new(),
            holding: HashMap::new(),
            sweeps: Vec::new(),
            rings: HashMap::new(),
            ring_resets: Vec::new(),
            shapes: LiveRev::new(),
            time: Live::new(0.0),
            shapes_drawn: 0,
            visual: 0,
            clock_t: 0.0,
            menu_open: false,
            choices: None,
            chosen: Provider::default(),
        }
    }

    pub fn options(&self) -> &LyricsViewOptions {
        &self.options
    }

    /// New options (palette, smooth sweeps, reduced motion…). Relays the view out.
    pub fn set_options(&mut self, options: LyricsViewOptions) {
        if self.options.palette != options.palette && !self.accents.from_art {
            self.accents = Accents::from_palette(&options.palette);
        }
        self.options = options;
        self.relayout();
    }

    /// The colours, usually [`Accents::from_art`] for the track's cover.
    pub fn set_accents(&mut self, accents: Accents) {
        self.accents = accents;
    }

    pub fn accents(&self) -> &Accents {
        &self.accents
    }

    pub fn status(&self) -> &LyricsStatus {
        &self.status
    }

    /// Whether playback is being followed (false while the user browses).
    pub fn following(&self) -> bool {
        self.following
    }

    /// The source shown, as [`crate::Client::choose`] names it.
    pub fn source(&self) -> &Provider {
        &self.source
    }

    /// A new track: `key` identifies it (title/artist/album/length), `duration` in seconds (0
    /// unknown). Lyrics clear, the view returns to the top and follows again, and the status is
    /// `Loading` until [`Self::set_result`].
    pub fn set_track(&mut self, key: impl Into<String>, duration: f64) {
        let key = key.into();
        if key == self.track {
            return;
        }
        self.track = key;
        self.duration = duration.max(0.0).round();
        self.clear();
        self.status = LyricsStatus::Loading;
        self.loading_since = None;
        self.following = true;
        self.content_y = 0.0;
        self.choices = None;
        self.chosen = Provider::default();
        self.menu_open = false;
    }

    /// Back to no track.
    pub fn reset(&mut self) {
        self.track.clear();
        self.clear();
        self.status = LyricsStatus::Idle;
    }

    /// Marks a lookup running for the current track (shows the loading indicator).
    pub fn set_loading(&mut self) {
        if self.status != LyricsStatus::Ready {
            self.status = LyricsStatus::Loading;
        }
    }

    fn clear(&mut self) {
        self.prepared = Prepared::default();
        self.plain_lines.clear();
        self.synced = false;
        self.items.clear();
        self.source = Provider::default();
        self.attribution = Attribution::default();
        self.centre_item = -1;
        self.centre_time = f64::NEG_INFINITY;
        self.pushed_item = -1;
        self.follow_index = -1;
        self.lingering.clear();
        self.holding.clear();
        self.sweeps.clear();
        self.rings.clear();
        self.ring_resets.clear();
        self.row_motion.clear();
        self.tick_due = None;
    }

    /// A lookup's answer for the current track (`LyricsController.receive`).
    pub fn set_result(&mut self, result: Result<&LyricsResult, String>) {
        let result = match result {
            Err(error) => {
                self.clear();
                self.status = LyricsStatus::Error(error);
                return;
            }
            Ok(result) => result,
        };
        let found =
            result.found && (result.instrumental || !result.synced.is_empty() || !result.plain.trim().is_empty());
        self.clear();
        if !found {
            self.status = LyricsStatus::NotFound;
            return;
        }
        self.source = result.source.clone();
        if result.instrumental {
            self.status = LyricsStatus::Instrumental;
            return;
        }
        self.prepared = model::prepare_lines(&result.synced, &result.voices, self.duration);
        self.synced = !self.prepared.lines.is_empty();
        self.plain_lines = result.plain.trim().split('\n').map(str::to_string).collect();
        if !self.synced && !self.plain_lines.iter().any(|l| !l.trim().is_empty()) {
            self.status = LyricsStatus::NotFound;
            return;
        }
        self.attribution = result.attribution.clone();
        self.status = LyricsStatus::Ready;
        self.items = if self.synced {
            model::build_items(&self.prepared.lines, m::BREAK_GAP)
        } else {
            model::plain_items(&self.plain_lines)
        };
        self.rings =
            self.items.iter().enumerate().filter(|(_, i)| i.is_break()).map(|(i, _)| (i, Live::new(0.0))).collect();
        self.row_motion = vec![RowMotion::Instant; self.items.len()];
        self.relayout();
        let at = self.anchor.map_or(0.0, |c| c.now());
        self.jumping = true;
        self.resync(at);
        self.centre_item = self.tracked_centre();
        self.jumping = false;
        self.request_follow(false);
    }

    /// The source list for the menu ([`crate::Client::choices`] and [`crate::Client::chosen`]);
    /// `None` shows "Loading…".
    pub fn set_choices(&mut self, choices: Option<Vec<Choice>>, chosen: Option<Provider>) {
        self.choices = choices;
        self.chosen = chosen.unwrap_or_default();
    }

    pub fn menu_open(&self) -> bool {
        self.menu_open
    }

    pub fn set_menu_open(&mut self, open: bool) {
        self.menu_open = open;
    }

    pub(crate) fn ready(&self) -> bool {
        self.status == LyricsStatus::Ready
    }

    pub(crate) fn animations(&self) -> bool {
        !self.options.reduced_motion
    }

    pub(crate) fn sweep(&self) -> bool {
        self.options.smooth && self.animations()
    }

    /// The view's size, from its `on_layout`. Returns whether anything moved.
    pub(crate) fn set_size(&mut self, size: [f32; 2]) -> bool {
        if self.layout.as_ref().is_some_and(|l| (l.size[0] - size[0]).abs() < 0.5 && (l.size[1] - size[1]).abs() < 0.5)
        {
            return false;
        }
        self.layout = Some(Layout { size, ..Default::default() });
        self.relayout();
        true
    }

    /// Wraps every line for the current size and fonts (`partLayouts` / `rowHeight`).
    fn relayout(&mut self) {
        let Some(size) = self.layout.as_ref().map(|l| l.size) else { return };
        let [w0, h0] = size;
        let r = self.options.radius;
        let shape_inset = (r.min(w0 / 2.0).min(h0 / 2.0) * (1.0 - std::f32::consts::FRAC_1_SQRT_2)).ceil();
        let margin = (shape_inset - m::SPACING_M).max(0.0);
        let content = [margin, margin, (w0 - 2.0 * margin).max(0.0), (h0 - 2.0 * margin).max(0.0)];
        let compact = content[3] < m::LIST_ITEM_TWO_LINE_HEIGHT * 2.0;
        let unsynced = self.ready() && !self.synced;
        let heading = unsynced && !compact;
        let small_line = line_height(TextStyle::new(m::FONT_SIZE_SMALL, 400.0));
        let top = content[1] + if heading { m::SPACING_M + small_line } else { 0.0 } + m::SPACING_M;
        let viewport = [
            content[0] + m::SPACING_M,
            top,
            (content[2] - 2.0 * m::SPACING_M).max(1.0),
            (content[1] + content[3] - m::SPACING_M - top).max(1.0),
        ];
        let [_, _, vw, vh] = viewport;
        let lead = m::FONT_SIZE_X_LARGE
            .max(m::FONT_SIZE_DISPLAY.min(vh / m::LEAD_HEIGHT_DIVISOR).min(vw / m::LEAD_WIDTH_DIVISOR))
            .round();
        let background = (lead * m::FONT_SIZE_LARGE / m::FONT_SIZE_X_LARGE).round();
        let mut fonts = Fonts {
            lead,
            background,
            small_line,
            break_size: (lead * m::BREAK_INDICATOR_SCALE).round(),
            ..Default::default()
        };
        fonts.lead_line = line_height(fonts.lead_style());
        fonts.background_line = line_height(fonts.background_style());
        let lead_style = fonts.lead_style();
        let background_style = fonts.background_style();
        let lead_measure = |t: &str| advance(t, lead_style);
        let background_measure = |t: &str| advance(t, background_style);
        let end_padding = if self.synced {
            (vh / 2.0 - (fonts.lead_line.ceil() + m::SPACING_S * 2.0) / 2.0).max(0.0)
        } else {
            m::SPACING_S
        };
        let mut parts = Vec::with_capacity(self.items.len());
        let mut heights = Vec::with_capacity(self.items.len());
        let mut tops = Vec::with_capacity(self.items.len());
        let mut sweeps = Vec::with_capacity(self.items.len());
        let mut y = end_padding;
        for item in &self.items {
            let (layouts, inner) = match &item.kind {
                ItemKind::Line => {
                    let group = &self.prepared.lines[item.line];
                    let layouts = model::part_layouts(
                        &group.parts,
                        vw,
                        (&lead_measure, fonts.lead_line),
                        (&background_measure, fonts.background_line),
                        m::SPACING_XS,
                    );
                    let height = model::layouts_height(&layouts, m::SPACING_XS);
                    (layouts, height)
                }
                ItemKind::Break => (Vec::new(), fonts.break_size),
                ItemKind::Plain(text) => {
                    let text = if text.is_empty() { " " } else { text.as_str() };
                    (Vec::new(), rune::text::measure(text, &[], fonts.plain_style(), Some(vw)).1.ceil())
                }
            };
            let height = inner + m::SPACING_S * 2.0;
            let item_sweeps = match &item.kind {
                ItemKind::Line => {
                    let group = &self.prepared.lines[item.line];
                    layouts
                        .iter()
                        .zip(&group.parts)
                        .map(|(layout, part)| {
                            layout
                                .rows
                                .iter()
                                .map(|row| Sweep {
                                    lit: Live::new(0.0),
                                    rest: Live::new(1.0),
                                    segments: row.segments.clone(),
                                    width: row.width,
                                    lead: if self.options.smooth && !self.options.reduced_motion {
                                        layout.row_height * m::SWEEP_LEAD
                                    } else {
                                        0.0
                                    },
                                    timed: !part.w.is_empty(),
                                })
                                .collect()
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
            parts.push(layouts);
            heights.push(height);
            tops.push(y);
            sweeps.push(item_sweeps);
            y += height;
        }
        let credit = if self.attribution.name.is_empty() { 0.0 } else { small_line };
        let footer_height = end_padding.max(credit + m::SPACING_M * 2.0);
        let footer_top = y;
        let content_height = y + footer_height;
        let edge_fade = (vh * m::EDGE_FADE_RATIO).min(m::EDGE_FADE_MAX);
        self.layout = Some(Layout {
            size,
            viewport,
            heading,
            compact,
            fonts,
            end_padding,
            edge_fade,
            parts,
            heights,
            tops,
            footer_top,
            footer_height,
            content_height,
        });
        self.sweeps = sweeps;
        self.update_edges();
        self.request_follow(false);
    }

    /// The scroll offset that centres item `index` (`centreOffset`).
    fn centre_offset(&self, index: usize) -> f32 {
        let Some(layout) = &self.layout else { return 0.0 };
        let (Some(top), Some(height)) = (layout.tops.get(index), layout.heights.get(index)) else {
            return self.content_y;
        };
        top + height / 2.0 - layout.viewport[3] / 2.0
    }

    fn tracked_centre(&self) -> isize {
        if !self.synced || self.items.is_empty() {
            return -1;
        }
        model::centre_item(&self.items, self.sample_time, self.follow_index) as isize
    }

    /// `LyricsController.resync`: indexes at `at`, the lead-in, and the next cue to wake at.
    fn resync(&mut self, at: f64) {
        self.tick_due = None;
        if !self.synced {
            return;
        }
        self.sample_time = at;
        let lines = &self.prepared.lines;
        let active = model::index_for(at, |i| lines[i].t, lines.len());
        let upcoming = lines.get((active + 1) as usize);
        let lead_in = upcoming.map_or(f64::INFINITY, |u| u.t - u.mv * m::LINE_LEAD_IN);
        self.follow_index = if at >= lead_in { active + 1 } else { active };
        let cues = &self.prepared.cue_times;
        let next_cue =
            cues.get((model::index_for(at, |i| cues[i], cues.len()) + 1) as usize).copied().unwrap_or(f64::INFINITY);
        let next = next_cue.min(if lead_in > at { lead_in } else { f64::INFINITY });
        let rate = self.anchor.map_or(0.0, |c| c.rate);
        if self.playing && rate > 0.0 && next.is_finite() {
            self.tick_due = Some(self.clock_t + ((next - at) / rate).max(0.001));
        }
        self.track_centre();
    }

    /// `onTrackedCentreChanged`: moves the centre, unless the clock just stepped back a little.
    fn track_centre(&mut self) {
        let tracked = self.tracked_centre();
        if tracked == self.centre_item {
            return;
        }
        let backstep = self.synced && tracked >= 0 && tracked == self.centre_item - 1;
        if backstep
            && self.sample_time < self.centre_time
            && self.centre_time - self.sample_time < m::FOLLOW_BACKSTEP_SLACK
        {
            return;
        }
        let previous = self.centre_item;
        self.centre_time = self.sample_time;
        self.centre_item = tracked;
        if previous >= 0 {
            self.promoted_changed(previous as usize, false);
        }
        if tracked >= 0 {
            self.promoted_changed(tracked as usize, true);
        }
        self.request_follow(true);
    }

    /// `LyricsLine.onPromotedChanged`.
    fn promoted_changed(&mut self, item: usize, promoted: bool) {
        self.lingering.remove(&item);
        self.holding.remove(&item);
        if promoted {
            return;
        }
        let mv = self.items.get(item).map_or(m::MOVE_MIN, |i| i.mv);
        if self.jumping {
            self.holding.insert(item, self.clock_t + mv);
            if let Some(ring) = self.rings.get(&item) {
                ring.set(0.0);
            }
        } else {
            self.lingering.insert(item, self.clock_t + m::LINE_LINGER);
        }
    }

    fn request_follow(&mut self, animate: bool) {
        let pending = self.follow_request.unwrap_or(true);
        self.follow_request = Some(animate && pending);
    }

    /// `followCurrent`: snap the view to the centred line and let every row catch up after it,
    /// nearest first; a jump further than a view scrolls on the spring instead.
    fn follow_current(&mut self, animate: bool) -> bool {
        let animate = animate && self.animations() && self.pushed_item >= 0;
        let Some(layout) = &self.layout else { return false };
        if !self.ready() || !self.synced || !self.following || self.items.is_empty() {
            return false;
        }
        let height = layout.viewport[3];
        let centre = self.centre_item.max(0);
        let jump = (centre - self.pushed_item).abs() > 1;
        self.pushed_item = centre;
        let target = self.centre_offset(centre as usize).round();
        let delta = target - self.content_y;
        if self.clock_t < self.spring_until && animate {
            // A scroll on its way bends towards the new line (Rune's springs keep their velocity).
            self.content_y = target;
            self.set_motion(RowMotion::Spring);
            self.spring_until = self.clock_t + 1.0;
            return true;
        }
        if delta == 0.0 {
            return false;
        }
        self.content_y = target;
        if !animate {
            self.set_motion(RowMotion::Instant);
            return true;
        }
        if delta.abs() > height {
            self.set_motion(RowMotion::Spring);
            self.spring_until = self.clock_t + 1.0;
            return true;
        }
        self.motion = RowMotion::Push { duration: 0.0, delay: 0.0 };
        for (i, item) in self.items.iter().enumerate() {
            let lag = (centre - i as isize).unsigned_abs();
            let delay = if jump { 0.0 } else { lag.min(m::TRACK_MAX_PUSH) as f64 * item.mv * m::TRACK_PUSH_SHARE };
            self.row_motion[i] = RowMotion::Push { duration: item.mv as f32, delay: delay as f32 };
        }
        true
    }

    fn set_motion(&mut self, motion: RowMotion) {
        self.motion = motion;
        self.row_motion.fill(motion);
    }

    /// Stops following playback (a wheel, a drag or a key scrolled the view).
    pub(crate) fn browse(&mut self) {
        self.following = false;
        self.spring_until = f64::NEG_INFINITY;
        self.set_motion(RowMotion::Instant);
    }

    /// Follows playback again ("Follow playback", or a line was clicked).
    pub fn resume(&mut self) {
        self.following = true;
        self.request_follow(true);
    }

    /// Scrolls by `dy` points while browsing (positive shows later lines).
    pub(crate) fn scroll_by(&mut self, dy: f32) {
        self.browse();
        let max = self.layout.as_ref().map_or(0.0, Layout::max_scroll);
        self.content_y = (self.content_y + dy).clamp(0.0, max);
    }

    pub(crate) fn scroll_to(&mut self, y: f32) {
        self.browse();
        let max = self.layout.as_ref().map_or(0.0, Layout::max_scroll);
        self.content_y = y.clamp(0.0, max);
    }

    /// The time a click on item `index` seeks to, when lines can seek (`seekToLine`).
    pub(crate) fn seek_time(&self, index: usize) -> Option<f64> {
        if !self.synced || !self.options.seekable || self.duration <= 0.0 {
            return None;
        }
        let item = self.items.get(index)?;
        let t = if item.is_break() { item.t } else { self.prepared.lines.get(item.line)?.t };
        t.is_finite().then(|| t.min(self.duration * 0.99).max(0.1))
    }

    /// The playback time a row shows: the live clock around the centre, before it sung (∞),
    /// after it unsung (-1), and -1 while a line left by a seek fades.
    pub(crate) fn row_clock(&self, index: usize) -> f64 {
        if !self.synced {
            return -1.0;
        }
        if self.holding.contains_key(&index) {
            return -1.0;
        }
        let centre = self.centre_item;
        if (index as isize - centre).abs() <= 1 {
            self.now
        } else if (index as isize) < centre {
            f64::INFINITY
        } else {
            -1.0
        }
    }

    pub(crate) fn promoted(&self, index: usize) -> bool {
        self.synced && index as isize == self.centre_item
    }

    pub(crate) fn lit(&self, index: usize) -> bool {
        self.promoted(index) || self.lingering.contains_key(&index)
    }

    /// Whether the frame clock has to run: the centre is a break or a line with words to sweep.
    pub(crate) fn needs_clock(&self) -> bool {
        if !self.playing || !self.ready() || !self.synced || self.centre_item < 0 {
            return false;
        }
        let Some(item) = self.items.get(self.centre_item as usize) else { return false };
        match item.kind {
            ItemKind::Break => true,
            ItemKind::Line => self.sweep() && self.prepared.lines[item.line].parts.iter().any(|p| !p.w.is_empty()),
            ItemKind::Plain(_) => false,
        }
    }

    /// Every frame: the sweep edges and ring progress of the rows around the centre.
    fn update_edges(&mut self) {
        let sweep = self.sweep();
        let centre = self.centre_item;
        for (i, parts) in self.sweeps.iter().enumerate() {
            if (i as isize - centre).abs() > 1 {
                continue;
            }
            let clock = self.row_clock(i);
            for rows in parts {
                for row in rows {
                    if !row.timed || row.width <= 0.0 {
                        continue;
                    }
                    let edge = if sweep {
                        model::smooth_edge(&row.segments, clock, row.lead, m::SWEEP_WINDOW)
                    } else {
                        model::fill_edge(&row.segments, clock, false, 0.0)
                    };
                    let edge = (edge / row.width).min(1.0);
                    row.lit.set(edge + if sweep { row.lead / row.width } else { 0.0 });
                    row.rest.set(1.0 - edge);
                }
            }
        }
        for (&i, ring) in &self.rings {
            let Some(item) = self.items.get(i) else { continue };
            if self.lit(i) && !self.holding.contains_key(&i) {
                let clock = self.row_clock(i);
                ring.set(((clock - item.t) / (item.e - item.t)).clamp(0.0, 1.0) as f32);
            }
        }
        self.update_shapes();
    }

    /// The centre is a break whose wave drifts.
    pub(crate) fn ring_moving(&self) -> bool {
        self.playing
            && self.animations()
            && self.synced
            && self.centre_item >= 0
            && self.items.get(self.centre_item as usize).is_some_and(model::Item::is_break)
    }

    /// Asks the rings and the loading indicator to draw again when what they show moved.
    fn update_shapes(&mut self) {
        use std::hash::{Hash, Hasher};
        let clocked = self.ring_moving() || self.status == LyricsStatus::Loading;
        if clocked {
            self.time.set(self.clock_t as f32);
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut rings: Vec<_> = self.rings.iter().map(|(i, r)| (*i, r.get().to_bits())).collect();
        rings.sort_unstable();
        rings.hash(&mut h);
        clocked.then(|| self.time.get().to_bits()).hash(&mut h);
        let key = h.finish();
        if key != self.shapes_drawn {
            self.shapes_drawn = key;
            self.shapes.bump();
        }
    }

    /// A hash of everything the view draws differently between cues, so a word tick that changes
    /// nothing but edges doesn't rebuild the view.
    fn visual_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.centre_item.hash(&mut h);
        self.following.hash(&mut h);
        self.content_y.to_bits().hash(&mut h);
        self.playing.hash(&mut h);
        self.needs_clock().hash(&mut h);
        let mut lingering: Vec<_> = self.lingering.keys().collect();
        lingering.sort();
        lingering.hash(&mut h);
        let mut holding: Vec<_> = self.holding.keys().collect();
        holding.sort();
        holding.hash(&mut h);
        let centre = self.centre_item;
        for i in (centre - 1).max(0)..=(centre + 1) {
            let i = i as usize;
            let Some(item) = self.items.get(i) else { continue };
            if let ItemKind::Line = item.kind {
                let clock = self.row_clock(i);
                for part in &self.prepared.lines[item.line].parts {
                    let sung = clock >= part.t;
                    (sung, sung && clock < part.e).hash(&mut h);
                }
            }
        }
        h.finish()
    }

    /// Call from the app's `poll` every frame with the player's clock. Returns true when the view
    /// has to be rebuilt; the word sweeps move through `Live` values without one.
    pub fn poll(&mut self, clock: &PositionClock, tx: &mut Tx) -> bool {
        self.clock_t = tx.clock();
        let before = self.visual;
        let mut changed = false;

        // A new clock sample: a seek when it lands away from where the old one said
        // (`updatePlaybackClock`), else just a resync.
        if self.anchor != Some(*clock) {
            let predicted = self.anchor.map(|a| a.now());
            let playing = clock.rate > 0.0;
            let toggled = playing != self.playing;
            self.anchor = Some(*clock);
            self.playing = playing;
            let at = clock.now();
            if !toggled && predicted.is_some_and(|p| (at - p).abs() >= m::POSITION_TOLERANCE) || predicted.is_none() {
                self.jumping = true;
                self.resync(at);
                self.jumping = false;
            } else {
                self.resync(at);
            }
            if toggled {
                changed = true;
            }
        } else if self.tick_due.is_some_and(|due| self.clock_t >= due) {
            self.resync(clock.now());
        }

        // Lines that finished lingering or fading.
        let now = self.clock_t;
        let expired: Vec<usize> = self.lingering.iter().filter(|(_, until)| **until <= now).map(|(i, _)| *i).collect();
        for i in expired {
            self.lingering.remove(&i);
            let mv = self.items.get(i).map_or(m::MOVE_MIN, |it| it.mv);
            // The fade after a linger only empties a break's ring once it is dim.
            self.holding.remove(&i);
            if let Some(ring) = self.rings.get(&i) {
                let ring = ring.clone();
                self.ring_resets.push((now + mv, ring));
            }
        }
        let faded: Vec<usize> = self.holding.iter().filter(|(_, until)| **until <= now).map(|(i, _)| *i).collect();
        for i in faded {
            self.holding.remove(&i);
            if let Some(ring) = self.rings.get(&i) {
                ring.set(0.0);
            }
        }
        self.ring_resets.retain(|(at, ring)| {
            if *at <= now {
                ring.set(0.0);
                false
            } else {
                true
            }
        });

        self.now = clock.now();

        if let Some(animate) = self.follow_request.take()
            && self.follow_current(animate)
        {
            changed = true;
            if self.motion == RowMotion::Instant {
                tx.instant();
            } else {
                tx.animated();
            }
        }

        self.update_edges();
        self.visual = self.visual_key();
        if self.visual != before {
            changed = true;
            if self.motion != RowMotion::Instant || self.animations() {
                tx.animated();
            }
        }

        // The sweep moves every frame; otherwise wake at the next cue and timer.
        if self.needs_clock() || self.status == LyricsStatus::Loading {
            tx.wake_after(std::time::Duration::ZERO);
        }
        if let Some(due) = self.tick_due {
            tx.wake_at(due);
        }
        for until in self.lingering.values().chain(self.holding.values()) {
            tx.wake_at(*until);
        }
        for (at, _) in &self.ring_resets {
            tx.wake_at(*at);
        }
        changed
    }
}

fn line_height(style: TextStyle) -> f32 {
    rune::text::measure("Hg", &[], style, None).1
}

fn advance(text: &str, style: TextStyle) -> f32 {
    rune::text::measure(text, &[], style, None).0
}
