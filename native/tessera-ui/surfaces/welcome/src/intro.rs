//! The intro's numbers (ui/hello.slint draws it): the mosaic's tiles, the
//! badge's outline, and the dot ripple, as the reference has them
//! (intro-options.html: land() and the J/K branch). Plain logic, tested.
//!
//! The ripple's dots are drawn the cheap way: one texel per dot (their
//! colours and how lit they are, a tiny image made each frame) shown under
//! a still mask of round holes (black everywhere else: the intro is pure
//! black, so the mask is exact). Two full-screen pictures, no blur, a few
//! kilobytes a frame.

use std::f32::consts::PI;

/// The edge light's colours: blue, violet, pink, amber
pub const COL: [[u8; 3]; 4] = [[0x0a, 0x84, 0xff], [0x8a, 0x6c, 0xff], [0xff, 0x5f, 0xa2], [0xff, 0xb5, 0x47]];

/// When the badge has closed up (ms): the punch, the ripple's start
pub const DONE_MS: f32 = 2770.0;
/// The ripple: out to the edges, then its afterglow fades
pub const RIPPLE_MS: f32 = 2300.0;
pub const RIPPLE_FADE_MS: f32 = 1100.0;

/// J (the island pours the tiles) or K (they drift in from the edges)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    J,
    K,
}

impl Variant {
    pub fn of(s: &str) -> Option<Variant> {
        match s.trim() {
            "J" | "j" => Some(Variant::J),
            "K" | "k" => Some(Variant::K),
            _ => None,
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Variant::J => "J",
            Variant::K => "K",
        }
    }
    /// One of the two at random (a new person's, chosen once and kept)
    pub fn random(seed: u64) -> Variant {
        // (a few rounds of splitmix: the clock's low bits alone repeat)
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        if (z ^ (z >> 31)) & 1 == 0 { Variant::J } else { Variant::K }
    }
}

/// The stage in the reference's units: k is 1 at 1280 wide
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stage {
    pub w: f32,
    pub h: f32,
    pub k: f32,
    pub cx: f32,
    /// the badge's centre and radius
    pub bcy: f32,
    pub r2: f32,
}

impl Stage {
    pub fn new(w: f32, h: f32) -> Stage {
        let k = w / 1280.0;
        Stage { w, h, k, cx: w / 2.0, bcy: h * 0.33 + 8.0 * k, r2: 62.5 * k }
    }
}

/// A tile: where it lands, where it starts, when it leaves (ms), its colour, its size
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    pub tx: f32,
    pub ty: f32,
    pub sx: f32,
    pub sy: f32,
    pub d0: f32,
    pub col: usize,
    pub g: f32,
}

/// The badge's radius at an angle (12 soft lobes), 1 the badge's radius
pub fn lobe(a: f32) -> f32 {
    1.0 + 0.075 * (12.0 * a).cos()
}

/// The fraction part of |sin(i * 91.7) * 1e4| (the reference's scatter)
fn scatter(i: usize) -> f32 {
    let v = ((i as f64) * 91.7).sin().abs() * 1e4;
    (v - v.floor()) as f32
}

