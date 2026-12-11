//! HCT (hue, chroma, tone) and contrast helpers, ported from DCommon's `Hct.js` and
//! `Contrast.js`, which port a subset of Material Color Utilities (Copyright 2021 Google LLC,
//! Apache-2.0): the HctSolver, the CAM16 forward transform reduced to hue and chroma, and
//! `Contrast.darker`/`lighter`, with `ViewingConditions.DEFAULT` precomputed. Colours are sRGB
//! components in `0..=1`.

use std::f64::consts::PI;

pub type Rgb = [f64; 3];

struct Vc {
    n: f64,
    aw: f64,
    nbb: f64,
    ncb: f64,
    c: f64,
    nc: f64,
    rgb_d: [f64; 3],
    fl: f64,
    z: f64,
}

const VC: Vc = Vc {
    n: 0.18418651851244416,
    aw: 29.98099719444734,
    nbb: 1.0169191804458757,
    ncb: 1.0169191804458757,
    c: 0.69,
    nc: 1.0,
    rgb_d: [1.02117770275752, 0.9863077294280124, 0.9339605082802299],
    fl: 0.3884814537800353,
    z: 1.909169568483652,
};

const SCALED_DISCOUNT_FROM_LINRGB: [[f64; 3]; 3] = [
    [0.001200833568784504, 0.002389694492170889, 0.0002795742885861124],
    [0.0005891086651375999, 0.0029785502573438758, 0.0003270666104008398],
    [0.00010146692491640572, 0.0005364214359186694, 0.0032979401770712076],
];
const LINRGB_FROM_SCALED_DISCOUNT: [[f64; 3]; 3] = [
    [1373.2198709594231, -1100.4251190754821, -7.278681089101213],
    [-271.815969077903, 559.6580465940733, -32.46047482791194],
    [1.9622899599665666, -57.173814538844006, 308.7233197812385],
];
const Y_FROM_LINRGB: [f64; 3] = [0.2126, 0.7152, 0.0722];

/// `Hct.js`'s CRITICAL_PLANES: `linearized(i + 0.5)` for i in 0..255.
fn critical_plane(i: usize) -> f64 {
    linearized(i as f64 + 0.5)
}

fn signum(v: f64) -> f64 {
    if v < 0.0 {
        -1.0
    } else if v == 0.0 {
        0.0
    } else {
        1.0
    }
}

fn sanitize_degrees(degrees: f64) -> f64 {
    let wrapped = degrees % 360.0;
    if wrapped < 0.0 { wrapped + 360.0 } else { wrapped }
}

fn matrix_multiply(row: [f64; 3], m: &[[f64; 3]; 3]) -> [f64; 3] {
    [
        row[0] * m[0][0] + row[1] * m[0][1] + row[2] * m[0][2],
        row[0] * m[1][0] + row[1] * m[1][1] + row[2] * m[1][2],
        row[0] * m[2][0] + row[1] * m[2][1] + row[2] * m[2][2],
    ]
}

fn lab_f(t: f64) -> f64 {
    if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
}

fn lab_invf(ft: f64) -> f64 {
    let cubed = ft * ft * ft;
    if cubed > 216.0 / 24389.0 { cubed } else { (116.0 * ft - 16.0) / (24389.0 / 27.0) }
}

fn y_from_tone(tone: f64) -> f64 {
    100.0 * lab_invf((tone + 16.0) / 116.0)
}

fn tone_from_y(y: f64) -> f64 {
    lab_f(y / 100.0) * 116.0 - 16.0
}

fn linearized(channel: f64) -> f64 {
    let normalized = channel / 255.0;
    if normalized <= 0.040449936 {
        normalized / 12.92 * 100.0
    } else {
        ((normalized + 0.055) / 1.055).powf(2.4) * 100.0
    }
}

fn delinearized(channel: f64) -> f64 {
    let normalized = channel / 100.0;
    let value = if normalized <= 0.0031308 { normalized * 12.92 } else { 1.055 * normalized.powf(1.0 / 2.4) - 0.055 };
    (value * 255.0).round().clamp(0.0, 255.0)
}

fn true_delinearized(channel: f64) -> f64 {
    let normalized = channel / 100.0;
    let value = if normalized <= 0.0031308 { normalized * 12.92 } else { 1.055 * normalized.powf(1.0 / 2.4) - 0.055 };
    value * 255.0
}

fn color_from_linrgb(l: [f64; 3]) -> Rgb {
    [delinearized(l[0]) / 255.0, delinearized(l[1]) / 255.0, delinearized(l[2]) / 255.0]
}

