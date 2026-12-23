//! The Desktop folder (DesktopIcons.qml): where it is, what's in it, each
//! file's icon name, and what the right-click menu does with a file.

use super::grid::Entry;
use std::path::PathBuf;

/// Your Desktop folder (user-dirs.dirs' DESKTOP, else ~/Desktop), made if
/// it doesn't exist yet. (Read by core, as xdg-user-dir reads it: that
/// script was started every 3 s while the desktop's files showed)
pub fn desktop_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let d = tessera_core::util::user_dir("DESKTOP", "Desktop");
    let d = if d == home { home.join("Desktop") } else { d };
    let _ = tessera_core::away::known("mkdir", &d, |d| std::fs::create_dir_all(d).is_ok());
    d
}

/// What's in it (no hidden files), folders first, then by name
pub fn list(dir: &std::path::Path) -> Vec<Entry> {
    let mut v: Vec<Entry> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        return None;
                    }
                    let md = std::fs::metadata(e.path()).ok();
                    let modified = md.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64); // (ms, as FolderListModel: files made the same second keep their order)
                    Some(Entry { name, path: e.path().to_string_lossy().into_owned(), dir: md.is_some_and(|m| m.is_dir()), modified })
                })
                .collect()
        })
        .unwrap_or_default();
    super::grid::sort_entries(&mut v);
    v
}

/// A file's icon name (Search.iconForFile), or "folder"
pub fn icon_name(e: &Entry) -> &'static str {
    if e.dir {
        return "folder";
    }
    let x = e.name.rsplit('.').next().unwrap_or("").to_lowercase();
    match x.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" => "image-x-generic",
        "mp4" | "mkv" | "webm" | "mov" => "video-x-generic",
        "mp3" | "flac" | "ogg" | "wav" | "m4a" => "audio-x-generic",
        "pdf" => "application-pdf",
        "zip" | "tar" | "gz" | "xz" | "7z" | "rar" => "package-x-generic",
        _ => "text-x-generic",
    }
}

/// An image the desktop shows as a thumbnail (not a stack, not a folder)
pub fn is_picture(e: &Entry) -> bool {
    !e.dir && super::grid::kind_of(e) == "Images" && !e.name.to_lowercase().ends_with(".svg")
}

/// The trash entry a file went to (its name in Trash/files: "a.txt", or
/// "a.2.txt" when an "a.txt" was there already), as a trash:/// URI: the
/// newest whose .trashinfo says it came from that path
const TRASHED_AS: &str = r#"import os, sys, urllib.parse
want = os.path.abspath(sys.argv[1])
info = os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "Trash", "info")
best = None
for n in os.listdir(info) if os.path.isdir(info) else []:
    if not n.endswith(".trashinfo"):
        continue
    p = os.path.join(info, n)
    try:
        lines = open(p, encoding="utf-8", errors="replace").read().splitlines()
    except OSError:
        continue
    path = next((urllib.parse.unquote(l[5:]) for l in lines if l.startswith("Path=")), "")
    if path == want and (best is None or os.path.getmtime(p) > best[0]):
        best = (os.path.getmtime(p), n[: -len(".trashinfo")])
if best:
    print("trash:///" + urllib.parse.quote(best[1]))
"#;

/// trash()'s script: $1 the file, $2 its name, $3 TRASHED_AS. (`--` before
/// the texts: a name such as "-notes.txt" was read as an option and nothing
/// was shown; the body is markup to the notification server, so & < > are
/// escaped; the fallback trash:// URI is percent-encoded)
const TRASH_SH: &str = "m=$(printf '%s' \"$2\" | sed 's/&/\\&amp;/g; s/</\\&lt;/g; s/>/\\&gt;/g'); \
e=$(gio trash -- \"$1\" 2>&1) || { notify-send -a Files -i dialog-error -- \"Couldn't move “$m” to the Trash\" \"${e##*: }\"; exit 1; }; \
a=$(timeout 600 notify-send -a Files -i user-trash -t 8000 -A undo=Undo -- 'Moved to Trash' \"$m\"); [ \"$a\" = undo ] || exit 0; \
u=$(python3 -I -c \"$3\" \"$1\"); [ -n \"$u\" ] || u=\"trash:///$(python3 -I -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1]))' \"$(basename -- \"$1\")\")\"; \
e=$(gio trash --restore \"$u\" 2>&1) || notify-send -a Files -i dialog-error -- \"Couldn't put “$m” back\" \"${e##*: }\"";

