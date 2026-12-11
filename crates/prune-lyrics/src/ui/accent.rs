//! Lyrics colours from album art, ported from dux-connect's `LyricsAccent.qml`: the art is
//! quantized to 16 colours (Quickshell's `ColorQuantizer`, depth 4 at 64 px), the most vivid
//! one becomes the accent, a companion and a third hue make the duet colours, and every lyric
//! colour is pushed in HCT tone until it reads at 4.5:1 on the background.

use rune::Color;

use super::hct::{self, Rgb};

/// The theme colours the accents fall back to and are measured against (sRGB hex strings or
/// colours; see [`Palette::dark`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub light: bool,
    /// What the lyrics are drawn on.
    pub background: Color,
    pub on_surface: Color,
    pub on_surface_variant: Color,
    pub outline: Color,
    pub primary: Color,
    pub secondary: Color,
    pub tertiary: Color,
    pub primary_container: Color,
    pub on_primary_container: Color,
    /// The surface a container chip sits on.
    pub chip_surface: Color,
}

fn hex(s: &str) -> Color {
    rune::color::hex(s).unwrap_or(Color::WHITE)
}

impl Palette {
    /// Material 3 baseline dark.
    pub fn dark() -> Palette {
        Palette {
            light: false,
            background: hex("#211F26"),
            on_surface: hex("#E6E0E9"),
            on_surface_variant: hex("#CAC4D0"),
            outline: hex("#938F99"),
            primary: hex("#D0BCFF"),
            secondary: hex("#CCC2DC"),
            tertiary: hex("#EFB8C8"),
            primary_container: hex("#4F378B"),
            on_primary_container: hex("#EADDFF"),
            chip_surface: hex("#2B2930"),
        }
    }

    /// Material 3 baseline light.
    pub fn light() -> Palette {
        Palette {
            light: true,
            background: hex("#F3EDF7"),
            on_surface: hex("#1D1B20"),
            on_surface_variant: hex("#49454F"),
            outline: hex("#79747E"),
            primary: hex("#6750A4"),
            secondary: hex("#625B71"),
            tertiary: hex("#7D5260"),
            primary_container: hex("#EADDFF"),
            on_primary_container: hex("#21005D"),
            chip_surface: hex("#ECE6F0"),
        }
    }
}

/// The colours the view draws lyrics and its controls in.
#[derive(Clone, Debug, PartialEq)]
pub struct Accents {
    /// Whether they came from album art (else from the palette).
    pub from_art: bool,
    /// One per duet singer; the first is the lead colour.
    pub lyrics: [Color; 3],
    /// A group voice in a duet.
    pub group: Color,
    /// The "Follow playback" button and the loading indicator.
    pub container: Color,
    pub container_text: Color,
}

impl Accents {
    pub fn lead(&self) -> Color {
        self.lyrics[0]
    }

    /// The palette's own accents, made readable (`LyricsAccent` with no art).
    pub fn from_palette(palette: &Palette) -> Accents {
        Accents::compute(palette, &[])
    }

    /// Accents from album art pixels (RGBA8, sRGB, row-major).
    pub fn from_art(palette: &Palette, rgba: &[u8], width: u32, height: u32) -> Accents {
        Accents::compute(palette, &quantize(rgba, width, height, 4, 64))
    }

