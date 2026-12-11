//! The lyrics view's metrics, from dux-connect's `Common/Metrics.qml` (`lyrics*`,
//! `mediaLyrics*`) and the DCommon theme it reads (`Theme.spacing*`, `Theme.fontSize*`).

/// A line's scale while it is not the one being sung (and playback is followed).
pub const LINE_INACTIVE_SCALE: f32 = 0.8;
/// Alpha of the resting text colour while following.
pub const LINE_INACTIVE_ALPHA: f32 = 0.4;
/// Alpha of a lit part's not-yet-sung text, in its accent.
pub const REST_ALPHA: f32 = 0.35;
/// The sweep's soft lead, as a share of the row height.
pub const SWEEP_LEAD: f32 = 0.9;
/// Seconds the sweep edge is averaged over.
pub const SWEEP_WINDOW: f64 = 0.24;
/// Seconds a line keeps its highlight after playback moves on.
pub const LINE_LINGER: f64 = 0.5;
/// A line's move into the centre takes this share of the time since the previous line, clamped.
pub const MOVE_SHARE: f64 = 0.3;
pub const MOVE_MIN: f64 = 0.4;
pub const MOVE_MAX: f64 = 1.0;
/// The view follows the next line this share of its move before it starts.
pub const LINE_LEAD_IN: f64 = 0.4;
/// A clock set back by less than this just after the view moved on does not scroll back.
pub const FOLLOW_BACKSTEP_SLACK: f64 = 1.5;
/// Seek scrolls: a critically damped spring of rate `10000 / 650` (stiffness rate², damping 2·rate),
/// which in Rune's perceptual-duration terms is `2π / rate` seconds.
pub const SCROLL_RATE: f64 = 10000.0 / 650.0;
pub const SCROLL_SPRING_DURATION: f32 = (std::f64::consts::TAU / SCROLL_RATE) as f32;
/// Each row further from the new line waits this share of its move before following.
pub const TRACK_PUSH_SHARE: f64 = 0.06;
pub const TRACK_MAX_PUSH: usize = 5;
/// The follow curve, `[0.25, 0.3, 0.13, 1]`.
pub const TRACK_CURVE: (f32, f32, f32, f32) = (0.25, 0.3, 0.13, 1.0);
/// A gap of more than this many seconds between lines shows an instrumental break.
pub const BREAK_GAP: f64 = 5.0;
pub const BREAK_INDICATOR_SCALE: f32 = 1.2;
pub const EDGE_FADE_RATIO: f32 = 0.2;
pub const EDGE_FADE_MAX: f32 = SPACING_XL * 2.0;
pub const LEAD_HEIGHT_DIVISOR: f32 = 12.0;
pub const LEAD_WIDTH_DIVISOR: f32 = 11.0;
/// A new clock sample this far off the extrapolated one is a seek (`mediaLyricsPositionTolerance`).
pub const POSITION_TOLERANCE: f64 = 0.05;

pub const SPACING_XS: f32 = 4.0;
pub const SPACING_S: f32 = 8.0;
pub const SPACING_M: f32 = 12.0;
pub const SPACING_L: f32 = 16.0;
pub const SPACING_XL: f32 = 24.0;
pub const FONT_SIZE_SMALL: f32 = 12.0;
pub const FONT_SIZE_MEDIUM: f32 = 14.0;
pub const FONT_SIZE_LARGE: f32 = 16.0;
pub const FONT_SIZE_X_LARGE: f32 = 20.0;
pub const FONT_SIZE_DISPLAY: f32 = 36.0;
pub const FONT_WEIGHT_MEDIUM: f32 = 500.0;
pub const FONT_WEIGHT_BOLD: f32 = 700.0;
pub const LIST_ITEM_HEIGHT: f32 = 56.0;
pub const LIST_ITEM_TWO_LINE_HEIGHT: f32 = 72.0;
pub const BUTTON_HEIGHT_XS: f32 = 32.0;
/// The expressive effects duration the view's fades use.
pub const EFFECTS_DURATION: f32 = 0.2;

/// `DCircularWavyProgress` defaults from DCommon's `Style.qml`.
pub const RING_STROKE: f32 = 4.0;
pub const RING_GAP: f32 = 4.0;
pub const RING_WAVELENGTH: f32 = 15.0;
pub const RING_AMPLITUDE: f32 = 1.6;