/// Move to Trash, with the notification's Undo (as the QML: gio, then
/// notify-send with an action that restores it). gio's failure is said (a
/// file on a drive without a trash, say: it stayed where it was with no word
/// before), and Undo restores this file, not another of the same name that
/// went to the Trash before it
pub fn trash(path: &str) {
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    let argv = vec!["sh".to_string(), "-c".into(), TRASH_SH.into(), "sh".into(), path.to_string(), name, TRASHED_AS.to_string()];
    std::thread::spawn(move || {
        let _ = std::process::Command::new("setsid").arg("-f").args(argv).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    });
}

/// A picture decoded with a ceiling on its memory (128 MB; image's own is
/// 512 MB a decode, and a desktop of photos decoded them all at once;
/// audit #44). One that's larger is skipped: its icon shows instead. Turned
/// the way its EXIF says (a phone's photos lay on their side, 24 Dec)
pub fn open_limited(path: &str) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    let mut r = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    r.limits(limits.clone());
    // (ImageReader::decode's own steps, with the orientation read between)
    let mut d = r.into_decoder().ok()?;
    limits.reserve(d.total_bytes()).ok()?;
    d.set_limits(limits).ok()?;
    let turn = d.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(d).ok()?;
    img.apply_orientation(turn);
    Some(img)
}

/// A thumbnail for a picture on the desktop, `px` device pixels at most
/// (decoded on the caller's thread)
pub fn thumbnail(path: &str, px: u32) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let img = open_limited(path)?.thumbnail(px, px).to_rgba8();
    let (w, h) = img.dimensions();
    Some(slint::SharedPixelBuffer::clone_from_slice(img.as_raw(), w, h))
}

/// A picture filling `w` × `h` (cropped to cover, as PreserveAspectCrop),
/// for the Photos widget
pub fn cover(path: &str, w: u32, h: u32) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let img = open_limited(path)?;
    let (iw, ih) = (img.width().max(1) as f32, img.height().max(1) as f32);
    let s = (w as f32 / iw).max(h as f32 / ih);
    let (cw, ch) = ((w as f32 / s).round().max(1.0) as u32, (h as f32 / s).round().max(1.0) as u32);
    let (x, y) = ((img.width().saturating_sub(cw)) / 2, (img.height().saturating_sub(ch)) / 2);
    let out = img.crop_imm(x, y, cw.min(img.width()), ch.min(img.height())).resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgba8();
    Some(slint::SharedPixelBuffer::clone_from_slice(out.as_raw(), w, h))
}

/// A square picture cut to a Material shape (MaterialShape's `source`: Now
/// Playing's cookie, a small photo's clover), its edge smoothed over a pixel
/// (Slint can't clip to a path: the shape is cut into the pixels, by core's
/// polar shapes, the same radii the QML's MaterialShape draws)
pub fn cut_to_shape(px: &mut slint::SharedPixelBuffer<slint::Rgba8Pixel>, name: &str) {
    let side = px.width().min(px.height());
    if px.width() != px.height() || side == 0 {
        return;
    }
    let out = tessera_core::surfaces::polar::cut(px.as_bytes(), side, name);
    *px = slint::SharedPixelBuffer::clone_from_slice(&out, side, side);
}

/// A picture cut to the corners of the glass under it (core's squircle.slint
/// and the plugin: a superellipse, n = 4, reaching 1.28 × the radius), its
/// edge smoothed over a pixel. `radius` in the picture's own pixels
pub fn cut_to_glass(px: &mut slint::SharedPixelBuffer<slint::Rgba8Pixel>, radius: f32) {
    let (w, h) = (px.width() as usize, px.height() as usize);
    let re = (radius * 1.28).min(w.min(h) as f32 / 2.0);
    if re < 1.0 {
        return;
    }
    let n = re.ceil() as usize;
    let out = px.make_mut_slice();
    for y in 0..n.min(h) {
        for x in 0..n.min(w) {
            // (from the corner's centre, 0 at the straight sides)
            let (dx, dy) = ((re - x as f32 - 0.5).max(0.0) / re, (re - y as f32 - 0.5).max(0.0) / re);
            let f = (dx.powi(4) + dy.powi(4)).powf(0.25);
            if f <= 0.5 {
                continue;
            }
            // (the distance to the edge: the curve's value over its slope)
            let slope = (dx.powi(6) + dy.powi(6)).sqrt() / f.powi(3);
            let keep = (0.5 - (f - 1.0) * re / slope).clamp(0.0, 1.0);
            if keep >= 1.0 {
                continue;
            }
            for (cx, cy) in [(x, y), (w - 1 - x, y), (x, h - 1 - y), (w - 1 - x, h - 1 - y)] {
                let p = &mut out[cy * w + cx];
                p.a = (p.a as f32 * keep).round() as u8;
            }
        }
    }
}

