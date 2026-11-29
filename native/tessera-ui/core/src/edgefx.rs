//! Circle to Search's screen-edge light, drawn here a frame at a time (the
//! looks Slint's shapes can't make: fields of light, a dot grid); the
//! assistant draws the same light while it listens and thinks (`assist`,
//! below; the menu bar's assistant.rs). Setting
//! `circle.glow`: "dots" (the default), "siri", "gemini", "ripple",
//! "vignette", or "bands" (the gradient bands in circle.slint, not drawn here).
//!
//! Two pictures, stretched over the screen: `soft`, a quarter of the
//! screen's size (the light is soft, so that's plenty), and for the dot grid
//! `dots`, half its size, the dots splatted one by one. Each pixel is the
//! light premultiplied with its brightest channel as alpha, which over the
//! frozen screen comes out close to a "screen" blend.
//!
//! The formulas are the previews' (tessera-verify/c2s-styles/render.py), in
//! its units: the screen's height is 540 of them, whatever its size.

use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Style {
    Bands,
    #[default]
    Dots,
    Siri,
    Gemini,
    Ripple,
    Vignette,
}

impl Style {
    pub fn from_cfg(s: &str) -> Style {
        match s {
            "bands" => Style::Bands,
            "siri" => Style::Siri,
            "gemini" => Style::Gemini,
            "ripple" => Style::Ripple,
            "vignette" => Style::Vignette,
            _ => Style::Dots,
        }
    }
    /// The style chosen, as this computer can draw it: a field of light is
    /// worked out a pixel at a time on the CPU and uploaded 20 times a
    /// second, too much where the GPU is the CPU too (llvmpipe): the plain
    /// bands there (circle.slint's own, no pictures)
    pub fn for_renderer(self, software: bool) -> Style {
        if software {
            Style::Bands
        } else {
            self
        }
    }
    /// The setting's style on this computer (tessera_core::egl::software)
    pub fn chosen(cfg: &str) -> Style {
        Style::from_cfg(cfg).for_renderer(crate::egl::software())
    }
    /// The index circle.slint's `edge-style` takes (0: its own bands)
    pub fn index(self) -> i32 {
        match self {
            Style::Bands => 0,
            Style::Dots => 1,
            Style::Siri => 2,
            Style::Gemini => 3,
            Style::Ripple => 4,
            Style::Vignette => 5,
        }
    }
}

/// The settings' list: (config value, label)
pub const CHOICES: [(&str, &str); 6] = [
    ("dots", "Dot ripple"),
    ("siri", "Glow"),
    ("gemini", "Pool"),
    ("ripple", "Ripple to rim"),
    ("vignette", "Colour vignette"),
    ("bands", "Bands"),
];

/// The previews' loop: wave terms make whole cycles in it
const T: f32 = 4.0;
const H_UNITS: f32 = 540.0;
/// soft texels per logical px (a quarter), dots texels (a half)
const SOFT_DIV: f32 = 4.0;
const DOTS_DIV: f32 = 2.0;
/// the dot grid's spacing, in units
const G9: f32 = 14.0;
/// The ripple from where it opened runs this much faster than the previews'
/// (subtle: over quickly)
const RIPPLE_SPEED: f32 = 1.5;
/// How far the light reaches in, of the previews' (a quieter edge); once
/// something is circled, a quarter of that
pub const SPREAD: f32 = 0.5;
pub const SPREAD_CHOSEN: f32 = 0.25;

type Rgb = [f32; 3];
pub type Buf = SharedPixelBuffer<Rgba8Pixel>;

/// A field's value at each soft texel (fixed for a size and an origin)
#[derive(Default)]
struct Fields {
    w: usize,
    h: usize,
    /// units per texel
    step: f32,
    x: Vec<f32>,
    y: Vec<f32>,
    ds: Vec<f32>,
    s: Vec<f32>,
    rp: Vec<f32>,
    ang: Vec<f32>,
    /// the vignette's: distance to each corner, and each corner's weight
    cd: Vec<[f32; 4]>,
    cw: Vec<[f32; 4]>,
}

