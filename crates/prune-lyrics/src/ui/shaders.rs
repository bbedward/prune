//! WGSL for the view's element shaders.

/// `lyrics_fill.frag`: lights a row of glyphs up to the edge with a soft lead ahead of it. The
/// row is drawn twice, in its rest colour and in its fill colour, and this masks each: the fill
/// layer keeps what is lit, the rest layer (`invert`) what is not, so the colours themselves
/// stay ordinary animated text colours.
/// Params: 0 edge (share of the row's width), 1 feather (share), 2 rtl, 3 invert.
pub const FILL: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let c = rune_sample(in.uv);
    let edge = rune_param(0u);
    let feather = max(rune_param(1u), 0.0001);
    let x = mix(in.uv.x, 1.0 - in.uv.x, rune_param(2u));
    let lit = 1.0 - smoothstep(edge, edge + feather, x);
    return c * mix(lit, 1.0 - lit, rune_param(3u));
}
"#;

/// `circular_wavy_progress.frag` (DCommon's `DCircularWavyProgress`), split in two layers like
/// [`FILL`]: the element is filled with the stroke's colour and this cuts the ring out of it.
/// Params: 0 progress (0..1), 1 track (1) or wavy arc (0), 2 stroke px, 3 gap px,
/// 4 wavelength px, 5 amplitude px, 6 wave moving (1/0).
pub const RING: &str = r#"
const TAU: f32 = 6.28318530718;

fn wrap_tau(a: f32) -> f32 { return a - TAU * floor(a / TAU); }

fn disc(p: vec2<f32>, c: vec2<f32>, r: f32, aa: f32) -> f32 {
    return 1.0 - smoothstep(-aa, aa, length(p - c) - r);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let c = rune_sample(in.uv);
    let scale = u_rune.scale;
    let size = u_rune.pixel_size;
    let p = in.uv * size - 0.5 * size;
    let progress = clamp(rune_param(0u), 0.0, 1.0);
    let track = rune_param(1u) > 0.5;
    let stroke = rune_param(2u) * scale;
    let gap = rune_param(3u) * scale;
    let wavelength = rune_param(4u) * scale;
    let aa = 0.75 * scale;
    let radius = max(0.0, (min(size.x, size.y) - stroke) / 2.0);
    let ramp = select(1.0, 0.0, progress <= 0.1 || progress >= 0.95);
    let amp = rune_param(5u) * scale * ramp;
    let waves = max(5.0, round(TAU * radius / max(wavelength, 1.0)));
    let phase = select(0.0, TAU * fract(u_rune.time), rune_param(6u) > 0.5);
    let theta0 = -0.25 * TAU;
    let rad = length(p);
    let sweep = progress * TAU;
    var arc_len = sweep * radius;
    var clearance = 0.0;
    if (sweep > 0.0) {
        clearance = 2.0 * min(arc_len, stroke / 2.0) + min(arc_len, gap);
    }
    let track_start = sweep + select(0.0, clearance / radius, radius > 0.0);
    let track_stop = TAU - select(0.0, clearance / radius, radius > 0.0);
    var m = 0.0;
    if (track) {
        if (track_stop > track_start) {
            let half_t = stroke * 0.5;
            let rel = wrap_tau(atan2(p.y, p.x) - theta0);
            let ring = 1.0 - smoothstep(half_t - aa, half_t + aa, abs(rad - radius));
            m = ring * step(track_start, rel) * step(rel, track_stop);
            let a0 = theta0 + track_start;
            let a1 = theta0 + track_stop;
            m = max(m, disc(p, radius * vec2<f32>(cos(a0), sin(a0)), half_t, aa));
            m = max(m, disc(p, radius * vec2<f32>(cos(a1), sin(a1)), half_t, aa));
        }
    } else if (sweep > 0.0) {
        let half_w = stroke * 0.5;
        let reach = half_w + aa;
        if (rad > radius - 2.0 * amp - reach && rad < radius + reach) {
            let mid = 0.5 * sweep;
            let u = wrap_tau(atan2(p.y, p.x) - theta0 - mid + 0.5 * TAU) - 0.5 * TAU;
            let t = mid + u;
            let win = min(asin(min(1.0, reach / max(rad, 0.001))), 1.5);
            var d_min = 1e9;
            var prev = vec2<f32>(0.0);
            for (var i = 0; i <= 16; i = i + 1) {
                let tc = clamp(t - win + 2.0 * win * f32(i) / 16.0, 0.0, sweep);
                let ang = theta0 + tc;
                let r = radius - amp + amp * cos(waves * tc - phase);
                let q = r * vec2<f32>(cos(ang), sin(ang));
                if (i == 0) {
                    d_min = length(p - q);
                } else {
                    let ab = q - prev;
                    let l = dot(ab, ab);
                    var h = 0.0;
                    if (l > 1e-8) { h = clamp(dot(p - prev, ab) / l, 0.0, 1.0); }
                    d_min = min(d_min, length(p - prev - ab * h));
                }
                prev = q;
            }
            m = 1.0 - smoothstep(half_w - aa, half_w + aa, d_min);
        }
    }
    return c * m;
}
"#;

/// DCommon's `DLoadingIndicator` (Material 3's expressive loading indicator): a shape that turns
/// and morphs between soft polygons, a step every 0.65 s. The element is filled with the shape's
/// colour and this cuts the shape out of it. Params: 0 shape size as a share of the element.
pub const LOADING: &str = r#"
const TAU: f32 = 6.28318530718;

fn lobes(i: i32) -> vec2<f32> {
    // (lobe count, depth): soft burst, cookie, pentagon, pill, sunny, cookie4, oval.
    switch (i) {
        case 0: { return vec2<f32>(10.0, 0.11); }
        case 1: { return vec2<f32>(9.0, 0.07); }
        case 2: { return vec2<f32>(5.0, 0.09); }
        case 3: { return vec2<f32>(2.0, 0.16); }
        case 4: { return vec2<f32>(8.0, 0.05); }
        case 5: { return vec2<f32>(4.0, 0.1); }
        default: { return vec2<f32>(2.0, 0.06); }
    }
}

fn shape_radius(theta: f32, i: i32) -> f32 {
    let l = lobes(i);
    return (1.0 - l.y) + l.y * cos(l.x * theta);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let c = rune_sample(in.uv);
    let size = u_rune.pixel_size;
    let p = in.uv * size - 0.5 * size;
    let t = u_rune.time / 0.65;
    let step_i = i32(floor(t)) % 7;
    let f = fract(t);
    // An eased morph with a little overshoot, as the indicator's spring.
    let e = 1.0 - pow(1.0 - min(f * 1.6, 1.0), 3.0);
    let rot = u_rune.time * TAU * 0.42 + floor(t) * TAU / 7.0 + e * TAU / 7.0;
    let theta = atan2(p.y, p.x) - rot;
    let r0 = shape_radius(theta, step_i);
    let r1 = shape_radius(theta, (step_i + 1) % 7);
    let base = 0.5 * min(size.x, size.y) * rune_param(0u);
    let r = base * mix(r0, r1, e);
    let aa = 0.75 * u_rune.scale;
    let m = 1.0 - smoothstep(-aa, aa, length(p) - r);
    return c * m;
}
"#;