/// Pictures in the Photos widget's folder
pub fn pictures(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .map(|e| e.path().to_string_lossy().into_owned())
                .filter(|p| {
                    let l = p.to_lowercase();
                    [".jpg", ".jpeg", ".png", ".webp"].iter().any(|x| l.ends_with(x))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, dir: bool) -> Entry {
        Entry { name: name.into(), path: format!("/d/{name}"), dir, modified: 0 }
    }

    #[test]
    fn icons_for_files() {
        assert_eq!(icon_name(&e("x", true)), "folder");
        assert_eq!(icon_name(&e("a.JPG", false)), "image-x-generic");
        assert_eq!(icon_name(&e("a.pdf", false)), "application-pdf");
        assert_eq!(icon_name(&e("a.rs", false)), "text-x-generic");
        assert!(is_picture(&e("a.png", false)) && !is_picture(&e("a.svg", false)) && !is_picture(&e("a.png", true)));
    }

    #[test]
    fn a_cookie_keeps_its_middle_and_drops_its_corners() {
        let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(100, 100);
        for p in px.make_mut_slice() {
            *p = slint::Rgba8Pixel { r: 255, g: 0, b: 0, a: 255 };
        }
        cut_to_shape(&mut px, "cookie9");
        let at = |x: usize, y: usize| px.as_slice()[y * 100 + x].a;
        assert_eq!(at(50, 50), 255);
        assert_eq!(at(1, 1), 0);
        assert_eq!(at(98, 98), 0);
        let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(100, 100);
        for p in px.make_mut_slice() {
            *p = slint::Rgba8Pixel { r: 255, g: 0, b: 0, a: 255 };
        }
        cut_to_shape(&mut px, "clover4");
        // (a pinch between two leaves is inside the box but outside the clover)
        assert_eq!(px.as_slice()[12 * 100 + 66].a, 0);
        assert_eq!(px.as_slice()[50 * 100 + 50].a, 255);
    }

    #[test]
    fn a_picture_cut_to_the_glass() {
        let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(200, 120);
        px.make_mut_slice().fill(slint::Rgba8Pixel { r: 9, g: 9, b: 9, a: 255 });
        cut_to_glass(&mut px, 36.0);
        let a = |x: usize, y: usize| px.as_slice()[y * 200 + x].a;
        // the four corners alike
        for (x, y) in [(0, 0), (199, 0), (0, 119), (199, 119), (4, 4), (195, 115)] {
            assert_eq!(a(x, y), 0, "{x},{y}");
        }
        // inside the glass's curve, outside a round corner's (r 36: 10.5 px in)
        assert_eq!(a(9, 9), 255);
        // the sides are whole past the corner, and the middle
        assert_eq!((a(100, 0), a(0, 60), a(100, 60)), (255, 255, 255));
    }

    #[test]
    fn a_photo_is_turned_as_its_exif_says() {
        let mut jpg = Vec::new();
        image::DynamicImage::new_rgb8(40, 20).write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        // (an APP1 after the start marker: one TIFF entry, orientation 6)
        let app1 = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        jpg.splice(2..2, app1.iter().copied());
        let f = std::env::temp_dir().join(format!("tessera-exif-{}.jpg", std::process::id()));
        std::fs::write(&f, &jpg).unwrap();
        let img = open_limited(&f.to_string_lossy()).unwrap();
        let _ = std::fs::remove_file(&f);
        assert_eq!((img.width(), img.height()), (20, 40));
    }

    #[test]
    fn lists_a_folder() {
        let d = std::env::temp_dir().join(format!("tessera-desk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("zdir")).unwrap();
        std::fs::write(d.join("b.txt"), "").unwrap();
        std::fs::write(d.join("a.png"), "").unwrap();
        std::fs::write(d.join(".hidden"), "").unwrap();
        let l = list(&d);
        assert_eq!(l.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["zdir", "a.png", "b.txt"]);
        assert_eq!(pictures(&d.to_string_lossy()).len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