fn color_from_tone(tone: f64) -> Rgb {
    let c = delinearized(y_from_tone(tone)) / 255.0;
    [c, c, c]
}

fn chromatic_adaptation(component: f64) -> f64 {
    let af = component.abs().powf(0.42);
    signum(component) * 400.0 * af / (af + 27.13)
}

fn inverse_chromatic_adaptation(adapted: f64) -> f64 {
    let adapted_abs = adapted.abs();
    let base = (27.13 * adapted_abs / (400.0 - adapted_abs)).max(0.0);
    signum(adapted) * base.powf(1.0 / 0.42)
}

fn hue_of(linrgb: [f64; 3]) -> f64 {
    let sd = matrix_multiply(linrgb, &SCALED_DISCOUNT_FROM_LINRGB);
    let (r, g, b) = (chromatic_adaptation(sd[0]), chromatic_adaptation(sd[1]), chromatic_adaptation(sd[2]));
    ((r + g - 2.0 * b) / 9.0).atan2((11.0 * r + -12.0 * g + b) / 11.0)
}

fn sanitize_radians(angle: f64) -> f64 {
    (angle + PI * 8.0) % (PI * 2.0)
}

fn are_in_cyclic_order(a: f64, b: f64, c: f64) -> bool {
    sanitize_radians(b - a) < sanitize_radians(c - a)
}

fn lerp_point(s: [f64; 3], t: f64, e: [f64; 3]) -> [f64; 3] {
    [s[0] + (e[0] - s[0]) * t, s[1] + (e[1] - s[1]) * t, s[2] + (e[2] - s[2]) * t]
}

fn set_coordinate(s: [f64; 3], coordinate: f64, e: [f64; 3], axis: usize) -> [f64; 3] {
    let t = (coordinate - s[axis]) / (e[axis] - s[axis]);
    lerp_point(s, t, e)
}

fn is_bounded(x: f64) -> bool {
    (0.0..=100.0).contains(&x)
}

fn nth_vertex(y: f64, n: usize) -> [f64; 3] {
    let [kr, kg, kb] = Y_FROM_LINRGB;
    let coord_a = if n % 4 <= 1 { 0.0 } else { 100.0 };
    let coord_b = if n.is_multiple_of(2) { 0.0 } else { 100.0 };
    if n < 4 {
        let r = (y - coord_a * kg - coord_b * kb) / kr;
        return if is_bounded(r) { [r, coord_a, coord_b] } else { [-1.0; 3] };
    }
    if n < 8 {
        let g = (y - coord_b * kr - coord_a * kb) / kg;
        return if is_bounded(g) { [coord_b, g, coord_a] } else { [-1.0; 3] };
    }
    let b = (y - coord_a * kr - coord_b * kg) / kb;
    if is_bounded(b) { [coord_a, coord_b, b] } else { [-1.0; 3] }
}

fn bisect_to_segment(y: f64, target_hue: f64) -> ([f64; 3], [f64; 3]) {
    let mut left = [-1.0; 3];
    let mut right = left;
    let (mut left_hue, mut right_hue) = (0.0, 0.0);
    let mut initialized = false;
    let mut uncut = true;
    for n in 0..12 {
        let mid = nth_vertex(y, n);
        if mid[0] < 0.0 {
            continue;
        }
        let mid_hue = hue_of(mid);
        if !initialized {
            left = mid;
            right = mid;
            left_hue = mid_hue;
            right_hue = mid_hue;
            initialized = true;
            continue;
        }
        if !uncut && !are_in_cyclic_order(left_hue, mid_hue, right_hue) {
            continue;
        }
        uncut = false;
        if are_in_cyclic_order(left_hue, target_hue, mid_hue) {
            right = mid;
            right_hue = mid_hue;
            continue;
        }
        left = mid;
        left_hue = mid_hue;
    }
    let _ = right_hue;
    (left, right)
}