    /// Accents from an already quantized set of art colours (sRGB `0..=1`).
    pub fn compute(palette: &Palette, art: &[Rgb]) -> Accents {
        let art: Vec<Hsv> = art.iter().map(|c| Hsv::from_rgb(*c)).collect();
        let picked = pick_accent(&art);
        let p = |c: Color| Hsv::from_rgb(to_srgb(c));
        let (tertiary, primary, secondary) = (p(palette.tertiary), p(palette.primary), p(palette.secondary));
        let background = to_srgb(palette.background);
        let readable = |c: Hsv| readable_lyric_color(c.rgb(), background, palette.light);
        let hues = match picked {
            None => [tertiary, primary, secondary],
            Some(base) => lyrics_hues(base, tertiary, &art),
        };
        let lyrics = hues.map(|h| from_srgb(readable(h)));
        let group = from_srgb(readable(mix_hues(hues[0], hues[1], hues[2])));
        let (container, container_text) = match picked {
            None => (palette.primary_container, palette.on_primary_container),
            Some(accent) => {
                let light = palette.light;
                let seed = Hsv::new(
                    accent.h.max(0.0),
                    accent.s.min(if light { 0.3 } else { 0.55 }),
                    if light { 0.9 } else { 0.42 },
                );
                let container =
                    contrast_to(seed.rgb(), to_srgb(palette.on_surface), to_srgb(palette.chip_surface), 1.25);
                let seed = Hsv::new(accent.h.max(0.0), accent.s.min(0.3), if light { 0.25 } else { 0.95 });
                let toward = if light { [0.0; 3] } else { [1.0; 3] };
                let text = contrast_to(seed.rgb(), toward, container, 4.5);
                (from_srgb(container), from_srgb(text))
            }
        };
        Accents { from_art: picked.is_some(), lyrics, group, container, container_text }
    }
}

/// A Qt-style HSV colour: `h` in `0..1`, -1 for an achromatic one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsv {
    h: f64,
    s: f64,
    v: f64,
}

impl Hsv {
    fn new(h: f64, s: f64, v: f64) -> Hsv {
        // `Qt.hsva` then reading back: no saturation has no hue.
        Hsv { h: if s <= 0.0 { -1.0 } else { h.rem_euclid(1.0) }, s, v }
    }

    fn from_rgb([r, g, b]: Rgb) -> Hsv {
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let s = if max > 0.0 { delta / max } else { 0.0 };
        if delta <= 1e-9 {
            return Hsv { h: -1.0, s, v: max };
        }
        let h = if max == r {
            ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            (b - r) / delta + 2.0
        } else {
            (r - g) / delta + 4.0
        } / 6.0;
        Hsv { h, s, v: max }
    }

    fn rgb(self) -> Rgb {
        let (h, s, v) = (self.h.max(0.0) * 6.0, self.s.clamp(0.0, 1.0), self.v.clamp(0.0, 1.0));
        let c = v * s;
        let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
        let m = v - c;
        let (r, g, b) = match h as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        [r + m, g + m, b + m]
    }
}

/// `_pickAccent`: the most saturated mid-bright colour, else a muted neutral.
fn pick_accent(colors: &[Hsv]) -> Option<Hsv> {
    if colors.is_empty() {
        return None;
    }
    let mut best: Option<Hsv> = None;
    let mut best_score = -1.0;
    for c in colors {
        if c.v < 0.22 || c.v > 0.96 || c.s < 0.22 {
            continue;
        }
        let score = c.s * (1.0 - (c.v - 0.68).abs());
        if score <= best_score {
            continue;
        }
        best_score = score;
        best = Some(*c);
    }
    if let Some(c) = best {
        return Some(Hsv::new(c.h.max(0.0), (c.s * 1.05).min(1.0), c.v.max(0.62)));
    }
    let mut best = colors[0];
    let mut best_score = -1.0;
    for c in colors {
        let score = (1.0 - (c.v - 0.6).abs()) + c.s * 0.5;
        if score <= best_score {
            continue;
        }
        best_score = score;
        best = *c;
    }
    Some(Hsv::new(best.h.max(0.0), best.s.min(0.18), best.v.clamp(0.6, 0.82)))
}

/// `_lyricsHues`: the accent, a companion from the art at least a sixth of the wheel away (or a
/// third round), and a third hue between them.
fn lyrics_hues(base: Hsv, tertiary: Hsv, art: &[Hsv]) -> [Hsv; 3] {
    let neutral = base.s < 0.18 || base.h < 0.0;
    let hue = if neutral { tertiary.h } else { base.h };
    let saturation = base.s.clamp(0.28, 0.6);
    let value = base.v.max(0.78);
    let lead = if neutral { Hsv::new(hue, saturation, value) } else { base };
    let mut companion = Hsv::new((hue.max(0.0) + 1.0 / 3.0) % 1.0, saturation, value);
    let mut score = 0.0;
    for candidate in art {
        let difference = (candidate.h - hue).abs();
        let separation = difference.min(1.0 - difference);
        if candidate.s < 0.18 || candidate.v < 0.3 || separation < 1.0 / 6.0 {
            continue;
        }
        let candidate_score = separation * candidate.s * candidate.v;
        if candidate_score <= score {
            continue;
        }
        score = candidate_score;
        companion = *candidate;
    }
    let companion_offset = (companion.h - hue.max(0.0) + 1.0) % 1.0;
    let third_offset = if companion_offset > 0.5 { companion_offset / 2.0 } else { (companion_offset + 1.0) / 2.0 };
    let third = Hsv::new((hue.max(0.0) + third_offset) % 1.0, saturation, value);
    [lead, companion, third]
}

