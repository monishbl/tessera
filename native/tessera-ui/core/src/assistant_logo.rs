//! The assistant's icon (29 Nov: "the orb becomes the Tessera icon, rotating
//! slowly, filled with the edge light"): the Badge, Tessera's own logo
//! (Phosphor's circle-wavy, the menu icon "circle"), a wavy-edged disc,
//! drawn here a frame at a time and filled with the screen-edge light in the
//! style chosen for it (Settings' `circle.glow`: Dot ripple, Glow, Pool,
//! Ripple to rim, Colour vignette, Bands), the light hugging the badge's own
//! rim as it hugs the screen's edges.
//!
//! How: core edgefx draws the light for a small square "screen"; each pixel
//! of the icon looks it up along the ray from the centre, so the badge's rim
//! is the square's edge and its centre the square's (`sample_at`). Under the
//! light, a deep tint of the palette, so the shape reads at 28 px; on its
//! rim, a fine highlight. It turns slowly (faster while it thinks), the
//! light runs on its own loop, and the voice's level (or the answer's, read
//! aloud) lets the light reach further in. Reduce motion: one still frame.
//!
//! The surfaces show the picture (core/ui/assistant.slint `AsstLogo`), which
//! swells with the level; `LogoAnim` makes the frames.

use crate::edgefx::{Fx, Style};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::f32::consts::{PI, TAU};

/// The picture's side, px (shown at 28–32 logical px, at up to 2x)
pub const SIDE: u32 = 112;
/// The square "screen" the light is worked out for, its side (edgefx px)
const FIELD: f32 = 360.0;
/// The badge's scallops and how deep they go (of the radius)
pub const LOBES: f32 = 12.0;
pub const WAVE: f32 = 0.045;
/// One turn every this many seconds at rest
const TURN_S: f32 = 24.0;

/// The badge's radius at angle `th`, of its largest (1.0): a circle with
/// `LOBES` soft scallops
pub fn badge_r(th: f32) -> f32 {
    (1.0 - WAVE) + WAVE * (LOBES * th).cos()
}

/// How much of the pixel at (x, y), relative to the centre in units of the
/// badge's largest radius, is inside the badge (`aa`: a pixel's width in
/// those units), and how far in it is (0 the rim, 1 the centre)
pub fn coverage(x: f32, y: f32, aa: f32) -> (f32, f32) {
    let r = x.hypot(y);
    let rb = badge_r(y.atan2(x));
    let c = ((rb - r) / aa + 0.5).clamp(0.0, 1.0);
    (c, (1.0 - r / rb).clamp(0.0, 1.0))
}

/// Where in the light's square "screen" (side `side`) a point of the badge
/// samples: along the ray from the centre at `th`, `q` of the way out
/// (0 the centre, 1 the rim, which is the square's edge on that ray)
pub fn sample_at(th: f32, q: f32, side: f32) -> (f32, f32) {
    let (s, c) = th.sin_cos();
    let m = c.abs().max(s.abs()).max(1e-6);
    let h = side / 2.0;
    (h + c * h / m * q, h + s * h / m * q)
}

/// How fast it goes (turning, the light's loop) for the assistant's state
pub fn speed(mode: &str) -> f32 {
    match mode {
        "thinking" => 3.0,
        "listening" | "speaking" => 1.6,
        _ => 1.0,
    }
}

type Rgb = [f32; 3];

fn vivid(c: Rgb) -> Rgb {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    if max <= 0.0 || max - min < 0.02 {
        return c;
    }
    let (s, v) = (((max - min) / max).max(0.7), max.max(0.95));
    c.map(|x| v * (1.0 - s * (1.0 - (x - min) / (max - min))))
}

fn rgb(c: slint::Color) -> Rgb {
    [c.red() as f32 / 255.0, c.green() as f32 / 255.0, c.blue() as f32 / 255.0]
}

/// The icon's frames for one style and palette
pub struct LogoFx {
    fx: Fx,
    style: Style,
    pal: [Rgb; 4],
}

impl LogoFx {
    /// `material`: the wallpaper's tones (else Glass's own palette)
    pub fn new(style: Style, material: Option<[slint::Color; 4]>) -> LogoFx {
        let mut fx = Fx::default();
        fx.palette(material);
        fx.setup(style, FIELD, FIELD, FIELD / 2.0, FIELD / 2.0);
        let pal = match material {
            // (Material's tones are pastel in the dark scheme: the same hues, fuller,
            // as edgefx's own light takes them; else the icon reads grey)
            Some(c) => c.map(|c| vivid(rgb(c))),
            None => [[0.239, 0.510, 1.0], [0.643, 0.388, 1.0], [1.0, 0.353, 0.659], [1.0, 0.616, 0.271]],
        };
        LogoFx { fx, style, pal }
    }

    pub fn style(&self) -> Style {
        self.style
    }

    fn pal(&self, ph: f32) -> Rgb {
        let f = ph.rem_euclid(1.0) * 4.0;
        let i = (f as usize).min(3);
        let fr = f - i as f32;
        let fr = fr * fr * (3.0 - 2.0 * fr);
        let (a, b) = (self.pal[i], self.pal[(i + 1) % 4]);
        [a[0] + (b[0] - a[0]) * fr, a[1] + (b[1] - a[1]) * fr, a[2] + (b[2] - a[2]) * fr]
    }

