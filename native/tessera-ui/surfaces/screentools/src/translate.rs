//! Circle to Search's Translate, laid over the picture (as Google Lens's):
//! the words Live Text read in the circled area (livetext.read, tesseract)
//! grouped into lines, the lines into paragraphs; each paragraph translated
//! (tessera_core::services::ai::translate: local first, cloud after asking)
//! and drawn where it was, on the colour that was behind it, its text sized
//! to the lines it replaces. circle.rs draws it (tr-blocks) and switches
//! between the translation and the original.

use super::livetext::Word;

/// A paragraph of the circled text: its box as fractions of the picture
/// (so it fits the circled area at any scale), its lines' height, its text
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// a line's height (the median), a fraction of the picture's
    pub line_h: f32,
    pub lines: usize,
    pub text: String,
    /// the colour behind it, and the ink that reads on it
    pub bg: [u8; 3],
    pub fg: [u8; 3],
}

/// One line of words (in the picture's pixels)
#[derive(Clone, Debug)]
struct Line {
    id: String,
    par: String,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    text: String,
}

/// The paragraph a line is in: tesseract's "block.par" of "block.par.line"
fn par_of(line: &str) -> String {
    line.rsplit_once('.').map_or(line, |(p, _)| p).to_string()
}

/// Two pieces of a paragraph joined: a word broken with a hyphen at a
/// line's end is joined up again
fn join(a: &str, b: &str) -> String {
    if a.is_empty() {
        return b.to_string();
    }
    match a.strip_suffix('-') {
        Some(head) if b.chars().next().is_some_and(char::is_lowercase) && head.chars().last().is_some_and(char::is_alphabetic) => format!("{head}{b}"),
        _ => format!("{a} {b}"),
    }
}

/// Words (in reading order, as Live Text gives them) → paragraphs. A line
/// joins the paragraph above when tesseract put them in the same one, the
/// gap between them is under a line's height, they're about the same size
/// and they overlap across
pub fn group(words: &[Word], page: (f32, f32)) -> Vec<Block> {
    let (pw, ph) = (page.0.max(1.0), page.1.max(1.0));
    let mut lines: Vec<Line> = Vec::new();
    for w in words {
        let t = w.text.trim();
        if t.is_empty() {
            continue;
        }
        let (y0, y1) = (w.ly.min(w.y), (w.ly + w.lh).max(w.y + w.h));
        match lines.last_mut() {
            Some(l) if l.id == w.line => {
                l.x0 = l.x0.min(w.x);
                l.x1 = l.x1.max(w.x + w.w);
                l.y0 = l.y0.min(y0);
                l.y1 = l.y1.max(y1);
                l.text = format!("{} {t}", l.text);
            }
            _ => lines.push(Line { id: w.line.clone(), par: par_of(&w.line), x0: w.x, y0, x1: w.x + w.w, y1, text: t.to_string() }),
        }
    }
    let mut out: Vec<(Block, Vec<f32>, String)> = Vec::new();
    for l in lines {
        let lh = l.y1 - l.y0;
        let joins = out.last().is_some_and(|(b, hs, par)| {
            let (bx0, by1, bx1) = (b.x, b.y + b.h, b.x + b.w);
            let mean = hs.iter().sum::<f32>() / hs.len() as f32;
            *par == l.par && l.y0 - by1 < 0.9 * mean && lh < 1.6 * mean && lh > mean / 1.6 && l.x0 < bx1 && l.x1 > bx0
        });
        if joins {
            let (b, hs, _) = out.last_mut().unwrap();
            let (x1, y1) = ((b.x + b.w).max(l.x1), (b.y + b.h).max(l.y1));
            b.x = b.x.min(l.x0);
            b.y = b.y.min(l.y0);
            b.w = x1 - b.x;
            b.h = y1 - b.y;
            b.lines += 1;
            b.text = join(&b.text, &l.text);
            hs.push(lh);
        } else {
            out.push((Block { x: l.x0, y: l.y0, w: l.x1 - l.x0, h: lh, lines: 1, text: l.text.clone(), ..Default::default() }, vec![lh], l.par.clone()));
        }
    }
    out.into_iter()
        .map(|(mut b, mut hs, _)| {
            hs.sort_by(|a, b| a.total_cmp(b));
            b.line_h = hs[hs.len() / 2] / ph;
            b.x /= pw;
            b.y /= ph;
            b.w /= pw;
            b.h /= ph;
            b
        })
        .collect()
}