/// The mosaic: the badge's ring cut into tiles (a grid of 10 at 1280),
/// outer ones first, each with where it comes from
pub fn tiles(s: Stage, v: Variant) -> Vec<Tile> {
    let g = 10.0 * s.k;
    let rr = s.r2;
    let mut cells: Vec<(f32, f32, f32)> = Vec::new();
    let mut y = -rr * 1.1;
    while y <= rr * 1.1 {
        let mut x = -rr * 1.1;
        while x <= rr * 1.1 {
            let r = x.hypot(y);
            let rim = rr * lobe(y.atan2(x));
            if r <= rim - g * 0.3 && r >= rr * 0.55 + g * 0.3 {
                cells.push((x, y, r));
            }
            x += g;
        }
        y += g;
    }
    cells.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    let n = cells.len().max(1) as f32;
    let (pour0, pour_len) = match v {
        Variant::J => (900.0, 1500.0),
        Variant::K => (300.0, 2100.0),
    };
    // (the island as the tiles leave it: 130 wide, its bottom at 40, at 1280)
    let (iw, ib) = (130.0 * s.k, 40.0 * s.k);
    cells
        .iter()
        .enumerate()
        .map(|(i, &(x, y, _))| {
            let sd = scatter(i);
            let (sx, sy) = match v {
                Variant::J => (s.cx + ((i as f32) * 12.9898).sin() * iw * 0.3, ib),
                Variant::K => match i % 4 {
                    0 => (sd * s.w, -30.0 * s.k),
                    1 => (sd * s.w, s.h + 30.0 * s.k),
                    2 => (-30.0 * s.k, sd * s.h),
                    _ => (s.w + 30.0 * s.k, sd * s.h),
                },
            };
            Tile { tx: s.cx + x, ty: s.bcy + y, sx, sy, d0: pour0 + i as f32 / n * pour_len * 0.7, col: i % 4, g }
        })
        .collect()
}

/// The badge's outline as Path commands, in a -1.1..1.1 box (1: its radius)
pub fn badge_path(scale: f32) -> String {
    let n = 96;
    let mut out = String::new();
    for i in 0..n {
        let a = i as f32 / n as f32 * 2.0 * PI;
        let r = scale * lobe(a);
        out.push_str(&format!("{} {:.4} {:.4} ", if i == 0 { "M" } else { "L" }, r * a.cos(), r * a.sin()));
    }
    out.push('Z');
    out
}

/// The dot grid: its step and size in dots
pub fn grid(s: Stage) -> (f32, usize, usize) {
    let step = 16.0 * s.k;
    (step, (s.w / step).ceil() as usize, (s.h / step).ceil() as usize)
}