    /// A frame: the light at `t` s of its loop reaching `reach` (0..1) of
    /// its spread, the badge turned by `turn` radians
    pub fn frame(&self, t: f32, reach: f32, turn: f32) -> SharedPixelBuffer<Rgba8Pixel> {
        let (soft, dots) = self.fx.frame(t, reach.clamp(0.3, 1.0));
        let n = SIDE as usize;
        let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(SIDE, SIDE);
        let px = out.make_mut_slice();
        let half = SIDE as f32 / 2.0;
        // (the largest radius a little inside the picture: the light's glow round it)
        let rad = half * 0.94;
        let aa = 1.0 / rad;
        let sample = |buf: &SharedPixelBuffer<Rgba8Pixel>, x: f32, y: f32| -> [f32; 4] {
            let (w, h) = (buf.width() as f32, buf.height() as f32);
            let fx = (x / FIELD * w - 0.5).clamp(0.0, w - 1.0);
            let fy = (y / FIELD * h - 0.5).clamp(0.0, h - 1.0);
            let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
            let (x1, y1) = ((x0 + 1).min(w as usize - 1), (y0 + 1).min(h as usize - 1));
            let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
            let s = buf.as_slice();
            let at = |i: usize, j: usize| {
                let p = s[j * w as usize + i];
                [p.r as f32, p.g as f32, p.b as f32, p.a as f32].map(|v| v / 255.0)
            };
            let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            let mut o = [0.0; 4];
            for k in 0..4 {
                o[k] = (a[k] * (1.0 - ax) + b[k] * ax) * (1.0 - ay) + (c[k] * (1.0 - ax) + d[k] * ax) * ay;
            }
            o
        };
        let bands = self.style == Style::Bands;
        for j in 0..n {
            for i in 0..n {
                let x = (i as f32 + 0.5 - half) / rad;
                let y = (j as f32 + 0.5 - half) / rad;
                // (the badge turns; the light stays: it seems to flow round it)
                let th = y.atan2(x);
                let (cx, cy) = ((th - turn).cos() * x.hypot(y), (th - turn).sin() * x.hypot(y));
                let (cov, inner) = coverage(cx, cy, aa);
                // a soft halo just outside the rim, the light's own glow
                let r = x.hypot(y);
                let rb = badge_r(th - turn);
                let halo = if r > rb { (-(r - rb) * 14.0).exp() * 0.35 } else { 0.0 };
                if cov <= 0.0 && halo < 0.004 {
                    continue;
                }
                // the base: the palette round the badge, meeting one colour in
                // the middle (no wedges where the hues turn), lit from its rim in
                let rim_hue = self.pal(th / TAU + 0.15 + t / 16.0);
                let mid = self.pal(t / 16.0 + 0.6);
                let m = inner.powf(0.6);
                let base = [rim_hue[0] + (mid[0] - rim_hue[0]) * m, rim_hue[1] + (mid[1] - rim_hue[1]) * m, rim_hue[2] + (mid[2] - rim_hue[2]) * m];
                let glow = 0.62 - 0.30 * inner;
                let mut c = [base[0] * glow, base[1] * glow, base[2] * glow];
                let mut a = 1.0;
                // the light, along the ray from the centre (its edge band widened)
                let q = (1.0 - inner).powf(0.45);
                let (lx, ly) = sample_at(th, q.min(0.999), FIELD);
                let mut light = sample(&soft, lx, ly);
                if let Some(d) = &dots {
                    let dd = sample(d, lx, ly);
                    for k in 0..4 {
                        light[k] = (light[k] + dd[k]).min(1.0);
                    }
                }
                if bands {
                    // (no picture drawn on this computer: the palette's own rim light)
                    let k = (-inner * 9.0).exp() * (0.55 + 0.45 * reach);
                    let col = self.pal(th / TAU - t / 4.0);
                    light = [col[0] * k, col[1] * k, col[2] * k, k];
                }
                // (a little light always in the middle: the shape glows)
                let core = self.pal(t / 8.0 + 0.5);
                let ck = 0.10 * (1.0 - inner * 0.5);
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - 0.6 * light[3]) + light[k] * 1.5 + core[k] * ck;
                }
                a = a * (1.0 - light[3]) + light[3];
                // the rim: a fine highlight just inside it
                let rim = (-(inner * rad) / 1.1).exp() * 0.45;
                for k in 0..3 {
                    c[k] += rim * (0.55 + 0.45 * base[k]);
                }
                // coverage (premultiplied), then the halo outside
                let mut o = [c[0] * cov, c[1] * cov, c[2] * cov, a * cov];
                if halo > 0.0 {
                    let hc = self.pal(th / TAU - t / 4.0);
                    let h = halo * (0.6 + 0.4 * reach);
                    for k in 0..3 {
                        o[k] += hc[k] * h * (1.0 - cov);
                    }
                    o[3] += h * (1.0 - cov);
                }
                let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                let al = o[3].clamp(0.0, 1.0);
                px[j * n + i] = Rgba8Pixel { r: to(o[0].min(al)), g: to(o[1].min(al)), b: to(o[2].min(al)), a: to(al) };
            }
        }
        out
    }
}