fn bisect_to_limit(y: f64, target_hue: f64) -> [f64; 3] {
    let (mut left, mut right) = bisect_to_segment(y, target_hue);
    let mut left_hue = hue_of(left);
    for axis in 0..3 {
        if left[axis] == right[axis] {
            continue;
        }
        let (mut l_plane, mut r_plane);
        if left[axis] < right[axis] {
            l_plane = (true_delinearized(left[axis]) - 0.5).floor() as i64;
            r_plane = (true_delinearized(right[axis]) - 0.5).ceil() as i64;
        } else {
            l_plane = (true_delinearized(left[axis]) - 0.5).ceil() as i64;
            r_plane = (true_delinearized(right[axis]) - 0.5).floor() as i64;
        }
        for _ in 0..8 {
            if (r_plane - l_plane).abs() <= 1 {
                break;
            }
            let m_plane = ((l_plane + r_plane) as f64 / 2.0).floor() as i64;
            let mid = set_coordinate(left, critical_plane(m_plane.clamp(0, 254) as usize), right, axis);
            let mid_hue = hue_of(mid);
            if are_in_cyclic_order(left_hue, target_hue, mid_hue) {
                right = mid;
                r_plane = m_plane;
                continue;
            }
            left = mid;
            left_hue = mid_hue;
            l_plane = m_plane;
        }
    }
    [(left[0] + right[0]) / 2.0, (left[1] + right[1]) / 2.0, (left[2] + right[2]) / 2.0]
}