fn eo(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn cl(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// The ripple at `ms` on the intro's clock: each dot's colour and how lit
/// (RGBA, one texel a dot, straight alpha); None before and after it
pub fn dots(s: Stage, ms: f32) -> Option<(usize, usize, Vec<u8>)> {
    let rt = ms - DONE_MS;
    if !(0.0..=RIPPLE_MS + RIPPLE_FADE_MS).contains(&rt) {
        return None;
    }
    let (step, cols, rows) = grid(s);
    let wave = eo(cl(rt / RIPPLE_MS)) * s.w.hypot(s.h) * 0.72;
    let fade = 1.0 - cl((rt - RIPPLE_MS) / RIPPLE_FADE_MS);
    let mut px = vec![0u8; cols * rows * 4];
    for j in 0..rows {
        for i in 0..cols {
            let (x, y) = (step / 2.0 + i as f32 * step, step / 2.0 + j as f32 * step);
            let d = (x - s.cx).hypot(y - s.bcy);
            if d < s.r2 * 1.2 {
                continue;
            }
            let on = cl(1.0 - (d - wave).abs() / (80.0 * s.k));
            let a = on.max(if d < wave { 0.14 * fade } else { 0.0 });
            if a <= 0.01 {
                continue;
            }
            let c = COL[((d / (60.0 * s.k)).floor() as usize) % 4];
            let o = (j * cols + i) * 4;
            px[o..o + 4].copy_from_slice(&[c[0], c[1], c[2], (a * 255.0).round() as u8]);
        }
    }
    Some((cols, rows, px))
}

/// The mask the dots show through: black, a round hole at each dot's
/// centre (antialiased), at `scale` pixels a logical pixel
pub fn mask(s: Stage, scale: f32) -> (usize, usize, Vec<u8>) {
    let (step, cols, rows) = grid(s);
    let (w, h) = (((cols as f32) * step * scale).round() as usize, ((rows as f32) * step * scale).round() as usize);
    let hole = 2.2 * s.k * scale;
    let st = step * scale;
    let mut px = vec![0u8; w * h * 4];
    for y in 0..h {
        let fy = y as f32 + 0.5;
        let dy = (fy % st) - st / 2.0;
        for x in 0..w {
            let fx = x as f32 + 0.5;
            let dx = (fx % st) - st / 2.0;
            let d = dx.hypot(dy);
            let a = cl(d - hole + 0.5);
            px[(y * w + x) * 4 + 3] = (a * 255.0).round() as u8;
        }
    }
    (w, h, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mosaic_fills_the_badges_ring_outer_first() {
        let s = Stage::new(1920.0, 1080.0);
        for v in [Variant::J, Variant::K] {
            let t = tiles(s, v);
            assert!((60..250).contains(&t.len()), "{} tiles", t.len());
            // outer to inner, in order of leaving
            let r = |x: &Tile| (x.tx - s.cx).hypot(x.ty - s.bcy);
            assert!(r(&t[0]) > r(&t[t.len() - 1]));
            assert!(t.windows(2).all(|w| w[0].d0 <= w[1].d0));
            // every tile lands inside the badge's ring
            assert!(t.iter().all(|x| r(x) <= s.r2 * 1.08 && r(x) >= s.r2 * 0.55));
            assert!(t.last().unwrap().d0 + 560.0 <= DONE_MS, "all in before the badge has closed up");
        }
        // J pours from the island at the top; K comes from beyond the edges
        assert!(tiles(s, Variant::J).iter().all(|x| x.sy < 100.0 && (x.sx - s.cx).abs() < 80.0));
        assert!(tiles(s, Variant::K).iter().all(|x| x.sx < 0.0 || x.sx > s.w || x.sy < 0.0 || x.sy > s.h));
    }

    #[test]
    fn the_ripple_rolls_out_and_fades() {
        let s = Stage::new(1920.0, 1080.0);
        assert!(dots(s, 1000.0).is_none(), "not before the badge closes up");
        assert!(dots(s, DONE_MS + RIPPLE_MS + RIPPLE_FADE_MS + 10.0).is_none());
        let (cols, rows, early) = dots(s, DONE_MS + 300.0).unwrap();
        assert_eq!((cols, rows), (80, 45));
        let lit = |p: &[u8]| p.chunks(4).filter(|c| c[3] > 0).count();
        let (_, _, late) = dots(s, DONE_MS + 2000.0).unwrap();
        assert!(lit(&late) > lit(&early), "it spreads");
        let (_, _, gone) = dots(s, DONE_MS + RIPPLE_MS + RIPPLE_FADE_MS - 1.0).unwrap();
        assert!(gone.chunks(4).all(|c| c[3] < 40), "it fades");
        // (none on the badge itself)
        let (step, ..) = grid(s);
        let (i, j) = ((s.cx / step) as usize, (s.bcy / step) as usize);
        assert_eq!(early[(j * cols + i) * 4 + 3], 0);
    }

    #[test]
    fn the_mask_has_a_hole_at_each_dot() {
        let s = Stage::new(1280.0, 720.0);
        let (w, h, m) = mask(s, 1.0);
        let (step, cols, rows) = grid(s);
        assert_eq!((w, h), ((cols as f32 * step).round() as usize, (rows as f32 * step).round() as usize));
        let at = |x: f32, y: f32| m[((y as usize) * w + x as usize) * 4 + 3];
        assert_eq!(at(step / 2.0, step / 2.0), 0, "a dot's centre shows");
        assert_eq!(at(1.0, 1.0), 255, "between them, black");
    }

    #[test]
    fn one_or_the_other_kept() {
        assert_eq!(Variant::of("K"), Some(Variant::K));
        assert_eq!(Variant::of("x"), None);
        let picks: Vec<Variant> = (0..64).map(Variant::random).collect();
        assert!(picks.contains(&Variant::J) && picks.contains(&Variant::K), "both get picked");
        assert_eq!(Variant::random(7), Variant::random(7));
        assert!(badge_path(1.0).starts_with("M 1.0750 0.0000") && badge_path(0.55).ends_with('Z'));
    }
}
