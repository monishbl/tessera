//! The tour's scene as plain logic: what the shell's state `tour` asks of
//! it, the blur's glass shapes (round a hole for a window shown through it),
//! where presses land, and the offers' clips (frame sheets recorded from the
//! real shell by tools/record-offers.sh).

use serde_json::Value;
use slint::{Rgb8Pixel, SharedPixelBuffer};
use tessera_core::theme::GlassShape;

/// The picture to circle (the Circle to Search task): a real photo
/// (site/film/tessera/capture/seed/photos/CREDITS.md)
pub const SUBJECT: &str = "shell/assets/onboarding/circle-subject.jpg";

/// The clips' folder: <look>/<offer>.jpg, a sheet of frames, and
/// offers.json, how they're cut
pub const CLIPS: &str = "shell/assets/onboarding";

/// The blur's own amount (the plugin's sigma, logical px: heavier than any
/// panel's frost, so the desktop behind reads as a soft wash)
pub const BLUR: f32 = 26.0;

/// What the shell's state says of the scene
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// the blur is up
    pub on: bool,
    /// the window shown through it (x, y, w, h in the screen's points)
    pub hole: Option<[i32; 4]>,
    /// the picture to circle shows
    pub subject: bool,
    /// the end: its line
    pub end: Option<String>,
    pub output: String,
    pub still: bool,
}

impl Scene {
    pub fn from_state(t: &Value) -> Scene {
        let hole = t["hole"].as_array().filter(|a| a.len() == 4).map(|a| {
            let n = |i: usize| a[i].as_i64().unwrap_or(0) as i32;
            [n(0), n(1), n(2), n(3)]
        });
        Scene {
            on: t["scene"].as_bool().unwrap_or(false),
            hole,
            subject: t["subject"].as_bool().unwrap_or(false),
            end: t["end"]["line"].as_str().map(String::from),
            output: t["output"].as_str().unwrap_or("").to_string(),
            still: t["still"].as_bool().unwrap_or(false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One shape of the blur: no lens, rim or gloss, only the blur and its
/// tint (dark or light), and while it's the end card a soft shadow
fn shape(r: Rect, radius: f32, opacity: f32, dark: bool, card: bool) -> GlassShape {
    let tint = if dark { [0.05, 0.05, 0.07, 0.46] } else { [0.96, 0.96, 0.97, 0.5] };
    [
        r.x, r.y, r.w, r.h, radius,
        0.0, // mode: the lens path, with nothing bent
        0.0, 0.0, 0.0, // refraction, depth, bevel
        BLUR,
        0.0, 0.0, // chroma, rim
        tint[0], tint[1], tint[2], tint[3],
        1.05, // saturation
        opacity,
        0.0, // gloss
        if card { 0.55 } else { 0.0 },
        if card { 36.0 } else { 0.0 },
    ]
}

/// The blur's shapes: the backdrop as it is now (full screen, or the end
/// card it shrinks to), or with a window's hole, the four bands round it
/// (overlapping a pixel: no seam)
pub fn shapes(b: Rect, radius: f32, opacity: f32, hole: Option<Rect>, dark: bool, card: bool) -> Vec<GlassShape> {
    if opacity <= 0.002 || b.w < 1.0 || b.h < 1.0 {
        return Vec::new();
    }
    let Some(h) = hole.filter(|h| h.w > 0.0 && h.h > 0.0) else { return vec![shape(b, radius, opacity, dark, card)] };
    let (x0, y0, x1, y1) = (h.x.max(b.x), h.y.max(b.y), (h.x + h.w).min(b.x + b.w), (h.y + h.h).min(b.y + b.h));
    let mut out = Vec::new();
    // (each band as it is, then a pixel more over the hole's edge where it has one)
    let (top, foot, left, right) = (y0 - b.y, b.y + b.h - y1, x0 - b.x, b.x + b.w - x1);
    let mut band = |r: Rect, size: f32| {
        if size > 0.5 && r.w > 0.5 && r.h > 0.5 {
            out.push(shape(r, 0.0, opacity, dark, false));
        }
    };
    band(Rect { x: b.x, y: b.y, w: b.w, h: top + 1.0 }, top);
    band(Rect { x: b.x, y: y1 - 1.0, w: b.w, h: foot + 1.0 }, foot);
    band(Rect { x: b.x, y: y0, w: left + 1.0, h: y1 - y0 }, left);
    band(Rect { x: x1 - 1.0, y: y0, w: right + 1.0, h: y1 - y0 }, right);
    out
}

/// Where presses land on the scene: all of the screen but the hole (the
/// window there gets its own), as rectangles (x, y, w, h)
pub fn outside(sw: i32, sh: i32, hole: Option<[i32; 4]>) -> Vec<(i32, i32, i32, i32)> {
    let Some([x, y, w, h]) = hole else { return vec![(0, 0, sw, sh)] };
    let (x0, y0, x1, y1) = (x.clamp(0, sw), y.clamp(0, sh), (x + w).clamp(0, sw), (y + h).clamp(0, sh));
    [(0, 0, sw, y0), (0, y1, sw, sh - y1), (0, y0, x0, y1 - y0), (x1, y0, sw - x1, y1 - y0)].into_iter().filter(|r| r.2 > 0 && r.3 > 0).collect()
}

/// How the sheets are cut (offers.json): each frame's size, frames a row,
/// the frame rate, and each clip's frame count by look and offer
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub w: u32,
    pub h: u32,
    pub cols: u32,
    pub fps: u32,
}

pub fn cut_of(manifest: &Value) -> Cut {
    let n = |k: &str, d: u64| manifest[k].as_u64().unwrap_or(d) as u32;
    Cut { w: n("w", 400), h: n("h", 225), cols: n("cols", 6).max(1), fps: n("fps", 8) }
}

/// A clip's frames from its sheet: `frames` of them, row by row
pub fn split(sheet: &image::RgbImage, cut: &Cut, frames: u32) -> Vec<SharedPixelBuffer<Rgb8Pixel>> {
    let mut out = Vec::new();
    for i in 0..frames {
        let (x, y) = ((i % cut.cols) * cut.w, (i / cut.cols) * cut.h);
        if x + cut.w > sheet.width() || y + cut.h > sheet.height() {
            break;
        }
        let f = image::imageops::crop_imm(sheet, x, y, cut.w, cut.h).to_image();
        out.push(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(f.as_raw(), cut.w, cut.h));
    }
    out
}

/// An offer's clip in a look (that look's, else the other's): its frames
/// and frame rate
pub fn read_clip(root: &std::path::Path, look: &str, id: &str) -> Option<(Vec<SharedPixelBuffer<Rgb8Pixel>>, u32)> {
    let dir = root.join(CLIPS);
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("offers.json")).ok()?).ok()?;
    let cut = cut_of(&manifest);
    for l in [look, if look == "material" { "glass" } else { "material" }] {
        let frames = manifest["clips"][l][id].as_u64().unwrap_or(0) as u32;
        let path = dir.join(l).join(format!("{id}.jpg"));
        if frames == 0 || !path.exists() {
            continue;
        }
        let sheet = image::ImageReader::open(&path).ok()?.with_guessed_format().ok()?.decode().ok()?.into_rgb8();
        return Some((split(&sheet, &cut, frames), cut.fps));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_scene_from_the_state() {
        let s = Scene::from_state(&json!({"scene": true, "hole": [10, 20, 300, 200], "subject": false, "end": null, "output": "DP-1"}));
        assert!(s.on);
        assert_eq!(s.hole, Some([10, 20, 300, 200]));
        assert_eq!(s.end, None);
        let s = Scene::from_state(&json!({"scene": true, "hole": null, "end": {"kind": "stopped", "line": "We'll continue next time."}}));
        assert_eq!(s.end.as_deref(), Some("We'll continue next time."));
        assert_eq!(Scene::from_state(&json!(null)), Scene::default());
    }

    #[test]
    fn one_shape_or_four_bands_round_the_hole() {
        let b = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let one = shapes(b, 0.0, 1.0, None, true, false);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0][9], BLUR);
        assert_eq!(one[0][11], 0.0, "no rim");
        let four = shapes(b, 0.0, 1.0, Some(Rect { x: 400.0, y: 200.0, w: 800.0, h: 600.0 }), false, false);
        assert_eq!(four.len(), 4);
        // top band to the hole's top, the bottom from its foot
        assert_eq!((four[0][1], four[0][3]), (0.0, 201.0));
        assert_eq!((four[1][1], four[1][3]), (799.0, 281.0));
        // a hole at the edge: no empty band
        assert_eq!(shapes(b, 0.0, 1.0, Some(Rect { x: 0.0, y: 0.0, w: 1920.0, h: 500.0 }), true, false).len(), 1);
        assert!(shapes(b, 0.0, 0.0, None, true, false).is_empty(), "faded out: none");
        // the end card: rounded, with its shadow
        let card = shapes(Rect { x: 440.0, y: 190.0, w: 1040.0, h: 700.0 }, 20.0, 1.0, None, true, true);
        assert_eq!((card[0][4], card[0][19] > 0.0), (20.0, true));
    }

