//! The view's moving shapes, rebuilt as `Shape`s on the frames they change: an element shader
//! would draw them in a layer, which redraws the whole window every frame.

use std::f32::consts::TAU;

use rune::{Color, LineCap, Shape};

use super::metrics as m;

/// DCommon's `DCircularWavyProgress` in a `size` square: a wave from the top, clockwise, up to
/// `progress` (0..1), drifting with `phase` (radians), then a gap and a flat track for the rest.
pub fn ring(shape: Shape, size: f32, progress: f32, phase: f32, track: Color, wave: Color) -> Shape {
    let stroke = m::RING_STROKE;
    let centre = size / 2.0;
    let radius = ((size - stroke) / 2.0).max(0.0);
    if radius <= 0.0 {
        return shape;
    }
    let progress = progress.clamp(0.0, 1.0);
    let amplitude = if progress <= 0.1 || progress >= 0.95 { 0.0 } else { m::RING_AMPLITUDE };
    let waves = (TAU * radius / m::RING_WAVELENGTH.max(1.0)).round().max(5.0);
    let top = -0.25 * TAU;
    let sweep = progress * TAU;
    let reach = sweep * radius;
    let clearance = if sweep > 0.0 { 2.0 * reach.min(stroke / 2.0) + reach.min(m::RING_GAP) } else { 0.0 };
    let (start, stop) = (sweep + clearance / radius, TAU - clearance / radius);
    let point = |a: f32, r: f32| [centre + r * a.cos(), centre + r * a.sin()];
    // About a point and a half between samples along the ring.
    let arc = |from: f32, to: f32, r: &dyn Fn(f32) -> f32| -> Vec<[f32; 2]> {
        let steps = (((to - from) * radius / 1.5).ceil() as usize).max(2);
        (0..=steps).map(|n| from + (to - from) * n as f32 / steps as f32).map(|t| point(top + t, r(t))).collect()
    };
    let mut shape = shape;
    if stop > start {
        let closed = sweep <= 0.0;
        let to = if closed { TAU - TAU / 256.0 } else { stop };
        shape = shape.stroke_with(arc(start, to, &|_| radius), closed, stroke, LineCap::Round, track);
    }
    if sweep > 0.0 {
        let r = |t: f32| radius - amplitude + amplitude * (waves * t - phase).cos();
        shape = shape.stroke_with(arc(0.0, sweep, &r), false, stroke, LineCap::Round, wave);
    }
    shape
}

/// DCommon's `DLoadingIndicator` (Material 3's expressive loading indicator) at `time` seconds:
/// a soft polygon `share` of the square wide that turns and morphs to the next every 0.65 s.
pub fn loading(shape: Shape, size: [f32; 2], time: f32, share: f32, color: Color) -> Shape {
    // (lobe count, depth): soft burst, cookie, pentagon, pill, sunny, cookie4, oval.
    const LOBES: [(f32, f32); 7] =
        [(10.0, 0.11), (9.0, 0.07), (5.0, 0.09), (2.0, 0.16), (8.0, 0.05), (4.0, 0.1), (2.0, 0.06)];
    const POINTS: usize = 120;
    let outline = |theta: f32, i: usize| {
        let (lobes, depth) = LOBES[i % LOBES.len()];
        (1.0 - depth) + depth * (lobes * theta).cos()
    };
    let t = time / 0.65;
    let step = t.floor();
    let i = step.rem_euclid(7.0) as usize;
    // An eased morph with a little overshoot, as the indicator's spring.
    let e = 1.0 - (1.0 - (t.fract() * 1.6).min(1.0)).powi(3);
    let turn = time * TAU * 0.42 + step * TAU / 7.0 + e * TAU / 7.0;
    let base = 0.5 * size[0].min(size[1]) * share;
    let [cx, cy] = [size[0] / 2.0, size[1] / 2.0];
    let points: Vec<[f32; 2]> = (0..POINTS)
        .map(|n| {
            let theta = n as f32 / POINTS as f32 * TAU;
            let r = base * (outline(theta, i) + (outline(theta, i + 1) - outline(theta, i)) * e);
            [cx + r * (theta + turn).cos(), cy + r * (theta + turn).sin()]
        })
        .collect();
    shape.fill(points, color)
}