/// `_mixHues`: the circular mean of two hues, at the stronger saturation and value.
fn mix_hues(first: Hsv, second: Hsv, fallback: Hsv) -> Hsv {
    let a = first.h.max(0.0) * std::f64::consts::TAU;
    let b = second.h.max(0.0) * std::f64::consts::TAU;
    let x = a.cos() + b.cos();
    let y = a.sin() + b.sin();
    if x * x + y * y < 0.0001 {
        return fallback;
    }
    let hue = (y.atan2(x) / std::f64::consts::TAU + 1.0) % 1.0;
    Hsv::new(hue, first.s.max(second.s), first.v.max(second.v))
}

const LYRICS_CHROMA_MIN: f64 = 36.0;
const LYRICS_CONTRAST: f64 = 4.5;

/// `_readableLyricColor`: keep the hue, lift the chroma to at least 36, and move the tone until
/// the colour reads at 4.5:1 on the background.
fn readable_lyric_color(color: Rgb, background: Rgb, light: bool) -> Rgb {
    let h = hct::to_hct(color);
    let chroma = h.chroma.max(LYRICS_CHROMA_MIN);
    let background_tone = hct::to_hct(background).tone;
    let limit = if light {
        hct::darker_tone(background_tone, LYRICS_CONTRAST)
    } else {
        hct::lighter_tone(background_tone, LYRICS_CONTRAST)
    };
    let mut tone = if limit < 0.0 {
        h.tone
    } else if light {
        h.tone.min(limit)
    } else {
        h.tone.max(limit)
    };
    let mut result = hct::from_hct(h.hue, chroma, tone);
    while tone > 0.0 && tone < 100.0 && hct::contrast(result, background) < LYRICS_CONTRAST {
        tone += if light { -1.0 } else { 1.0 };
        result = hct::from_hct(h.hue, chroma, tone);
    }
    result
}

/// `contrastTo`: the least blend toward `toward` that reaches `target` on `background`.
fn contrast_to(color: Rgb, toward: Rgb, background: Rgb, target: f64) -> Rgb {
    if hct::contrast(color, background) >= target {
        return color;
    }
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..10 {
        let amount = (low + high) / 2.0;
        if hct::contrast(hct::mix(color, toward, amount), background) >= target {
            high = amount;
        } else {
            low = amount;
        }
    }
    hct::mix(color, toward, high)
}

fn srgb_encode(c: f32) -> f64 {
    let c = c.clamp(0.0, 1.0) as f64;
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn srgb_decode(c: f64) -> f32 {
    let c = c.clamp(0.0, 1.0);
    (if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }) as f32
}

/// A Rune colour (linear) as sRGB components.
pub(crate) fn to_srgb(c: Color) -> Rgb {
    [srgb_encode(c.r), srgb_encode(c.g), srgb_encode(c.b)]
}

/// sRGB components as a Rune colour (linear).
pub(crate) fn from_srgb(c: Rgb) -> Color {
    Color { r: srgb_decode(c[0]), g: srgb_decode(c[1]), b: srgb_decode(c[2]), a: 1.0 }
}