    #[test]
    fn presses_land_round_the_hole() {
        assert_eq!(outside(1920, 1080, None), vec![(0, 0, 1920, 1080)]);
        let r = outside(1920, 1080, Some([100, 100, 800, 600]));
        assert_eq!(r, vec![(0, 0, 1920, 100), (0, 700, 1920, 380), (0, 100, 100, 600), (900, 100, 1020, 600)]);
        // (a window past the screen's edge: cut to it)
        assert_eq!(outside(1920, 1080, Some([-50, 0, 2000, 1080])), Vec::<(i32, i32, i32, i32)>::new());
    }

    #[test]
    fn a_sheet_cut_into_frames() {
        let cut = cut_of(&json!({"w": 4, "h": 2, "cols": 3, "fps": 10}));
        assert_eq!(cut, Cut { w: 4, h: 2, cols: 3, fps: 10 });
        let mut sheet = image::RgbImage::new(12, 4);
        sheet.put_pixel(4, 2, image::Rgb([255, 0, 0])); // frame 4's first pixel
        let f = split(&sheet, &cut, 5);
        assert_eq!(f.len(), 5);
        assert_eq!(f[4].as_slice()[0], Rgb8Pixel { r: 255, g: 0, b: 0 });
        assert_eq!(split(&sheet, &cut, 9).len(), 6, "no more than the sheet holds");
        assert_eq!(cut_of(&json!({})).fps, 8);
    }
}