/// The frames over time: the badge's turn and the light's clock, each
/// going at the assistant's state's speed (no jump when it changes)
pub struct LogoAnim {
    pub fx: LogoFx,
    turn: f32,
    clock: f32,
    last: Option<std::time::Instant>,
}

impl LogoAnim {
    pub fn new(fx: LogoFx) -> LogoAnim {
        LogoAnim { fx, turn: 0.0, clock: 0.0, last: None }
    }

    /// The light's time in its loop (Dot ripple ripples out from the centre
    /// at every turn of it; the others start past their opening flash)
    fn loop_t(&self) -> f32 {
        let l = self.clock.rem_euclid(4.0);
        if self.fx.style() == Style::Dots {
            l
        } else {
            0.6 + l
        }
    }

    /// The next frame: `mode` idle | listening | thinking | speaking, `level` 0..1
    pub fn tick(&mut self, mode: &str, level: f32) -> slint::Image {
        let now = std::time::Instant::now();
        let dt = self.last.map_or(0.0, |l| now.duration_since(l).as_secs_f32()).min(0.2);
        self.last = Some(now);
        let sp = speed(mode);
        self.turn = (self.turn + dt * sp * TAU / TURN_S).rem_euclid(TAU);
        self.clock += dt * sp;
        let reach = 0.55 + 0.45 * level.clamp(0.0, 1.0);
        slint::Image::from_rgba8_premultiplied(self.fx.frame(self.loop_t(), reach, self.turn))
    }

    /// One still frame (Reduce motion: no turning, no running light)
    pub fn still(&self) -> slint::Image {
        slint::Image::from_rgba8_premultiplied(self.fx.frame(1.6, 0.8, 0.0))
    }

    pub fn restart(&mut self) {
        self.last = None;
    }
}

/// The badge's scallops point up at rest (one at the top), as the menu icon
pub fn top_lobe() -> f32 {
    -PI / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_badge_shape() {
        // (scallops: the radius peaks LOBES times round it, never past 1)
        let n = 3600;
        let peaks = (0..n).filter(|i| {
            let th = |k: i32| (k as f32) * TAU / n as f32;
            let i = *i as i32;
            badge_r(th(i)) > badge_r(th(i - 1)) && badge_r(th(i)) >= badge_r(th(i + 1))
        });
        assert_eq!(peaks.count(), LOBES as usize);
        assert!((0..360).all(|d| badge_r(d as f32 / 57.3) <= 1.0 + 1e-6 && badge_r(d as f32 / 57.3) >= 1.0 - 2.0 * WAVE - 1e-6));
        // inside, outside, on the edge (half covered)
        assert_eq!(coverage(0.0, 0.0, 0.01), (1.0, 1.0));
        assert_eq!(coverage(1.2, 0.0, 0.01).0, 0.0);
        assert!((coverage(1.0, 0.0, 0.01).0 - 0.5).abs() < 1e-3);
    }

    #[test]
    fn the_rim_samples_the_screens_edge() {
        let side = 360.0;
        // the centre samples the square's centre; the rim, its edge on that ray
        assert_eq!(sample_at(0.3, 0.0, side), (180.0, 180.0));
        let (x, y) = sample_at(0.0, 1.0, side);
        assert!((x - 360.0).abs() < 1e-3 && (y - 180.0).abs() < 1e-3);
        let (x, y) = sample_at(PI / 4.0, 1.0, side);
        assert!((x - 360.0).abs() < 1e-2 && (y - 360.0).abs() < 1e-2, "a corner");
        let (x, y) = sample_at(-PI / 2.0, 1.0, side);
        assert!((x - 180.0).abs() < 1e-3 && y.abs() < 1e-3);
    }

    #[test]
    fn frames_in_every_style() {
        for st in [Style::Dots, Style::Siri, Style::Gemini, Style::Ripple, Style::Vignette, Style::Bands] {
            let mut a = LogoAnim::new(LogoFx::new(st, None));
            let f = a.fx.frame(1.0, 0.8, 0.2);
            assert_eq!((f.width(), f.height()), (SIDE, SIDE));
            let s = f.as_slice();
            let mid = s[(SIDE as usize / 2) * SIDE as usize + SIDE as usize / 2];
            assert!(mid.a > 200, "{st:?}: the middle is drawn");
            assert_eq!(s[0].a, 0, "{st:?}: the corner is outside the badge");
            // (premultiplied: no channel past its alpha)
            assert!(s.iter().all(|p| p.r <= p.a && p.g <= p.a && p.b <= p.a));
            let _ = a.tick("thinking", 0.5);
            let _ = a.still();
        }
        // thinking goes faster; the same speed for listening and speaking
        assert!(speed("thinking") > speed("listening") && speed("listening") > speed("idle"));
        assert_eq!(speed("speaking"), speed("listening"));
        assert_eq!(top_lobe(), -PI / 2.0);
    }
}