/// Median cut, as Quickshell's `ColorQuantizer`: the image scaled to `rescale` px on its longer
/// side, then split `depth` times at the median of the channel with the widest range; each
/// bucket's mean is one colour. Mostly transparent pixels are skipped.
pub fn quantize(rgba: &[u8], width: u32, height: u32, depth: u32, rescale: u32) -> Vec<Rgb> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return Vec::new();
    }
    let scale = (rescale as f64 / w.max(h) as f64).min(1.0);
    let (sw, sh) = (((w as f64 * scale).round() as usize).max(1), ((h as f64 * scale).round() as usize).max(1));
    let mut pixels: Vec<[f64; 3]> = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        for x in 0..sw {
            // Box-average the source pixels this one covers.
            let (x0, x1) = (x * w / sw, ((x + 1) * w / sw).max(x * w / sw + 1));
            let (y0, y1) = (y * h / sh, ((y + 1) * h / sh).max(y * h / sh + 1));
            let (mut sum, mut n) = ([0.0f64; 3], 0.0);
            for sy in y0..y1.min(h) {
                for sx in x0..x1.min(w) {
                    let i = (sy * w + sx) * 4;
                    if rgba[i + 3] < 128 {
                        continue;
                    }
                    for c in 0..3 {
                        sum[c] += rgba[i + c] as f64 / 255.0;
                    }
                    n += 1.0;
                }
            }
            if n > 0.0 {
                pixels.push([sum[0] / n, sum[1] / n, sum[2] / n]);
            }
        }
    }
    let mut out = Vec::new();
    median_cut(&mut pixels, depth, &mut out);
    out
}

fn median_cut(pixels: &mut [[f64; 3]], depth: u32, out: &mut Vec<Rgb>) {
    if pixels.is_empty() {
        return;
    }
    if depth == 0 || pixels.len() == 1 {
        let n = pixels.len() as f64;
        let mut sum = [0.0; 3];
        for p in pixels.iter() {
            for c in 0..3 {
                sum[c] += p[c];
            }
        }
        out.push([sum[0] / n, sum[1] / n, sum[2] / n]);
        return;
    }
    let range = |c: usize| {
        let (lo, hi) = pixels.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[c]), hi.max(p[c])));
        hi - lo
    };
    let channel = (0..3).max_by(|a, b| range(*a).total_cmp(&range(*b))).unwrap_or(0);
    pixels.sort_by(|a, b| a[channel].total_cmp(&b[channel]));
    let mid = pixels.len() / 2;
    let (low, high) = pixels.split_at_mut(mid);
    median_cut(low, depth - 1, out);
    median_cut(high, depth - 1, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn art_accent_is_readable_on_the_background() {
        let palette = Palette::dark();
        // A blue and orange cover.
        let mut rgba = Vec::new();
        for i in 0..64 * 64 {
            let px: [u8; 4] = if i % 64 < 40 { [30, 70, 200, 255] } else { [230, 120, 40, 255] };
            rgba.extend_from_slice(&px);
        }
        let accents = Accents::from_art(&palette, &rgba, 64, 64);
        assert!(accents.from_art);
        let bg = to_srgb(palette.background);
        for c in accents.lyrics.iter().chain([&accents.group]) {
            assert!(hct::contrast(to_srgb(*c), bg) >= 4.4, "{c:?}");
        }
        let lead = Hsv::from_rgb(to_srgb(accents.lead()));
        assert!((lead.h - 0.62).abs() < 0.08, "the lead keeps the cover's blue: {lead:?}");
        let companion = Hsv::from_rgb(to_srgb(accents.lyrics[1]));
        assert!(companion.h < 0.15, "the companion is the cover's orange: {companion:?}");
        assert!(hct::contrast(to_srgb(accents.container_text), to_srgb(accents.container)) >= 4.4);
    }

    #[test]
    fn no_art_falls_back_to_the_palette() {
        let accents = Accents::from_palette(&Palette::dark());
        assert!(!accents.from_art);
        assert_eq!(accents.container, Palette::dark().primary_container);
    }

    #[test]
    fn quantize_finds_both_halves() {
        let mut rgba = Vec::new();
        for i in 0..32 * 32 {
            rgba.extend_from_slice(if i % 32 < 16 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
        }
        let colors = quantize(&rgba, 32, 32, 4, 64);
        assert!(colors.iter().any(|c| c[0] > 0.9 && c[2] < 0.1));
        assert!(colors.iter().any(|c| c[2] > 0.9 && c[0] < 0.1));
    }
}