/// The ink that reads on a colour: near-black on light, near-white on dark
pub fn ink_for(bg: [u8; 3]) -> [u8; 3] {
    let lum = (0.2126 * bg[0] as f32 + 0.7152 * bg[1] as f32 + 0.0722 * bg[2] as f32) / 255.0;
    if lum > 0.55 { [24, 24, 28] } else { [250, 250, 250] }
}

/// The colour behind a block: the mean of a ring just outside its box (the
/// text itself would darken it)
pub fn behind(img: &image::RgbaImage, b: &Block) -> [u8; 3] {
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    if iw < 1.0 || ih < 1.0 {
        return [255, 255, 255];
    }
    let pad = 3.0;
    let x0 = (b.x * iw - pad).clamp(0.0, iw - 1.0) as u32;
    let y0 = (b.y * ih - pad).clamp(0.0, ih - 1.0) as u32;
    let x1 = ((b.x + b.w) * iw + pad).clamp(0.0, iw - 1.0) as u32;
    let y1 = ((b.y + b.h) * ih + pad).clamp(0.0, ih - 1.0) as u32;
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    let mut add = |x: u32, y: u32| {
        let p = img.get_pixel(x, y);
        for c in 0..3 {
            sum[c] += p[c] as u64;
        }
        n += 1;
    };
    for x in x0..=x1 {
        add(x, y0);
        add(x, y1);
    }
    for y in y0..=y1 {
        add(x0, y);
        add(x1, y);
    }
    if n == 0 {
        return [255, 255, 255];
    }
    [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
}

/// A translated paragraph's place and size in the circled area (logical
/// px, from its top-left): its box (a little larger), and the text's size,
/// smaller until the translation fits (a longer translation grows the box
/// down when even the smallest size doesn't)
pub fn layout(b: &Block, text: &str, sel_w: f32, sel_h: f32) -> (f32, f32, f32, f32, f32) {
    let pad = 2.0;
    let (x, y) = (b.x * sel_w - pad, b.y * sel_h - pad);
    let (w, h) = (b.w * sel_w + 2.0 * pad, b.h * sel_h + 2.0 * pad);
    let start = (b.line_h * sel_h * 0.78).clamp(8.0, 48.0);
    let (size, need) = fit_size(w - 2.0 * pad, h, start, text.chars().count());
    (x, y, w, h.max(need), size)
}

/// The largest text size up to `size` at which `chars` characters fit in
/// w × h (about half a size's width a character, lines 1.25 sizes apart),
/// and the height they need at it; never under 8 px
pub fn fit_size(w: f32, h: f32, size: f32, chars: usize) -> (f32, f32) {
    let need = |s: f32| {
        let per_line = (w / (s * 0.52)).floor().max(1.0);
        (chars as f32 / per_line).ceil().max(1.0) * s * 1.25
    };
    let mut s = size.max(8.0);
    while need(s) > h && s > 8.0 {
        s = (s * 0.92).max(8.0);
    }
    (s, need(s))
}

/// What Copy takes: the paragraphs, a line each
pub fn copy_text(texts: &[String]) -> String {
    texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(x: f32, y: f32, ww: f32, h: f32, text: &str, line: &str) -> Word {
        Word { x, y, w: ww, h, text: text.into(), block: line.split('.').next().unwrap().into(), line: line.into(), ly: y, lh: h }
    }

    #[test]
    fn words_make_lines_and_lines_make_paragraphs() {
        // a heading, then a two-line paragraph (tesseract: one paragraph of
        // two lines), then a far-off caption in another block
        let words = vec![
            w(10.0, 10.0, 60.0, 30.0, "Ausgang", "1.1.1"),
            w(10.0, 60.0, 40.0, 14.0, "Bitte", "2.1.1"),
            w(55.0, 60.0, 45.0, 14.0, "nicht", "2.1.1"),
            w(105.0, 60.0, 30.0, 14.0, "rau-", "2.1.1"),
            w(10.0, 78.0, 40.0, 14.0, "chen", "2.1.2"),
            w(300.0, 180.0, 40.0, 12.0, "Seite", "3.1.1"),
        ];
        let b = group(&words, (400.0, 200.0));
        assert_eq!(b.len(), 3, "{b:?}");
        assert_eq!(b[0].text, "Ausgang");
        assert_eq!(b[1].text, "Bitte nicht rauchen");
        assert_eq!(b[1].lines, 2);
        // its box, as fractions: x 10..135, y 60..92
        assert!((b[1].x - 10.0 / 400.0).abs() < 1e-4 && (b[1].w - 125.0 / 400.0).abs() < 1e-4);
        assert!((b[1].y - 60.0 / 200.0).abs() < 1e-4 && (b[1].h - 32.0 / 200.0).abs() < 1e-4);
        assert!((b[1].line_h - 14.0 / 200.0).abs() < 1e-4);
        assert_eq!(b[2].text, "Seite");
    }

    #[test]
    fn a_paragraph_breaks_at_a_gap_or_a_change_of_size() {
        // the same paragraph to tesseract, but a big gap: two blocks
        let gap = vec![w(0.0, 0.0, 50.0, 10.0, "one", "1.1.1"), w(0.0, 40.0, 50.0, 10.0, "two", "1.1.2")];
        assert_eq!(group(&gap, (100.0, 100.0)).len(), 2);
        // a heading over body text: two blocks
        let size = vec![w(0.0, 0.0, 80.0, 30.0, "Big", "1.1.1"), w(0.0, 32.0, 50.0, 10.0, "small", "1.1.2")];
        assert_eq!(group(&size, (100.0, 100.0)).len(), 2);
        // side by side columns in one paragraph id don't merge across
        let cols = vec![w(0.0, 0.0, 30.0, 10.0, "left", "1.1.1"), w(60.0, 12.0, 30.0, 10.0, "right", "1.1.2")];
        assert_eq!(group(&cols, (100.0, 100.0)).len(), 2);
        // a hyphen before a capital stays
        assert_eq!(join("Nord-", "Ost"), "Nord- Ost");
        assert_eq!(join("Ver-", "kehr"), "Verkehr");
        assert!(group(&[], (10.0, 10.0)).is_empty());
    }

    #[test]
    fn the_translation_fits_where_the_text_was() {
        let b = Block { x: 0.25, y: 0.5, w: 0.5, h: 0.1, line_h: 0.1, lines: 1, text: "Ausgang".into(), ..Default::default() };
        // a 400 × 200 area: 200 × 20 px, its line 20 px: text about 15.6 px
        let (x, y, ww, h, size) = layout(&b, "Exit", 400.0, 200.0);
        assert_eq!((x, y, ww), (98.0, 98.0, 204.0));
        assert!((size - 15.6).abs() < 0.01 && h >= 24.0, "{size} {h}");
        // a long translation: smaller, at least 8 px, the box grows down when it must
        let (s, need) = fit_size(100.0, 20.0, 16.0, 200);
        assert!(s == 8.0 && need > 20.0);
        let (s, need) = fit_size(200.0, 40.0, 16.0, 20);
        assert_eq!(s, 16.0);
        assert!(need <= 40.0);
    }

    #[test]
    fn ink_reads_on_what_was_behind() {
        assert_eq!(ink_for([255, 255, 255]), [24, 24, 28]);
        assert_eq!(ink_for([20, 30, 40]), [250, 250, 250]);
        let mut img = image::RgbaImage::from_pixel(100, 100, image::Rgba([200, 10, 10, 255]));
        // text in the middle doesn't count
        for x in 40..60 {
            img.put_pixel(x, 50, image::Rgba([0, 0, 0, 255]));
        }
        let b = Block { x: 0.4, y: 0.45, w: 0.2, h: 0.1, ..Default::default() };
        assert_eq!(behind(&img, &b), [200, 10, 10]);
        assert_eq!(copy_text(&["a ".into(), "".into(), "b".into()]), "a\nb");
    }
}