#[derive(Default)]
pub struct Fx {
    pub style: Style,
    /// the screen in units
    wu: f32,
    hu: f32,
    /// the origin (pointer or bottom centre), units
    px: f32,
    py: f32,
    /// logical px
    size: (f32, f32),
    /// logical px a unit
    unit: f32,
    f: Fields,
    pal: [Rgb; 4],
    /// the dot grid's resting sizes
    dots_w: usize,
    dots_h: usize,
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
fn ease_out(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}
fn spring(x: f32) -> f32 {
    let x = x.max(0.0);
    1.0 - (-5.0 * x).exp() * (7.5 * x).cos()
}
/// Travelling sines: (amplitude, cycles along s, cycles per loop, phase)
fn wave(s: f32, t: f32, terms: &[(f32, f32, f32, f32)]) -> f32 {
    terms.iter().map(|(a, k, n, ph)| a * (TAU * (k * s + n * t / T) + ph).sin()).sum()
}

/// `wave` over s in 0..1, sampled (looked up per pixel)
struct Table([f32; 513]);
impl Table {
    fn new(t: f32, terms: &[(f32, f32, f32, f32)]) -> Table {
        let mut a = [0.0; 513];
        for (i, v) in a.iter_mut().enumerate() {
            *v = wave(i as f32 / 512.0, t, terms);
        }
        Table(a)
    }
    fn at(&self, s: f32) -> f32 {
        let f = s.rem_euclid(1.0) * 512.0;
        let i = (f as usize).min(511);
        let fr = f - i as f32;
        self.0[i] * (1.0 - fr) + self.0[i + 1] * fr
    }
}

const SIRI: [(f32, f32, f32, f32); 5] = [(0.32, 2.0, 1.0, 0.0), (0.24, 3.0, -2.0, 1.3), (0.16, 5.0, 3.0, 2.1), (0.10, 7.0, -2.0, 0.4), (0.06, 11.0, 3.0, 3.3)];
const GEM: [(f32, f32, f32, f32); 5] = [(0.28, 1.0, 1.0, 0.3), (0.20, 2.0, -1.0, 1.1), (0.14, 3.0, 2.0, 2.0), (0.09, 5.0, -3.0, 0.7), (0.05, 8.0, 2.0, 1.9)];
const RIM9: [(f32, f32, f32, f32); 2] = [(0.6, 3.0, -1.0, 0.0), (0.4, 5.0, 2.0, 1.0)];
const RIM13: [(f32, f32, f32, f32); 3] = [(0.5, 2.0, 1.0, 0.3), (0.3, 3.0, -2.0, 1.7), (0.2, 7.0, 1.0, 0.9)];
const EDGE14: [(f32, f32, f32, f32); 3] = [(0.5, 2.0, 1.0, 0.0), (0.3, 3.0, -1.0, 2.1), (0.2, 5.0, 2.0, 0.8)];

fn rgb(c: slint::Color) -> Rgb {
    [c.red() as f32 / 255.0, c.green() as f32 / 255.0, c.blue() as f32 / 255.0]
}
fn hex(v: u32) -> Rgb {
    [((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0]
}
fn mix(a: Rgb, b: Rgb, f: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]
}
fn add(a: &mut Rgb, c: Rgb, k: f32) {
    a[0] += c[0] * k;
    a[1] += c[1] * k;
    a[2] += c[2] * k;
}

impl Fx {
    /// The glass palette, or the wallpaper's Material tones
    pub fn palette(&mut self, material: Option<[slint::Color; 4]>) {
        self.pal = match material {
            // (the tones are pastel in the dark scheme: as light, they'd read
            // as white; the same hues, fuller)
            Some(c) => c.map(|c| vivid(rgb(c))),
            None => [hex(0x3d82ff), hex(0xa463ff), hex(0xff5aa8), hex(0xff9d45)],
        };
    }
    /// The cyclic palette, ph in turns
    fn pal(&self, ph: f32) -> Rgb {
        let f = ph.rem_euclid(1.0) * 4.0;
        let i = (f as usize).min(3);
        let fr = f - i as f32;
        let fr = fr * fr * (3.0 - 2.0 * fr);
        mix(self.pal[i], self.pal[(i + 1) % 4], fr)
    }

    /// A screen of `w`×`h` logical px, the light starting at (ox, oy)
    pub fn setup(&mut self, style: Style, w: f32, h: f32, ox: f32, oy: f32) {
        self.setup_units(style, w, h, ox, oy, h / H_UNITS);
    }

    /// The same at `u` logical px a unit (the screen's own: its height is
    /// 540 units). The hold's light inside Search's field is drawn at the
    /// field's size with a finer unit (`hold::FIELD_UNIT`), so its dots and
    /// waves are the screen's, smaller, not stretched
    pub fn setup_units(&mut self, style: Style, w: f32, h: f32, ox: f32, oy: f32, u: f32) {
        let u = if u.is_finite() && u > 0.01 { u } else { h / H_UNITS };
        self.style = style;
        self.size = (w, h);
        self.unit = u;
        self.wu = w / u;
        self.hu = h / u;
        self.px = ox / u;
        self.py = oy / u;
        let sw = (w / SOFT_DIV).ceil().max(1.0) as usize;
        let sh = (h / SOFT_DIV).ceil().max(1.0) as usize;
        let step = SOFT_DIV / u;
        let (wu, hu) = (self.wu, self.hu);
        let per = 2.0 * (wu + hu);
        let mut f = Fields { w: sw, h: sh, step, ..Default::default() };
        let n = sw * sh;
        for v in [&mut f.x, &mut f.y, &mut f.ds, &mut f.s, &mut f.rp, &mut f.ang] {
            v.reserve(n);
        }
        let corners = [(0.0, 0.0), (wu, 0.0), (wu, hu), (0.0, hu)];
        for j in 0..sh {
            for i in 0..sw {
                let x = (i as f32 + 0.5) * step;
                let y = (j as f32 + 0.5) * step;
                f.x.push(x);
                f.y.push(y);
                f.ds.push(soft_dist(x, y, wu, hu));
                f.s.push(perimeter(x, y, wu, hu, per));
                f.rp.push((x - self.px).hypot(y - self.py));
                f.ang.push((y - self.py).atan2(x - self.px));
                if style == Style::Vignette {
                    let cd = corners.map(|(cx, cy)| (x - cx).hypot(y - cy));
                    let w4 = cd.map(|d| (-(d / 600.0).powi(2)).exp());
                    let sum: f32 = w4.iter().sum::<f32>() + 1e-4;
                    f.cd.push(cd);
                    f.cw.push(w4.map(|v| v / sum));
                }
            }
        }
        self.f = f;
        self.dots_w = (w / DOTS_DIV).ceil().max(1.0) as usize;
        self.dots_h = (h / DOTS_DIV).ceil().max(1.0) as usize;
    }

    /// How long (its own clock, s) the style's opening takes to reach the
    /// farthest edge from where it starts: the dot ripple's and the ripple's
    /// rings travel from the origin; the glow, the pool and the vignette come
    /// in from the edges on their own curves
    pub fn reach_t(&self) -> f32 {
        let far = [(0.0, 0.0), (self.wu, 0.0), (0.0, self.hu), (self.wu, self.hu)].iter().map(|(x, y)| (x - self.px).hypot(y - self.py)).fold(0.0f32, f32::max);
        match self.style {
            Style::Dots => far / (620.0 * RIPPLE_SPEED),
            Style::Ripple => far / (700.0 * RIPPLE_SPEED),
            Style::Siri => 0.8,
            Style::Gemini | Style::Vignette => 1.0,
            Style::Bands => 0.6,
        }
    }

    /// The pictures at `t` s since it opened, the light reaching `sp` of its
    /// full spread in from the edges: (soft, dots), premultiplied
    pub fn frame(&self, t: f32, sp: f32) -> (Buf, Option<Buf>) {
        let sp = sp.clamp(0.05, 1.0);
        let mut soft = SharedPixelBuffer::<Rgba8Pixel>::new(self.f.w as u32, self.f.h as u32);
        let mut dots = None;
        match self.style {
            Style::Bands => {}
            Style::Siri => self.siri(t, sp, soft.make_mut_slice()),
            Style::Gemini => self.gemini(t, sp, soft.make_mut_slice()),
            Style::Ripple => self.ripple(t, sp, soft.make_mut_slice()),
            Style::Vignette => self.vignette(t, sp, soft.make_mut_slice()),
            Style::Dots => {
                let mut d = SharedPixelBuffer::<Rgba8Pixel>::new(self.dots_w as u32, self.dots_h as u32);
                self.dot_grid(t, sp, soft.make_mut_slice(), d.make_mut_slice());
                dots = Some(d);
            }
        }
        (soft, dots)
    }

    fn siri(&self, t: f32, sp: f32, out: &mut [Rgba8Pixel]) {
        let g = spring(t / 0.8);
        let op = smoothstep(0.0, 0.25, t);
        let flash = 1.0 + 0.5 * (-((t - 0.35) / 0.25).powi(2)).exp();
        let tab = Table::new(t, &SIRI);
        let f = &self.f;
        for k in 0..out.len() {
            let ds = f.ds[k];
            if ds > 200.0 {
                continue;
            }
            let w = tab.at(f.s[k]);
            let depth = (30.0 * sp * (1.0 + 0.75 * w) * g).max(0.5);
            // (past 3.2 depths the light is under 1/255)
            if ds > 3.2 * depth && ds > 15.0 {
                continue;
            }
            let i = (-(ds / depth).powf(1.7)).exp();
            let crest = 0.65 + 0.45 * w.clamp(-1.0, 1.0);
            let col = self.pal(f.s[k] + t / T + 0.10 * w + ds / 140.0);
            let core = (-ds / 2.5).exp() * 0.35 * g * op;
            let a = i * crest * 0.95 * flash * op;
            out[k] = px([col[0] * a + core, col[1] * a + core, col[2] * a + core]);
        }
    }

    fn gemini(&self, t: f32, sp: f32, out: &mut [Rgba8Pixel]) {
        let rise = ease_out(t / 1.0);
        let op = smoothstep(0.0, 0.2, t);
        let breathe = 0.88 + 0.12 * (TAU * 2.0 * t / T + 0.4).sin();
        let f = &self.f;
        let (wu, hu) = (self.wu, self.hu);
        // per column: the pool's height and colour
        let blobs: [(u32, f32, f32, f32, f32); 5] = [(0x3d82ff, 1.0, 0.0, 0.25, 0.22), (0x6fb6ff, -1.0, 1.7, 0.75, 0.2), (0xa463ff, 2.0, 2.9, 0.5, 0.35), (0xff5aa8, -1.0, 4.1, 0.6, 0.3), (0x3d82ff, 1.0, 5.0, 0.85, 0.15)];
        let material = self.pal[0] != hex(0x3d82ff);
        let cols: Vec<(f32, Rgb)> = (0..f.w)
            .map(|i| {
                let x = f.x[i];
                let hw = wave(x / wu, t, &GEM);
                let h = (80.0 * sp * (1.0 + 0.7 * hw) * breathe * rise).max(0.5);
                let (mut num, mut den) = ([0.0f32; 3], 1e-4f32);
                for (j, (c, n, ph, cx0, amp)) in blobs.iter().enumerate() {
                    let c = if material { self.pal[[0, 1, 2, 3, 0][j]] } else { hex(*c) };
                    let bx = wu * (cx0 + amp * (TAU * n * t / T + ph).sin());
                    let wg = (-((x - bx) / 170.0).powi(2)).exp();
                    add(&mut num, c, wg);
                    den += wg;
                }
                (h, num.map(|v| v / den))
            })
            .collect();
        let side_fall = 240.0 * sp * rise + 1.0;
        let haze_fall = 260.0 * sp * rise + 1.0;
        for k in 0..out.len() {
            let i = k % f.w;
            let (h, col) = cols[i];
            let x = f.x[k];
            let yb = hu - f.y[k];
            let pool = if yb < 6.0 * h { (-(yb / h).powf(1.5)).exp() } else { 0.0 };
            let side = if x < 80.0 || wu - x < 80.0 {
                ((-(x / (16.0 * sp)).powf(1.3)).exp() + (-((wu - x).max(0.0) / (16.0 * sp)).powf(1.3)).exp()) * (-yb / side_fall).exp() * 0.55
            } else {
                0.0
            };
            let haze = (-yb / haze_fall).exp() * 0.10;
            let a = (pool * 0.95 + side + haze) * op;
            if a < 0.002 {
                continue;
            }
            out[k] = px(col.map(|c| c * a));
        }
    }

    fn dot_grid(&self, t: f32, sp: f32, soft: &mut [Rgba8Pixel], dots: &mut [Rgba8Pixel]) {
        let tr = t * RIPPLE_SPEED;
        let r = tr * 620.0;
        let fade = (-tr / 1.6).exp() * smoothstep(0.0, 0.08, tr);
        let (rw, rw2) = (45.0 * sp, 40.0 * sp);
        let base = 0.11 * (-t / 1.8).exp() + 0.035;
        let tab = Table::new(t, &RIM9);
        let ring_at = |rp: f32| {
            let rd = rp - r;
            ((-(rd / rw).powi(2)).exp() + 0.45 * (-((rd + 110.0 * sp) / rw2).powi(2)).exp()) * fade
        };
        let rim_at = |ds: f32, s: f32, rp: f32| 1.5 * (-ds / (34.0 * sp)).exp() * smoothstep(-60.0, 60.0, r - rp) * (0.7 + 0.3 * tab.at(s));
        // the soft glow under the dots
        let f = &self.f;
        let ring_on = fade > 0.002;
        for k in 0..soft.len() {
            let rd = f.rp[k] - r;
            let ring = if ring_on && rd > -260.0 && rd < 140.0 { ring_at(f.rp[k]) } else { 0.0 };
            let rim = if f.ds[k] < 160.0 && r - f.rp[k] > -60.0 { rim_at(f.ds[k], f.s[k], f.rp[k]) } else { 0.0 };
            if ring + rim < 0.01 {
                continue;
            }
            let mut c = [0.0; 3];
            add(&mut c, self.pal(f.ang[k] / TAU + 0.1), ring * 0.10);
            add(&mut c, self.pal(f.s[k] - t / T), rim * 0.10);
            soft[k] = px(c);
        }
        // the dots: each at its grid place, pushed out by the ripple
        let (wu, hu) = (self.wu, self.hu);
        let per = 2.0 * (wu + hu);
        let dstep = DOTS_DIV / self.unit; // units per dots texel
        let (dw, dh) = (self.dots_w as i32, self.dots_h as i32);
        let nx = (wu / G9).ceil() as i32;
        let ny = (hu / G9).ceil() as i32;
        for gy in 0..ny {
            for gx in 0..nx {
                let x = (gx as f32 + 0.5) * G9;
                let y = (gy as f32 + 0.5) * G9;
                let rp = (x - self.px).hypot(y - self.py);
                let ds = soft_dist(x, y, wu, hu);
                let s = perimeter(x, y, wu, hu, per);
                let rd = rp - r;
                let ring = if ring_on && rd > -260.0 && rd < 140.0 { ring_at(rp) } else { 0.0 };
                let rim = if ds < 160.0 && r - rp > -60.0 { rim_at(ds, s, rp) } else { 0.0 };
                let disp = 9.0 * (-(rd / rw).powi(2)).exp() * (-rd / rw) * fade;
                let (ux, uy) = ((x - self.px) / (rp + 1e-3), (y - self.py) / (rp + 1e-3));
                // (the preview samples the grid at X - u·disp: the dot shows at + u·disp)
                let (cx, cy) = (x + ux * disp, y + uy * disp);
                let lit = (ring * 1.1 + rim).clamp(0.0, 1.5);
                let sigma = 0.85 + 1.4 * lit;
                let inten = base + lit * 0.95;
                let ringcol = self.pal((y - self.py).atan2(x - self.px) / TAU + 0.1);
                let rimcol = self.pal(s - t / T);
                let wsum = base + ring + rim + 1e-4;
                let mut col = [0.0; 3];
                add(&mut col, [1.0; 3], base * 0.9 / wsum);
                add(&mut col, ringcol, ring / wsum);
                add(&mut col, rimcol, rim / wsum);
                // a gaussian disc, in dots texels
                let (tx, ty) = (cx / dstep, cy / dstep);
                let sg = sigma / dstep;
                let rad = (sg * 2.2).ceil() as i32;
                let (ix, iy) = (tx.floor() as i32, ty.floor() as i32);
                for yy in (iy - rad).max(0)..=(iy + rad).min(dh - 1) {
                    for xx in (ix - rad).max(0)..=(ix + rad).min(dw - 1) {
                        let d = (xx as f32 + 0.5 - tx).hypot(yy as f32 + 0.5 - ty);
                        let a = (-(d / sg).powi(2)).exp() * inten;
                        if a < 0.004 {
                            continue;
                        }
                        let p = &mut dots[(yy * dw + xx) as usize];
                        let c = col.map(|v| v * a);
                        let prev = [p.r as f32 / 255.0, p.g as f32 / 255.0, p.b as f32 / 255.0];
                        *p = px([prev[0].max(c[0]), prev[1].max(c[1]), prev[2].max(c[2])]);
                    }
                }
            }
        }
    }

    fn ripple(&self, t: f32, sp: f32, out: &mut [Rgba8Pixel]) {
        let tr = t * RIPPLE_SPEED;
        let r = tr * 700.0;
        let tf = smoothstep(0.0, 0.08, tr) * (1.0 - smoothstep(1.2, 2.0, tr));
        let tab = Table::new(t, &RIM13);
        let f = &self.f;
        for k in 0..out.len() {
            let rp = f.rp[k];
            let rd = rp - r;
            let mut rings = 0.0;
            if tf > 0.001 && rd > -200.0 && rd < 40.0 {
                let mut amp = 1.0;
                for j in 0..3 {
                    let q = rd + j as f32 * 70.0 * sp;
                    rings += (-(q / (16.0 * sp)).powi(2)).exp() * amp;
                    amp *= 0.6;
                }
                rings *= (-rp / 700.0).exp() * tf;
            }
            let ds = f.ds[k];
            let mut rim = 0.0;
            if ds < 140.0 {
                let rimon = smoothstep(-40.0, 60.0, r - rp);
                let flash = (-((r - rp) / 90.0).powi(2)).exp();
                let depth = 24.0 * sp * (1.0 + 0.4 * tab.at(f.s[k]));
                rim = (-(ds / depth).powf(1.5)).exp() * (rimon * (0.8 + 0.2 * (TAU * (2.0 * t / T + 2.0 * f.s[k])).sin()) + 0.9 * flash);
            }
            if rings + rim < 0.003 {
                continue;
            }
            let mut c = [0.0; 3];
            add(&mut c, self.pal(f.ang[k] / TAU + 0.2), rings * 0.7);
            add(&mut c, self.pal(f.s[k] - t / T), rim * 0.9);
            out[k] = px(c);
        }
    }

    fn vignette(&self, t: f32, sp: f32, out: &mut [Rgba8Pixel]) {
        let g = ease_out(t / 1.0);
        let on = smoothstep(0.0, 0.2, t);
        let corners: [(f32, f32); 4] = [(1.0, 0.0), (-1.0, 1.5), (2.0, 3.0), (-1.0, 4.4)];
        let cj: [Rgb; 4] = std::array::from_fn(|j| self.pal(j as f32 / 4.0 + t / T));
        let rj: [f32; 4] = std::array::from_fn(|j| 170.0 * sp * (1.0 + 0.18 * (TAU * corners[j].0 * t / T + corners[j].1).sin()) * g + 1.0);
        let tab = Table::new(t, &EDGE14);
        let f = &self.f;
        for k in 0..out.len() {
            let mut c = [0.0; 3];
            let mut ecol = [0.0; 3];
            for j in 0..4 {
                let d = f.cd[k][j];
                if d < rj[j] * 3.0 {
                    add(&mut c, cj[j], (-(d / rj[j]).powi(2)).exp() * 0.28 * g);
                }
                add(&mut ecol, cj[j], f.cw[k][j]);
            }
            let ds = f.ds[k];
            if ds < 300.0 {
                let depth = (60.0 * sp * (1.0 + 0.35 * tab.at(f.s[k])) * g).max(0.5);
                let edge = (-(ds / depth).powf(1.3)).exp() * on;
                add(&mut c, ecol, edge * 0.42);
            }
            if c[0] + c[1] + c[2] < 0.004 {
                continue;
            }
            out[k] = px(c);
        }
    }
}

/// The same hue with at least 0.7 saturation and 0.95 value
fn vivid(c: Rgb) -> Rgb {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    if max <= 0.0 || max - min < 0.02 {
        return c;
    }
    let (s, v) = (((max - min) / max).max(0.7), max.max(0.95));
    // each channel's place between the min and the max, kept
    c.map(|x| v * (1.0 - s * (1.0 - (x - min) / (max - min))))
}

/// Light as a premultiplied pixel: its brightest channel the alpha
fn px(c: Rgb) -> Rgba8Pixel {
    let r = c[0].clamp(0.0, 1.0);
    let g = c[1].clamp(0.0, 1.0);
    let b = c[2].clamp(0.0, 1.0);
    let a = r.max(g).max(b);
    Rgba8Pixel { r: (r * 255.0) as u8, g: (g * 255.0) as u8, b: (b * 255.0) as u8, a: (a * 255.0) as u8 }
}

/// The distance to the nearest edge, the corners rounded (a soft minimum)
fn soft_dist(x: f32, y: f32, w: f32, h: f32) -> f32 {
    let k = 12.0;
    let m = x.min(w - x).min(y).min(h - y);
    // (relative to the nearest edge: no underflow far inside)
    let e = (-(x - m) / k).exp() + (-((w - x) - m) / k).exp() + (-(y - m) / k).exp() + (-((h - y) - m) / k).exp();
    (m - k * e.ln()).max(0.0)
}

/// 0..1 clockwise round the edge from the top-left corner, along the ray from the centre
fn perimeter(x: f32, y: f32, w: f32, h: f32, per: f32) -> f32 {
    let u = (x - w / 2.0) / (w / 2.0);
    let v = (y - h / 2.0) / (h / 2.0);
    let m = u.abs().max(v.abs()).max(1e-6);
    let ex = w / 2.0 + (w / 2.0) * u / m;
    let ey = h / 2.0 + (h / 2.0) * v / m;
    let hz = v.abs() >= u.abs();
    let s = if hz && v < 0.0 {
        ex
    } else if !hz && u > 0.0 {
        w + ey
    } else if hz {
        w + h + (w - ex)
    } else {
        2.0 * w + h + (h - ey)
    };
    (s / per).rem_euclid(1.0)
}


// ── The hold (Super+Space, option G: 29 Nov) ────────────────────────────
//
// While Super+Space is held (800 ms) Search's field lights up two ways at
// once: its whole border glows up with the hold (an accent stroke and a
// bloom, 0 to full), and inside it the edge light's own pattern, the style
// chosen (`circle.glow`), comes out from the field's centre and spreads to
// its rounded edges: `Fx` drawn at the field's size with a finer unit, its
// opening clock run by the hold (`inner_t`). Held to the end, the light
// breaks out of the field as one ripple, the same style's opening drawn
// round the screen from the field's centre (the assistant's light window,
// menu bar assistant.rs), on an ease-out over about half a second
// (`ripple_t`); it lands at the edges as the edge light, holds a moment and
// fades unless the assistant works (listening, thinking, speaking).
//
// The assistant's light setting (`assistant.light`) decides where it goes:
// round the screen, to the island's outline, or nowhere (the rim and the
// inner light only). Reduce motion: no inner spread, no ripple, one
// cross-fade of the rim and the light; battery saver: a short ripple.

pub mod hold {
    use super::Style;

    /// The inner light's unit: logical px a unit (the screen's is about 2 on
    /// a 1080 px screen; the field's light is drawn finer, at 1)
    pub const FIELD_UNIT: f32 = 1.0;
    /// Let go early: the rim and the inner light fade out over this long
    pub const RELEASE_MS: u64 = 160;
    /// Landed, the light holds this long before it fades (unless the assistant works)
    pub const LAND_HOLD_S: f32 = 0.6;
    pub const LAND_FADE_S: f32 = 0.6;

    /// Where the light goes (`assistant.light`)
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Reach {
        /// round the screen's edges (the default)
        Screen,
        /// to the island's outline (the island's own glow)
        Island,
        /// nowhere: the field's rim and inner light only
        Off,
    }

    impl Reach {
        pub fn from_cfg(s: &str) -> Reach {
            match s {
                "island" => Reach::Island,
                "off" => Reach::Off,
                _ => Reach::Screen,
            }
        }
    }

    /// What the hold shows, for the settings and the motion settings
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Plan {
        /// the style's pattern spreading inside the field (else the rim only)
        pub inner: bool,
        /// the ripple round the screen (the light window from the field's centre)
        pub ripple_screen: bool,
        /// the ripple to the island's outline
        pub ripple_island: bool,
        /// Reduce motion: one cross-fade of the rim and the light, nothing travels
        pub cross_fade: bool,
        /// the ripple's run
        pub ripple_ms: u64,
    }

    /// The style drawn inside the field: the chosen one; the bands (Slint's
    /// own, no pictures) as the dot grid's soft glow would be wrong, so a
    /// plain accent bloom (None) for them
    pub fn inner_style(style: Style) -> Option<Style> {
        match style {
            Style::Bands => None,
            s => Some(s),
        }
    }

    pub fn plan(style: Style, reach: Reach, reduce_motion: bool, saver: bool, ripple_ms: u64) -> Plan {
        let moving = !reduce_motion;
        Plan {
            inner: moving && inner_style(style).is_some(),
            ripple_screen: moving && reach == Reach::Screen,
            ripple_island: moving && reach == Reach::Island,
            cross_fade: reduce_motion,
            ripple_ms: if saver || reduce_motion { ripple_ms.min(super::assist::RIPPLE_SHORT_MS) } else { ripple_ms },
        }
    }

    fn clamp01(v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Ease-out (cubic), as the mockup's
    pub fn ease_out(x: f32) -> f32 {
        1.0 - (1.0 - clamp01(x)).powi(3)
    }

    /// The rim's strength: up with the hold (p 0..1); let go early, from
    /// where it was down to nothing over RELEASE_MS (`since_up` ms)
    pub fn rim(p: f32, since_up: Option<u64>) -> f32 {
        let p = clamp01(p);
        match since_up {
            None => p,
            Some(ms) => p * (1.0 - ms as f32 / RELEASE_MS as f32).max(0.0),
        }
    }

    /// The inner light's own clock for the hold's progress: its opening run
    /// from the field's centre to its edges (`reach`, Fx::reach_t at the
    /// field's size) as the hold goes from 0 to 1
    pub fn inner_t(p: f32, reach: f32) -> f32 {
        clamp01(p) * reach.max(0.05)
    }

    /// The ripple's own clock `el` ms after the hold's end: its opening run
    /// to the farthest edge (`reach`) on an ease-out over `dur` ms, then on
    /// at its own pace (the rim breathing, the ring gone past the edges)
    pub fn ripple_t(el_ms: f32, dur_ms: f32, reach: f32) -> f32 {
        let dur = dur_ms.max(1.0);
        let el = el_ms.max(0.0);
        if el < dur {
            reach * ease_out(el / dur)
        } else {
            reach + (el - dur) / 1000.0
        }
    }

    /// The light's opacity `el` ms after the hold's end while the assistant
    /// rests (typing): full as it travels and lands, then LAND_HOLD_S, then
    /// a fade over LAND_FADE_S. (Working, the assistant's own: assist::opacity)
    pub fn ripple_opacity(el_ms: f32, dur_ms: f32) -> f32 {
        let after = (el_ms - dur_ms.max(1.0)) / 1000.0 - LAND_HOLD_S;
        if after <= 0.0 {
            return 1.0;
        }
        let left = 1.0 - clamp01(after / LAND_FADE_S);
        left * left
    }

    /// The ripple's light is gone (its window can go)
    pub fn ripple_done(el_ms: f32, dur_ms: f32) -> bool {
        (el_ms - dur_ms.max(1.0)) / 1000.0 >= LAND_HOLD_S + LAND_FADE_S
    }

    /// Island only: the outline travelling from the field to the island, 0..1
    pub fn to_island(el_ms: f32, dur_ms: f32) -> f32 {
        ease_out(el_ms / dur_ms.max(1.0))
    }
}

// ── The assistant's light ───────────────────────────────────────────────
//
// Exactly Circle to Search's light (the style chosen in Settings →
// Appearance → Circle to Search → Edge light): the same pictures from
// `Fx` at Circle to Search's spread (`SPREAD`), its origin (the bottom
// centre, as when it opens from a key), its clock (twice as fast while the
// AI works), three quarters strong; the bands the same bands. The one thing
// the assistant changes is the whole light's opacity: while it listens,
// your voice (smoothed) between QUIET and 1; while it thinks, a gentle
// breathe; done, a fade. Never its shape or how far in it reaches.
// Battery saver and Reduce motion: one still frame, gone at once when done.

pub mod assist {
    /// What the assistant is doing, as the light shows it
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    pub enum Phase {
        #[default]
        Off,
        Listening,
        Thinking,
        Done,
        /// the hold's ripple landing as the light (its window's own fade,
        /// AsstLight `ripple-glow`): the pictures drawn, the opacity the
        /// window's, gone after RIPPLE_S
        Ripple,
    }

    /// The ripple's light lasts this long (the ring, the landing, the fade)
    pub const RIPPLE_S: f32 = 2.4;
    /// The ring's run (Super+Space held to its end): about half a second;
    /// battery saver, a short one; Reduce motion, a cross-fade as long
    pub const RIPPLE_MS: u64 = 500;
    pub const RIPPLE_SHORT_MS: u64 = 220;

    /// The ripple's run: TESSERA_ASSIST_RIPPLE_MS (100-20000, the sandbox's
    /// slow pictures) or RIPPLE_MS; battery saver or Reduce motion, the short one
    pub fn ripple_ms(env: Option<&str>, short: bool) -> u64 {
        if let Some(v) = env.and_then(|v| v.trim().parse::<u64>().ok()).filter(|v| (100..=20_000).contains(v)) {
            return v;
        }
        if short {
            RIPPLE_SHORT_MS
        } else {
            RIPPLE_MS
        }
    }

    impl Phase {
        /// From the assistant's stage (the host's `assistant.stage`)
        pub fn from_stage(stage: &str) -> Phase {
            match stage {
                "listening" => Phase::Listening,
                "thinking" | "confirm" | "consent" => Phase::Thinking,
                "answer" | "error" => Phase::Done,
                _ => Phase::Off,
            }
        }
    }

    /// Done: it fades over this long
    pub const FADE_S: f32 = 0.6;
    /// It comes in over this long
    pub const IN_S: f32 = 0.25;
    /// Listening and silent: this much of the light; speaking, up to all of it
    pub const QUIET: f32 = 0.35;
    /// Thinking: a gentle breathe round this, this far either way, this often
    pub const THINK: f32 = 0.82;
    pub const THINK_SWING: f32 = 0.13;
    pub const THINK_PERIOD_S: f32 = 2.4;
    /// Still (Reduce motion, battery saver): this much, not moving
    pub const STILL_OPACITY: f32 = 0.8;

    fn clamp01(v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// The voice's level, smoothed: `now` eased towards `target` over `dt`
    /// seconds (quick to rise, slower to fall, so it doesn't flicker)
    pub fn smooth(now: f32, target: f32, dt: f32) -> f32 {
        let (now, target) = (clamp01(now), clamp01(target));
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let tau = if target > now { 0.08 } else { 0.25 };
        now + (target - now) * (1.0 - (-dt / tau).exp())
    }

    /// The whole light's opacity now: `level` the smoothed voice (0..1),
    /// `since` seconds in this phase, `shown` seconds since the light came,
    /// `from` its opacity when Done began
    pub fn opacity(phase: Phase, level: f32, since: f32, shown: f32, from: f32, still: bool) -> f32 {
        let since = if since.is_finite() { since.max(0.0) } else { 0.0 };
        if still {
            return match phase {
                Phase::Listening | Phase::Thinking => STILL_OPACITY,
                Phase::Off | Phase::Done | Phase::Ripple => 0.0,
            };
        }
        let come = clamp01(if shown.is_finite() { shown / IN_S } else { 1.0 });
        let o = match phase {
            Phase::Off | Phase::Ripple => 0.0,
            Phase::Listening => QUIET + (1.0 - QUIET) * clamp01(level),
            Phase::Thinking => THINK + THINK_SWING * (std::f32::consts::TAU * since / THINK_PERIOD_S).sin(),
            Phase::Done => {
                let left = clamp01(1.0 - since / FADE_S);
                return clamp01(from) * left * left;
            }
        };
        clamp01(o * come)
    }

    /// Nothing left to draw: its window can go
    pub fn gone(phase: Phase, since: f32, still: bool) -> bool {
        match phase {
            Phase::Off => true,
            Phase::Done => still || since >= FADE_S,
            Phase::Ripple => since >= RIPPLE_S,
            _ => false,
        }
    }

    /// Island only: the glow round the island (its blur in px, its alpha):
    /// the same size always, only its opacity follows
    pub fn island_glow(opacity: f32) -> (f32, f32) {
        (18.0, (clamp01(opacity) * 0.9).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hold_g_timeline() {
        use hold::*;
        // the rim follows the hold; let go, it fades from where it was in RELEASE_MS
        assert_eq!(rim(0.3, None), 0.3);
        assert_eq!(rim(1.4, None), 1.0);
        assert!((rim(0.8, Some(80)) - 0.4).abs() < 1e-6);
        assert_eq!(rim(0.8, Some(RELEASE_MS)), 0.0);
        assert_eq!(rim(0.8, Some(5000)), 0.0);
        // the inner light: its opening run over the hold
        assert_eq!(inner_t(0.0, 0.4), 0.0);
        assert!((inner_t(0.5, 0.4) - 0.2).abs() < 1e-6);
        assert!((inner_t(2.0, 0.4) - 0.4).abs() < 1e-6);
        // the ripple: ease-out to the far edge over its run, then its own pace
        assert_eq!(ripple_t(0.0, 550.0, 0.7), 0.0);
        assert!(ripple_t(275.0, 550.0, 0.7) > 0.35 * 2.0 * 0.7 / 2.0, "ease-out: past half-way at half the time");
        assert!((ripple_t(550.0, 550.0, 0.7) - 0.7).abs() < 1e-4);
        assert!((ripple_t(1550.0, 550.0, 0.7) - 1.7).abs() < 1e-4);
        let mut last = -1.0;
        for i in 0..=40 {
            let t = ripple_t(i as f32 * 25.0, 550.0, 0.7);
            assert!(t >= last, "never back");
            last = t;
        }
        // landed: held, then faded; then gone
        assert_eq!(ripple_opacity(300.0, 550.0), 1.0);
        assert_eq!(ripple_opacity(550.0 + 500.0, 550.0), 1.0);
        assert!(ripple_opacity(550.0 + 900.0, 550.0) < 1.0);
        assert_eq!(ripple_opacity(550.0 + 1300.0, 550.0), 0.0);
        assert!(!ripple_done(550.0 + 1000.0, 550.0));
        assert!(ripple_done(550.0 + 1200.0, 550.0));
        // to the island: 0 to 1, ease-out
        assert_eq!(to_island(0.0, 500.0), 0.0);
        assert_eq!(to_island(500.0, 500.0), 1.0);
        assert!(to_island(250.0, 500.0) > 0.5);
    }

    #[test]
    fn the_hold_follows_the_light_settings() {
        use hold::*;
        assert_eq!(Reach::from_cfg(""), Reach::Screen);
        assert_eq!(Reach::from_cfg("full"), Reach::Screen);
        assert_eq!(Reach::from_cfg("island"), Reach::Island);
        assert_eq!(Reach::from_cfg("off"), Reach::Off);
        // every style draws its own pattern inside the field; the bands (no pictures) a bloom
        for (v, _) in CHOICES {
            let st = Style::from_cfg(v);
            assert_eq!(inner_style(st).is_some(), st != Style::Bands, "{v}");
        }
        // round the screen
        let p = plan(Style::Dots, Reach::Screen, false, false, 550);
        assert!(p.inner && p.ripple_screen && !p.ripple_island && !p.cross_fade);
        assert_eq!(p.ripple_ms, 550);
        // to the island
        let p = plan(Style::Ripple, Reach::Island, false, false, 550);
        assert!(p.inner && !p.ripple_screen && p.ripple_island);
        // off: the rim and the inner light only
        let p = plan(Style::Siri, Reach::Off, false, false, 550);
        assert!(p.inner && !p.ripple_screen && !p.ripple_island);
        // Reduce motion: nothing spreads or travels, one cross-fade
        let p = plan(Style::Dots, Reach::Screen, true, false, 550);
        assert!(!p.inner && !p.ripple_screen && !p.ripple_island && p.cross_fade);
        // battery saver: a short ripple
        let p = plan(Style::Dots, Reach::Screen, false, true, 550);
        assert!(p.ripple_screen && p.ripple_ms == assist::RIPPLE_SHORT_MS);
        // the bands: the rim and a bloom inside, the ripple still theirs
        let p = plan(Style::Bands, Reach::Screen, false, false, 550);
        assert!(!p.inner && p.ripple_screen);
    }

    #[test]
    fn each_style_reaches_the_edges_from_the_field() {
        // the opening's run to the farthest corner, from a field near the top of a 1080p screen
        for (v, _) in CHOICES {
            let st = Style::from_cfg(v);
            let mut fx = Fx::default();
            fx.setup(st, 1920.0, 1080.0, 960.0, 245.0);
            let r = fx.reach_t();
            assert!(r > 0.2 && r < 1.5, "{v}: {r}");
        }
        // inside the field, at its own finer unit: a short run, the pictures the field's size
        let mut fx = Fx::default();
        fx.setup_units(Style::Dots, 680.0, 56.0, 340.0, 28.0, hold::FIELD_UNIT);
        assert!(fx.reach_t() < 0.5);
        let (soft, dots) = fx.frame(hold::inner_t(0.6, fx.reach_t()), SPREAD);
        assert_eq!((soft.width(), soft.height()), (170, 14));
        let d = dots.expect("the dot grid");
        assert_eq!((d.width(), d.height()), (340, 28));
        // (the screen's own setup is unchanged: its height 540 units)
        let mut fx = Fx::default();
        fx.setup(Style::Ripple, 1920.0, 1080.0, 960.0, 1080.0);
        assert!((fx.reach_t() - (480.0f32.hypot(540.0) / (700.0 * 1.5))).abs() < 1e-3);
    }

    #[test]
    fn the_ripple_lands_as_the_light() {
        use assist::*;
        // (its window's own fade: the drawing thread's opacity stays 0, its pictures drawn)
        assert_eq!(opacity(Phase::Ripple, 1.0, 0.5, 9.0, 0.0, false), 0.0);
        assert!(!gone(Phase::Ripple, 1.0, false));
        assert!(gone(Phase::Ripple, RIPPLE_S, false));
        // about half a second; the short one for battery saver or Reduce motion; the sandbox's slow one
        assert_eq!(ripple_ms(None, false), 500);
        assert_eq!(ripple_ms(None, true), RIPPLE_SHORT_MS);
        assert_eq!(ripple_ms(Some("4000"), false), 4000);
        assert_eq!(ripple_ms(Some("4000"), true), 4000);
        assert_eq!(ripple_ms(Some("5"), false), 500);
        assert_eq!(ripple_ms(Some("x"), true), RIPPLE_SHORT_MS);
        // (never from a stage: only the hold starts it)
        for st in ["", "typing", "listening", "thinking", "answer"] {
            assert_ne!(Phase::from_stage(st), Phase::Ripple);
        }
    }

    #[test]
    fn the_assistants_light_follows_it() {
        use assist::*;
        assert_eq!(Phase::from_stage("listening"), Phase::Listening);
        assert_eq!(Phase::from_stage("thinking"), Phase::Thinking);
        assert_eq!(Phase::from_stage("confirm"), Phase::Thinking);
        assert_eq!(Phase::from_stage("answer"), Phase::Done);
        assert_eq!(Phase::from_stage(""), Phase::Off);
        assert_eq!(Phase::from_stage("typing"), Phase::Off);
        // (your voice: only the opacity, between QUIET and 1)
        let quiet = opacity(Phase::Listening, 0.0, 1.0, 9.0, 0.0, false);
        let loud = opacity(Phase::Listening, 1.0, 1.0, 9.0, 0.0, false);
        assert!((quiet - QUIET).abs() < 1e-6 && (loud - 1.0).abs() < 1e-6);
        assert_eq!(opacity(Phase::Listening, f32::NAN, 0.0, 9.0, 0.0, false), quiet);
        assert_eq!(opacity(Phase::Listening, 7.0, 0.0, 9.0, 0.0, false), loud);
        // (it comes in, not at once)
        assert!(opacity(Phase::Listening, 1.0, 0.0, 0.0, 0.0, false) < 0.05);
        // (thinking: a gentle breathe, never off, never past 1)
        for i in 0..50 {
            let o = opacity(Phase::Thinking, 0.0, i as f32 * 0.1, 9.0, 0.0, false);
            assert!((THINK - THINK_SWING - 1e-4..=THINK + THINK_SWING + 1e-4).contains(&o), "{o}");
        }
        // (done: fades from where it was to nothing, then its window goes)
        let a = opacity(Phase::Done, 0.0, 0.0, 9.0, 0.9, false);
        let b = opacity(Phase::Done, 0.0, FADE_S / 2.0, 9.0, 0.9, false);
        assert!((a - 0.9).abs() < 1e-6 && a > b && b > 0.0);
        assert_eq!(opacity(Phase::Done, 0.0, FADE_S, 9.0, 0.9, false), 0.0);
        assert!(!gone(Phase::Done, 0.1, false) && gone(Phase::Done, FADE_S, false));
        assert!(gone(Phase::Off, 0.0, false) && !gone(Phase::Thinking, 99.0, false));
        // (still: one frame that doesn't move, gone at once when done)
        assert_eq!(opacity(Phase::Listening, 1.0, 0.0, 0.0, 0.0, true), STILL_OPACITY);
        assert_eq!(opacity(Phase::Thinking, 0.0, 5.0, 0.0, 0.0, true), STILL_OPACITY);
        assert!(gone(Phase::Done, 0.0, true));
        // (the voice smoothed: it rises quickly, falls slower, never jumps)
        let up = smooth(0.0, 1.0, 0.033);
        let down = smooth(1.0, 0.0, 0.033);
        assert!(up > 0.2 && up < 1.0 && (1.0 - down) < up);
        assert_eq!(smooth(0.5, 0.5, 0.1), 0.5);
        assert_eq!(smooth(f32::NAN, 1.0, 0.0), 0.0);
        // (island only: the same glow, only its alpha follows)
        assert_eq!(island_glow(1.0).0, island_glow(0.2).0);
        assert!(island_glow(1.0).1 > island_glow(0.2).1);
        assert_eq!(island_glow(0.0).1, 0.0);
    }

    #[test]
    fn a_cpu_renderer_gets_the_plain_bands() {
        assert_eq!(Style::from_cfg("siri").for_renderer(true), Style::Bands);
        assert_eq!(Style::from_cfg("").for_renderer(true), Style::Bands);
        assert_eq!(Style::from_cfg("siri").for_renderer(false), Style::Siri);
        assert_eq!(Style::from_cfg("bands").for_renderer(false), Style::Bands);
    }

    #[test]
    fn styles_from_config() {
        assert_eq!(Style::from_cfg(""), Style::Dots);
        assert_eq!(Style::from_cfg("bands"), Style::Bands);
        assert_eq!(Style::from_cfg("vignette").index(), 5);
        for (v, _) in CHOICES {
            assert!(v == "dots" || Style::from_cfg(v) != Style::Dots);
        }
    }

    #[test]
    fn every_style_draws_light_quickly() {
        for st in [Style::Dots, Style::Siri, Style::Gemini, Style::Ripple, Style::Vignette] {
            let mut fx = Fx::default();
            fx.palette(None);
            fx.setup(st, 1920.0, 1080.0, 700.0, 370.0);
            let _ = fx.frame(0.5, SPREAD);
            let t0 = std::time::Instant::now();
            let (soft, dots) = fx.frame(1.0, SPREAD);
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let lit = |b: &Buf| b.as_slice().iter().filter(|p| p.a > 8).count();
            let n = lit(&soft) + dots.as_ref().map_or(0, lit);
            assert!(n > 500, "{st:?} drew {n} lit pixels");
            eprintln!("{st:?}: {ms:.1} ms, {n} lit");
        }
    }

    #[test]
    fn pastel_tones_made_vivid() {
        let c = vivid([1.0, 0.85, 0.8]);
        assert!(c[0] > 0.9 && c[2] < 0.4, "{c:?}");
        assert_eq!(vivid([0.5, 0.5, 0.5]), [0.5, 0.5, 0.5]);
    }

    #[test]
    fn edge_fields() {
        assert!(soft_dist(960.0, 270.0, 1920.0, 540.0) > 200.0);
        assert!(soft_dist(1.0, 270.0, 1920.0, 540.0) < 2.0);
        let s = perimeter(960.0, 539.0, 1920.0, 540.0, 2.0 * (1920.0 + 540.0));
        assert!((s - (1920.0 + 540.0 + 960.0) / (2.0 * (1920.0 + 540.0))).abs() < 0.01);
    }
}
