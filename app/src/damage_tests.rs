//! How much of the window a frame redraws while lyrics play, measured headlessly the way Rune's
//! damage planner (`window/surface/damage.rs`) sees it: the instances that differ from the last
//! frame's, gathered into at most eight rectangles, or the whole window when a layer that moves
//! pixels its instances don't say (a turn, a blur, a shadow) is on screen or the change covers
//! most of it. Element shaders and masks redraw only their own bounds (anomalyco/rune#6502).

use crate::{launch, scene_lyrics};
use rune::Env;
use rune::render::{Instance, Kind};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (1280.0, 820.0);
const RECTS: usize = 8;
const MOST: f64 = 0.6;
/// How long the lyrics pane gets to settle after the lyrics land, before measuring.
const SETTLE: Duration = Duration::from_secs(1);

#[derive(Debug)]
enum Damage {
    Rects(Vec<[u32; 4]>),
    Whole(&'static str),
}

fn bits(i: &Instance) -> [u32; 32] {
    let mut out = [0; 32];
    let f = [i.rect, i.radii, i.fill, i.border, i.params, i.uv, i.clip];
    for (n, v) in f.iter().flatten().enumerate() {
        out[n] = v.to_bits();
    }
    out[28..].copy_from_slice(&i.fade);
    out
}

/// Why Rune would draw the whole window for these instances, as `Layers::in_place` says.
fn whole_layer(instances: &[Instance]) -> Option<&'static str> {
    instances.iter().filter(|i| i.kind() == Some(Kind::Layer)).find_map(|i| match i.params[3] {
        3.0 | 5.0 => Some("transform"),
        6.0 | 7.0 => Some("blur"),
        8.0 => Some("drop shadow"),
        _ if i.params[2] > 0.0 => Some("blur"),
        _ if i.border[1] != 0.0 => Some("turn"),
        _ => None,
    })
}

fn near(a: [u32; 4], b: [u32; 4]) -> bool {
    a[0] <= b[2] + 16 && b[0] <= a[2] + 16 && a[1] <= b[3] + 16 && b[1] <= a[3] + 16
}

fn join(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn area(r: [u32; 4]) -> u64 {
    u64::from(r[2] - r[0]) * u64::from(r[3] - r[1])
}

fn add(rects: &mut Vec<[u32; 4]>, r: [u32; 4]) {
    if let Some(i) = rects.iter().position(|q| near(*q, r)) {
        let merged = join(rects.swap_remove(i), r);
        return add(rects, merged);
    }
    if rects.len() < RECTS {
        rects.push(r);
        return;
    }
    let i = (0..rects.len()).min_by_key(|&i| area(join(rects[i], r)) - area(rects[i])).unwrap_or(0);
    let merged = join(rects.swap_remove(i), r);
    add(rects, merged);
}

fn bounds(i: &Instance, size: (u32, u32)) -> Option<[u32; 4]> {
    let (x0, y0, x1, y1) = i.damage_quad_bounds()?;
    let c = i.clip;
    let (x0, y0) = ((x0.max(c[0]) - 1.0).floor().max(0.0), (y0.max(c[1]) - 1.0).floor().max(0.0));
    let (x1, y1) = ((x1.min(c[2]) + 1.0).ceil().min(size.0 as f32), (y1.min(c[3]) + 1.0).ceil().min(size.1 as f32));
    (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, x1 as u32, y1 as u32])
}

fn damage(old: &[Instance], new: &[Instance], size: (u32, u32)) -> Damage {
    if let Some(why) = whole_layer(new).or_else(|| whole_layer(old)) {
        return Damage::Whole(why);
    }
    let mut count: HashMap<[u32; 32], i32> = HashMap::new();
    for i in old {
        *count.entry(bits(i)).or_default() += 1;
    }
    for i in new {
        *count.entry(bits(i)).or_default() -= 1;
    }
    let mut rects = Vec::new();
    for i in old.iter().chain(new) {
        let Some(n) = count.get_mut(&bits(i)) else { continue };
        if *n == 0 {
            continue;
        }
        *n -= n.signum();
        if let Some(b) = bounds(i, size) {
            add(&mut rects, b);
        }
    }
    let total: u64 = rects.iter().map(|r| area(*r)).sum();
    if total as f64 > MOST * (size.0 * size.1) as f64 {
        return Damage::Whole("most of the window");
    }
    Damage::Rects(rects)
}

