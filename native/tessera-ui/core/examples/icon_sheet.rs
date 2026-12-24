//! A contact sheet of app icons as the shell draws them, to judge the styles
//! by eye: `icon_sheet <list of files> <out.png> [columns]`. Each icon is a
//! column of five: its own, Clear dark, Clear light, Tinted dark, Tinted light.
use tessera_core::appicon::{render, Style};

const S: u32 = 72;
const CELL: u32 = 84;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let files: Vec<String> = std::fs::read_to_string(&a[1]).unwrap().lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
    let cols = a.get(3).and_then(|c| c.parse().ok()).unwrap_or(18u32);
    let st = |mode, dark| Style { mode, tiled: true, dark, contrast: 100, tint: [0x0a, 0x84, 0xff], tile: None, tile_from: "auto".into(), accent: [0x0a, 0x84, 0xff] };
    let plain = Style { tiled: false, ..st(0, true) };
    // (env ALL: Default on its tile, Dark and Themed, to see they're as they were)
    let themed = Style { tint: [0xd6, 0xe3, 0xff], tile: Some([0x28, 0x46, 0x77]), ..st(4, true) };
    let styles = if std::env::var_os("ALL").is_some() { [plain, st(0, true), st(0, false), st(1, true), themed] } else { [plain, st(2, true), st(2, false), st(3, true), st(3, false)] };
    let lines = (files.len() as u32).div_ceil(cols);
    let (w, h) = (cols * CELL, lines * (5 * CELL + 14));
    let mut out = image::RgbaImage::from_fn(w, h, |x, y| {
        // (a soft wallpaper; dark behind the dark rows, light behind the light)
        let row = (y % (5 * CELL + 14)) / CELL;
        let t = x as f32 / w as f32;
        let c = if matches!(row, 2 | 4) { [150.0 + 70.0 * t, 190.0, 225.0 - 60.0 * t] } else { [40.0 + 50.0 * t, 52.0, 84.0 - 30.0 * t] };
        image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
    });
    let t0 = std::time::Instant::now();
    for (i, f) in files.iter().enumerate() {
        let (cx, cy) = (i as u32 % cols * CELL, i as u32 / cols * (5 * CELL + 14));
        for (r, s) in styles.iter().enumerate() {
            let Some(b) = render(std::path::Path::new(f), S, s, None) else { continue };
            for (k, p) in b.as_slice().iter().enumerate() {
                let (x, y) = (cx + 6 + k as u32 % S, cy + r as u32 * CELL + 6 + k as u32 / S);
                let o = out.get_pixel_mut(x, y);
                let al = p.a as f32 / 255.0;
                for (c, v) in [p.r, p.g, p.b].into_iter().enumerate() {
                    o[c] = (o[c] as f32 * (1.0 - al) + v as f32 * al) as u8;
                }
            }
        }
    }
    eprintln!("{} icons, {:.1} ms each drawing", files.len(), t0.elapsed().as_secs_f32() * 1000.0 / files.len() as f32 / 5.0);
    out.save(&a[2]).unwrap();
}