fn find_result_by_j(hue_radians: f64, chroma: f64, y: f64) -> Option<Rgb> {
    let mut j = y.sqrt() * 11.0;
    let t_inner_coeff = 1.0 / (1.64 - 0.29f64.powf(VC.n)).powf(0.73);
    let e_hue = 0.25 * ((hue_radians + 2.0).cos() + 3.8);
    let p1 = e_hue * (50000.0 / 13.0) * VC.nc * VC.ncb;
    let (h_sin, h_cos) = hue_radians.sin_cos();
    for round in 0..5 {
        let j_normalized = j / 100.0;
        let alpha = if chroma == 0.0 || j == 0.0 { 0.0 } else { chroma / j_normalized.sqrt() };
        let t = (alpha * t_inner_coeff).powf(1.0 / 0.9);
        let ac = VC.aw * j_normalized.powf(1.0 / VC.c / VC.z);
        let p2 = ac / VC.nbb;
        let gamma = 23.0 * (p2 + 0.305) * t / (23.0 * p1 + 11.0 * t * h_cos + 108.0 * t * h_sin);
        let a = gamma * h_cos;
        let b = gamma * h_sin;
        let r_a = (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0;
        let g_a = (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0;
        let b_a = (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0;
        let linrgb = matrix_multiply(
            [inverse_chromatic_adaptation(r_a), inverse_chromatic_adaptation(g_a), inverse_chromatic_adaptation(b_a)],
            &LINRGB_FROM_SCALED_DISCOUNT,
        );
        if linrgb.iter().any(|c| *c < 0.0) {
            return None;
        }
        let fnj = Y_FROM_LINRGB[0] * linrgb[0] + Y_FROM_LINRGB[1] * linrgb[1] + Y_FROM_LINRGB[2] * linrgb[2];
        if fnj <= 0.0 {
            return None;
        }
        if round == 4 || (fnj - y).abs() < 0.002 {
            if linrgb.iter().any(|c| *c > 100.01) {
                return None;
            }
            return Some(color_from_linrgb(linrgb));
        }
        j -= (fnj - y) * j / (2.0 * fnj);
    }
    None
}

/// The sRGB colour of a hue (degrees), chroma and tone, the nearest in gamut when out of it.
pub fn from_hct(hue: f64, chroma: f64, tone: f64) -> Rgb {
    if chroma < 0.0001 || !(0.0001..=99.9999).contains(&tone) {
        return color_from_tone(tone);
    }
    let hue_radians = sanitize_degrees(hue) / 180.0 * PI;
    let y = y_from_tone(tone);
    find_result_by_j(hue_radians, chroma, y).unwrap_or_else(|| color_from_linrgb(bisect_to_limit(y, hue_radians)))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hct {
    pub hue: f64,
    pub chroma: f64,
    pub tone: f64,
}

pub fn to_hct(color: Rgb) -> Hct {
    let red_l = linearized(color[0] * 255.0);
    let green_l = linearized(color[1] * 255.0);
    let blue_l = linearized(color[2] * 255.0);
    let x = 0.41233895 * red_l + 0.35762064 * green_l + 0.18051042 * blue_l;
    let y = 0.2126 * red_l + 0.7152 * green_l + 0.0722 * blue_l;
    let z = 0.01932141 * red_l + 0.11916382 * green_l + 0.95034478 * blue_l;
    let r_d = VC.rgb_d[0] * (0.401288 * x + 0.650173 * y - 0.051461 * z);
    let g_d = VC.rgb_d[1] * (-0.250268 * x + 1.204414 * y + 0.045854 * z);
    let b_d = VC.rgb_d[2] * (-0.002079 * x + 0.048952 * y + 0.953127 * z);
    let adapt = |d: f64| {
        let af = (VC.fl * d.abs() / 100.0).powf(0.42);
        signum(d) * 400.0 * af / (af + 27.13)
    };
    let (r_a, g_a, b_a) = (adapt(r_d), adapt(g_d), adapt(b_d));
    let a = (11.0 * r_a + -12.0 * g_a + b_a) / 11.0;
    let b = (r_a + g_a - 2.0 * b_a) / 9.0;
    let u = (20.0 * r_a + 20.0 * g_a + 21.0 * b_a) / 20.0;
    let p2 = (40.0 * r_a + 20.0 * g_a + b_a) / 20.0;
    let hue = sanitize_degrees(b.atan2(a) * 180.0 / PI);
    let j = 100.0 * (p2 * VC.nbb / VC.aw).powf(VC.c * VC.z);
    let hue_prime = if hue < 20.14 { hue + 360.0 } else { hue };
    let e_hue = 0.25 * ((hue_prime * PI / 180.0 + 2.0).cos() + 3.8);
    let p1 = (50000.0 / 13.0) * e_hue * VC.nc * VC.ncb;
    let t = p1 * (a * a + b * b).sqrt() / (u + 0.305);
    let alpha = t.powf(0.9) * (1.64 - 0.29f64.powf(VC.n)).powf(0.73);
    Hct { hue, chroma: alpha * (j / 100.0).sqrt(), tone: 116.0 * lab_f(y / 100.0) - 16.0 }
}

fn ratio_of_ys(y1: f64, y2: f64) -> f64 {
    let lighter = y1.max(y2);
    let darker = if lighter == y2 { y1 } else { y2 };
    (lighter + 5.0) / (darker + 5.0)
}

/// The tone darker than `tone` reaching `ratio`, -1 when none does.
pub fn darker_tone(tone: f64, ratio: f64) -> f64 {
    if !(0.0..=100.0).contains(&tone) {
        return -1.0;
    }
    let light_y = y_from_tone(tone);
    let dark_y = (light_y + 5.0) / ratio - 5.0;
    let real = ratio_of_ys(light_y, dark_y);
    if real < ratio && (real - ratio).abs() > 0.04 {
        return -1.0;
    }
    let result = tone_from_y(dark_y) - 0.4;
    if !(0.0..=100.0).contains(&result) { -1.0 } else { result }
}

/// The tone lighter than `tone` reaching `ratio`, -1 when none does.
pub fn lighter_tone(tone: f64, ratio: f64) -> f64 {
    if !(0.0..=100.0).contains(&tone) {
        return -1.0;
    }
    let dark_y = y_from_tone(tone);
    let light_y = ratio * (dark_y + 5.0) - 5.0;
    let real = ratio_of_ys(light_y, dark_y);
    if real < ratio && (real - ratio).abs() > 0.04 {
        return -1.0;
    }
    let result = tone_from_y(light_y) + 0.4;
    if !(0.0..=100.0).contains(&result) { -1.0 } else { result }
}

fn relative_luminance(c: Rgb) -> f64 {
    let linear = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}

/// WCAG contrast ratio.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

pub fn mix(a: Rgb, b: Rgb, amount: f64) -> Rgb {
    [a[0] + (b[0] - a[0]) * amount, a[1] + (b[1] - a[1]) * amount, a[2] + (b[2] - a[2]) * amount]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_hct() {
        for rgb in [[0.8, 0.2, 0.3], [0.1, 0.6, 0.9], [0.5, 0.5, 0.5], [0.95, 0.85, 0.2]] {
            let h = to_hct(rgb);
            let back = from_hct(h.hue, h.chroma, h.tone);
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 2.5 / 255.0, "{rgb:?} -> {h:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn matches_dcommon_hct_js() {
        // Reference values from DCommon's Hct.js run under node.
        let h = to_hct([0x42 as f64 / 255.0, 0x85 as f64 / 255.0, 0xF4 as f64 / 255.0]);
        assert!(
            (h.hue - 265.97939535792614).abs() < 1e-9
                && (h.chroma - 62.26911127457102).abs() < 1e-9
                && (h.tone - 56.55034873735502).abs() < 1e-9,
            "{h:?}"
        );
        let c = from_hct(30.0, 60.0, 70.0);
        assert_eq!(c.map(|v| (v * 255.0).round()), [255.0, 138.0, 115.0]);
        assert!((lighter_tone(20.0, 4.5) - 62.86602448744208).abs() < 1e-9);
    }
}