/// Plays the demo with the lyrics pane open for a few seconds of real time (the player's clock
/// is the wall clock) and reports what each frame would redraw. Each frame moves the animations on
/// by the time that passed, as a window does, so a slow machine has the pane's fade done in time.
#[test]
fn lyrics_playback_redraws_only_what_moves() {
    let l = launch(true);
    let size = (SIZE.0 as u32, SIZE.1 as u32);
    let mut rt = l.app.headless_runtime(SIZE, Env::new(true, 1.0));
    scene_lyrics(&mut rt.state);
    rt.invalidate();
    let pace = Duration::from_secs_f64(1.0 / 60.0);
    let mut last = Instant::now();
    let mut dt = || std::mem::replace(&mut last, Instant::now()).elapsed().as_secs_f64();
    let started = Instant::now();
    // Until the lyrics are in and have settled, in the intro's ring. A cold machine gets them late.
    let mut ready = None;
    while ready.is_none_or(|at: Instant| at.elapsed() < SETTLE) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the demo lyrics landed: {:?}",
            rt.state.lyrics_view.status()
        );
        rt.frame(dt());
        if ready.is_none() && rt.state.lyrics_view.status() == &prune_lyrics::ui::LyricsStatus::Ready {
            ready = Some(Instant::now());
        }
        std::thread::sleep(pace);
    }
    let landed = started.elapsed() - SETTLE;
    let mut prev = rt.instances().to_vec();
    let mut commits = rt.frame_damage().commit;
    let (mut fractions, mut whole, mut rebuilds) = (Vec::new(), HashMap::<&str, usize>::new(), 0);
    // The frames over the limit: when they came, where the song was and what they redrew.
    let mut large = Vec::new();
    let window = f64::from(size.0) * f64::from(size.1);
    let measured = Instant::now();
    // The intro's ring fills, then the first lines sweep under it.
    while measured.elapsed() < Duration::from_secs(7) {
        rt.frame(dt());
        let d = damage(&prev, rt.instances(), size);
        let fd = rt.frame_damage();
        if fd.commit != commits {
            rebuilds += 1;
            commits = fd.commit;
        }
        let f = match &d {
            Damage::Whole(why) => {
                *whole.entry(why).or_default() += 1;
                1.0
            }
            Damage::Rects(r) => r.iter().map(|r| area(*r) as f64).sum::<f64>() / window,
        };
        if std::env::var_os("PRUNE_DAMAGE_FRAMES").is_some() {
            eprintln!("{f:.4} {d:?}");
        }
        if f >= 0.1 && large.len() < 8 {
            let at = rt.state.snap.clock.now();
            large.push(format!("{:.2}s (song {at:.2}s): {:.1}% {d:?}", measured.elapsed().as_secs_f64(), f * 100.0));
        }
        fractions.push(f);
        prev = rt.instances().to_vec();
        std::thread::sleep(pace);
    }
    let n = fractions.len();
    let mean = fractions.iter().sum::<f64>() / n as f64;
    let mut sorted = fractions.clone();
    sorted.sort_by(f64::total_cmp);
    let p = |q: f64| sorted[((n - 1) as f64 * q) as usize];
    let drawn = fractions.iter().filter(|f| **f > 0.0).count();
    eprintln!(
        "lyrics damage over {n} frames: mean {:.2}% of the window, p50 {:.2}%, p95 {:.2}%, max {:.2}%; \
         {drawn} frames drew, whole {whole:?}; {rebuilds} view commits",
        mean * 100.0,
        p(0.5) * 100.0,
        p(0.95) * 100.0,
        p(1.0) * 100.0,
    );
    assert!(whole.is_empty(), "no frame redraws the whole window: {whole:?}");
    assert!(
        p(0.95) < 0.1,
        "a frame redraws a tenth of the window at most (p95 {:.2}%, lyrics in after {landed:.2?}):\n{}",
        p(0.95) * 100.0,
        large.join("\n")
    );
}
