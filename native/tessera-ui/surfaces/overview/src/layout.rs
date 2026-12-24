//! Where everything in the Overview goes (shell/modules/overview/Overview.qml's
//! numbers), as pure functions: the grid of spaces (a row per display with
//! several), the macOS-style strip, each window's miniature inside its
//! space, the edge zones, and what's under a point.

pub use crate::wm::Rect;
use crate::wm::spaces::{Geo, Side, Zone};
use crate::services::clients::Client;

/// Text heights at the shell's sizes (small 12 px, body 13 px)
pub const SMALL_H: f32 = 15.0;
pub const BODY_H: f32 = 16.0;

/// The search field's box (with the glass's shadow margin of 20 round it)
pub const SEARCH_W: f32 = 560.0;
pub const SEARCH_H: f32 = 52.0;
pub const SEARCH_M: f32 = 20.0;

pub fn search_y(mac: bool, h: f32) -> f32 {
    if mac {
        (h * 0.36).round()
    } else {
        64.0
    }
}

/// Overview.placeIn: a window's place within a space on display `geo`, from
/// that display's corner. A window sent to a space another display isn't
/// showing keeps its old place (Hyprland), so it's mapped across from the
/// display it's on.
pub fn place_in(at: (f32, f32), size: (f32, f32), geo: Geo, displays: &[Geo]) -> Rect {
    let (cx, cy) = (at.0 + size.0 / 2.0, at.1 + size.1 / 2.0);
    let inside = |g: &Geo| cx >= g.x && cx < g.x + g.w && cy >= g.y && cy < g.y + g.h;
    let src = if inside(&geo) { geo } else { displays.iter().find(|g| inside(g)).copied().unwrap_or(geo) };
    let (sx, sy) = (geo.w / src.w.max(1.0), geo.h / src.h.max(1.0));
    Rect { x: (at.0 - src.x) * sx, y: (at.1 - src.y) * sy, w: size.0 * sx, h: size.1 * sy }
}

/// fullscreen: 0 none, 1 maximized, 2 fullscreen (bit flags)
pub fn is_full(c: &Client) -> bool {
    c.fullscreen & 2 != 0
}

/// Stacking like Hyprland: tiled, then floating by focus (recent on top),
/// then fullscreen and maximized
pub fn stack(c: &Client) -> i32 {
    if c.fullscreen > 0 {
        3000
    } else if c.floating {
        2000 - c.focus_history_id.clamp(0, 999)
    } else {
        1
    }
}

/// The room between the grid's cells
pub const GRID_GAP: f32 = 24.0;

/// Spaces per line (`most`: the longest row's cells, its + among them): up to 5 (6 with a row per display)
pub fn columns(rows_mode: bool, most: usize) -> usize {
    most.max(1).min(if rows_mode { 6 } else { 5 })
}

/// One cell width for every row, each row keeping its display's shape:
/// `rows` (cells: its spaces and the +, aspect h/w) per row
pub fn cell_w(w: f32, h: f32, columns: usize, rows_mode: bool, side_reserve: f32, rows: &[(usize, f32)]) -> f32 {
    let c = columns.max(1) as f32;
    let by_width = (w - 160.0 - side_reserve - (c - 1.0) * 24.0) / c;
    if !rows_mode {
        let width = 300f32.min(by_width);
        if rows.is_empty() {
            return width;
        }
        // (one display: fitted to the height too, so many spaces don't run
        // off the bottom; grid() starts them 40 px under the search)
        let avail = h - (search_y(false, h) + SEARCH_H + 2.0 * SEARCH_M + 40.0) - 48.0;
        let (mut fixed, mut per_w) = (32.0 * (rows.len() - 1) as f32, 0.0);
        for (n, aspect) in rows {
            let lines = ((*n).max(1) as f32 / c).ceil();
            fixed += lines * (8.0 + SMALL_H) + (lines - 1.0) * 24.0;
            per_w += lines * aspect;
        }
        return 80f32.max(width.min((avail - fixed) / per_w.max(0.1)));
    }
    // rows below the search: label 28, title 26 + gap 24 a line, 32 between rows
    let avail = h - 64.0 - 52.0 - 40.0 - 48.0;
    let (mut fixed, mut per_w) = (0.0, 0.0);
    for (n, aspect) in rows {
        let lines = ((*n).max(1) as f32 / c).ceil();
        fixed += 28.0 + lines * 50.0 + 32.0;
        per_w += lines * aspect;
    }
    80f32.max(300f32.min(by_width).min((avail - fixed) / per_w.max(0.1)))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellBox {
    pub id: i32,
    pub row: usize,
    pub rect: Rect,
    /// the title under it
    pub title: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowBox {
    pub name: String,
    /// the display's label (rows mode)
    pub label: (f32, f32),
    pub cells: Vec<CellBox>,
    /// the + after its last space, a cell like them (its title under it as theirs)
    pub plus: Rect,
}

/// The grid: `rows` (display, its spaces, its aspect) under the search, a +
/// for a new space at each row's end (24 Dec; it wraps like any cell)
pub fn grid(w: f32, h: f32, rows: &[(String, Vec<i32>, f32)], columns: usize, cell_w: f32, rows_mode: bool, material: bool) -> Vec<RowBox> {
    let cols = columns.max(1);
    let line_h = |aspect: f32| cell_w * aspect + 8.0 + SMALL_H;
    let row_h = |n: usize, aspect: f32| {
        let lines = n.max(1).div_ceil(cols) as f32;
        (if rows_mode { BODY_H + 8.0 } else { 0.0 }) + lines * line_h(aspect) + (lines - 1.0) * 24.0
    };
    let total: f32 = rows.iter().map(|(_, ids, a)| row_h(ids.len() + 1, *a)).sum::<f32>() + 32.0 * (rows.len().max(1) - 1) as f32;
    let search_bottom = search_y(false, h) + SEARCH_H + 2.0 * SEARCH_M;
    let mut y = (search_bottom + 40.0).max((h - total) / 2.0);
    let mut out = Vec::new();
    for (ri, (name, ids, aspect)) in rows.iter().enumerate() {
        let shown = (ids.len() + 1).min(cols) as f32;
        let gw = shown * cell_w + (shown - 1.0) * 24.0;
        let x0 = ((w - gw) / 2.0).round();
        let label = (x0 + if material { 12.0 } else { 0.0 }, y);
        let top = y + if rows_mode { BODY_H + 8.0 } else { 0.0 };
        let ch = cell_w * aspect;
        let place = |i: usize| Rect { x: x0 + (i % cols) as f32 * (cell_w + GRID_GAP), y: top + (i / cols) as f32 * (line_h(*aspect) + 24.0), w: cell_w, h: ch };
        let cells = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let r = place(i);
                CellBox { id, row: ri, rect: r, title: Rect { x: r.x, y: r.y + ch + 8.0, w: cell_w, h: SMALL_H } }
            })
            .collect();
        out.push(RowBox { name: name.clone(), label, cells, plus: place(ids.len()) });
        y += row_h(ids.len() + 1, *aspect) + 32.0;
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacRow {
    pub name: String,
    pub label: (f32, f32),
    pub tiles: Vec<CellBox>,
    /// the + button: x, y, size
    pub plus: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mac {
    pub bar_h: f32,
    pub rows: Vec<MacRow>,
}

/// The macOS style: a strip of spaces per display on a bar at the top
pub fn mac(w: f32, h: f32, rows: &[(String, Vec<i32>, f32)], rows_mode: bool, material: bool) -> Mac {
    let n_rows = rows.len().max(1) as f32;
    let strip_h = if rows_mode { 48f32.max(96f32.min((h * 0.42) / n_rows - 40.0)) } else { 120.0 };
    let mut y = if rows_mode { 40.0 } else { 20.0 };
    let mut out = Vec::new();
    for (name, ids, aspect) in rows {
        let n = ids.len().max(1) as f32;
        let tile_w = (strip_h / aspect.max(0.01)).min(170.0).min((w - 220.0 - (n - 1.0) * 24.0) / n);
        let tile_h = (tile_w * aspect).round();
        let shown = ids.len() as f32;
        let sw = shown * tile_w + (shown - 1.0).max(0.0) * 24.0;
        // (the + comes right after the last space, the two centred together:
        // alone at the far right it read as something else's)
        let size = if material { 40.0 } else { 36.0 };
        let x0 = ((w - (sw + 24.0 + size)) / 2.0).round();
        let sy = y + if rows_mode { 20.0 } else { 6.0 };
        let tiles = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let r = Rect { x: x0 + i as f32 * (tile_w + 24.0), y: sy, w: tile_w, h: tile_h };
                CellBox { id, row: out.len(), rect: r, title: Rect { x: r.x, y: sy + tile_h + 6.0, w: tile_w, h: SMALL_H } }
            })
            .collect();
        let plus = Rect { x: x0 + sw + 24.0, y: sy + tile_h / 2.0 - size / 2.0, w: size, h: size };
        out.push(MacRow { name: name.clone(), label: (28.0, y), tiles, plus });
        y += (if rows_mode { 20.0 } else { 0.0 }) + strip_h + 26.0 + 16.0;
    }
    Mac { bar_h: y - 16.0 + 20.0, rows: out }
}

/// The size a window's picture is taken at ahead of an opening (device
/// pixels): as wide as a space is drawn at most (300 in the grid, 170 in the
/// strip), `screen_w` its display's logical width
pub fn ahead(size: (i32, i32), screen_w: f32, scale: f32, mac: bool) -> (u32, u32) {
    let k = if mac { 170.0 } else { 300.0 } / screen_w.max(1.0) * scale.max(1.0);
    let px = |v: i32| (v as f32 * k).ceil().max(4.0) as u32;
    (px(size.0), px(size.1))
}

/// One edge zone's pill: where, its head's height, its chips' grid
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneBox {
    pub name: String,
    pub side: Side,
    pub rect: Rect,
    pub head_h: f32,
    /// the space chips' places (relative to the pill), when it's open
    pub chips: Vec<(i32, Rect)>,
}

/// Each other display's zone on the edge that faces it; `label_w`: its
/// label's width; `expanded`: the zone whose spaces are open, with them
pub fn zones(w: f32, h: f32, top_y: f32, zones: &[Zone], label_w: impl Fn(&str) -> f32, expanded: Option<(&str, &[i32])>) -> Vec<ZoneBox> {
    zones
        .iter()
        .map(|z| {
            let vertical = z.side.vertical();
            let head_h = if vertical { 68.0 } else { 44.0 };
            let open = expanded.filter(|(n, _)| *n == z.name).map(|(_, ids)| ids).unwrap_or(&[]);
            let cols = if vertical { 2 } else { 9 };
            let (cw, chh) = if open.is_empty() {
                (0.0, 0.0)
            } else {
                let c = open.len().min(cols) as f32;
                let lines = open.len().div_ceil(cols) as f32;
                (c * 36.0 + (c - 1.0) * 8.0, lines * 36.0 + (lines - 1.0) * 8.0)
            };
            let head_w = if vertical { 96.0 } else { 20.0 + 8.0 + label_w(&z.name) + 32.0 };
            let pill_w = head_w.max(if open.is_empty() { 0.0 } else { cw + 16.0 });
            let pill_h = head_h + if open.is_empty() { 0.0 } else { chh + 8.0 };
            let along = (z.index as f32 - (z.count as f32 - 1.0) / 2.0) * if vertical { 80.0 } else { 200.0 };
            let x = match z.side {
                Side::Left => 16.0,
                Side::Right => w - 16.0 - pill_w,
                _ => (w / 2.0 - pill_w / 2.0 + along).round(),
            };
            let y = match z.side {
                Side::Top => top_y,
                Side::Bottom => h - 16.0 - pill_h,
                _ => (h / 2.0 - pill_h / 2.0 + along).round(),
            };
            let x0 = ((pill_w - cw) / 2.0).round();
            let chips = open.iter().enumerate().map(|(i, &id)| (id, Rect { x: x0 + (i % cols) as f32 * 44.0, y: head_h + (i / cols) as f32 * 44.0, w: 36.0, h: 36.0 })).collect();
            ZoneBox { name: z.name.clone(), side: z.side, rect: Rect { x, y, w: pill_w, h: pill_h }, head_h, chips }
        })
        .collect()
}

/// Where a dragged space would go: the place its middle, moved by `d`, is
/// nearest on its row (its own: nothing moves)
pub fn place_for(cells: &[CellBox], row: usize, id: i32, d: (f32, f32)) -> i32 {
    let Some(c) = cells.iter().find(|c| c.id == id) else { return 0 };
    let (px, py) = (c.rect.center().0 + d.0, c.rect.center().1 + d.1);
    let off = |c: &CellBox| (c.rect.center().0 - px).hypot(c.rect.center().1 - py);
    cells.iter().filter(|c| c.row == row).min_by(|a, b| off(a).total_cmp(&off(b))).map_or(0, |c| c.id)
}

/// How far each space steps aside for `id` at `drop`'s place (in `cells`'
/// order; the dragged one's: from its own place to its new one)
pub fn aside(cells: &[CellBox], id: i32, drop: i32) -> Vec<(f32, f32)> {
    let mut out = vec![(0.0, 0.0); cells.len()];
    let Some(row) = cells.iter().find(|c| c.id == id).map(|c| c.row) else { return out };
    let line: Vec<usize> = (0..cells.len()).filter(|i| cells[*i].row == row).collect();
    let at = |x: i32| line.iter().position(|i| cells[*i].id == x);
    let (Some(from), Some(to)) = (at(id), at(drop)) else { return out };
    for (k, new) in crate::wm::make_way(line.len(), from, to).into_iter().enumerate() {
        let (a, b) = (&cells[line[k]].rect, &cells[line[new]].rect);
        out[line[k]] = (b.x - a.x, b.y - a.y);
    }
    out
}

/// The + of row `row`, as the keys pick it (the spaces are their ids, above 0)
pub fn plus_id(row: usize) -> i32 {
    -(row as i32) - 1
}

/// The row whose + is picked (None: a space is)
pub fn plus_row(picked: i32) -> Option<usize> {
    (picked < 0).then(|| (-picked - 1) as usize)
}

/// What the arrows go through, in reading order: each row's spaces, then its +
pub fn spots(cells: &[CellBox], plus: &[Rect]) -> Vec<(i32, Rect)> {
    let rows = plus.len().max(cells.iter().map(|c| c.row + 1).max().unwrap_or(0));
    (0..rows)
        .flat_map(|row| cells.iter().filter(move |c| c.row == row).map(|c| (c.id, c.rect)).chain(plus.get(row).map(|r| (plus_id(row), *r))))
        .collect()
}

/// The arrows: Left and Right the one before or after; Up and Down the
/// nearest on the line above or below (by where they are: counting a line's
/// worth of places went askew between displays with fewer spaces, 24 Dec)
pub fn step(spots: &[(i32, Rect)], picked: i32, dx: i32, dy: i32) -> i32 {
    if spots.is_empty() {
        return picked;
    }
    let i = spots.iter().position(|s| s.0 == picked).unwrap_or(0);
    if dy == 0 {
        return spots[(i as i32 + dx).clamp(0, spots.len() as i32 - 1) as usize].0;
    }
    let (px, py) = spots[i].1.center();
    let off = |r: &Rect| (r.center().1 - py) * dy as f32;
    let Some(line) = spots.iter().map(|s| off(&s.1)).filter(|d| *d > 1.0).min_by(f32::total_cmp) else { return spots[i].0 };
    spots
        .iter()
        .filter(|s| (off(&s.1) - line).abs() <= 1.0)
        .min_by(|a, b| (a.1.center().0 - px).abs().total_cmp(&(b.1.center().0 - px).abs()))
        .map_or(picked, |s| s.0)
}

/// The + under a point (`titled`: the grid's, its title under it too)
pub fn plus_at(plus: &[Rect], titled: bool, px: f32, py: f32) -> Option<usize> {
    let more = if titled { 8.0 + SMALL_H } else { 0.0 };
    plus.iter().position(|r| Rect { h: r.h + more, ..*r }.has(px, py))
}

/// The space a dragged window would go to: its picture or its title (0: none)
pub fn space_at(cells: &[CellBox], px: f32, py: f32) -> i32 {
    cells.iter().find(|c| Rect { h: c.title.y + c.title.h - c.rect.y, ..c.rect }.has(px, py)).map_or(0, |c| c.id)
}

/// The grid: a window dropped on a row's + (or right after its last space)
/// makes a new space there, between two cells one in front of the right one;
/// at a full line's end it goes in front of the next line's first. Anywhere
/// else is nothing: letting go there cancels the drag.
pub fn grid_space_drop(cells: &[CellBox], plus: &[Rect], px: f32, py: f32) -> Option<NewDrop> {
    if space_at(cells, px, py) != 0 {
        return None;
    }
    if let Some(row) = plus_at(plus, true, px, py) {
        return Some(NewDrop { row, before: 0, gap: None });
    }
    for (row, _) in plus.iter().enumerate() {
        let line: Vec<&CellBox> = cells.iter().filter(|c| c.row == row).collect();
        for (i, c) in line.iter().enumerate() {
            if py < c.rect.y || py >= c.title.y + c.title.h {
                continue;
            }
            let (l, r) = (c.rect.x, c.rect.x + c.rect.w);
            let mark = |x: f32| Some(Rect { x, y: c.rect.y, w: 0.0, h: c.rect.h });
            if px >= l - GRID_GAP && px < l {
                return Some(NewDrop { row, before: c.id, gap: mark(l - GRID_GAP / 2.0) });
            }
            if px >= r && px < r + GRID_GAP {
                return Some(match line.get(i + 1) {
                    Some(n) => NewDrop { row, before: n.id, gap: mark(r + GRID_GAP / 2.0) },
                    None => NewDrop { row, before: 0, gap: None },
                });
            }
        }
    }
    None
}

/// A window dragged on the macOS strip makes a new space there (its row and
/// the space it goes in front of; 0 = after the last): over a row's +, in the
/// gap between two spaces, or anywhere else on the bar that isn't a space.
/// Below the bar it's nothing (letting go there cancels the drag).
pub fn new_space_drop(cells: &[CellBox], plus: &[Rect], bar_h: f32, px: f32, py: f32) -> Option<NewDrop> {
    if py < 0.0 || py >= bar_h {
        return None;
    }
    // a space (its picture or its title) is a move onto that space
    if space_at(cells, px, py) != 0 {
        return None;
    }
    let slack = |r: &Rect| Rect { x: r.x - 8.0, y: r.y - 8.0, w: r.w + 16.0, h: r.h + 16.0 };
    if let Some(row) = plus.iter().position(|r| slack(r).has(px, py)) {
        return Some(NewDrop { row, before: 0, gap: None });
    }
    // the row: the one whose strip this is level with, else the nearest
    let band = |row: usize| -> Option<(f32, f32)> {
        let mut it = cells.iter().filter(|c| c.row == row);
        let first = it.next()?;
        Some(it.fold((first.rect.y, first.title.y + first.title.h), |(a, b), c| (a.min(c.rect.y), b.max(c.title.y + c.title.h))))
    };
    let rows = plus.len().max(cells.iter().map(|c| c.row + 1).max().unwrap_or(0));
    let row = (0..rows)
        .filter_map(|r| band(r).map(|b| (r, b)))
        .min_by(|a, b| {
            let d = |(lo, hi): (f32, f32)| if py < lo { lo - py } else if py > hi { py - hi } else { 0.0 };
            d(a.1).total_cmp(&d(b.1))
        })
        .map(|(r, _)| r)
        .unwrap_or(0);
    let mut line: Vec<&CellBox> = cells.iter().filter(|c| c.row == row).collect();
    line.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
    if let Some((lo, hi)) = band(row) {
        if py >= lo - 12.0 && py <= hi + 12.0 {
            for pair in line.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let (l, r) = (a.rect.x + a.rect.w, b.rect.x);
                if px >= l && px < r {
                    return Some(NewDrop { row, before: b.id, gap: Some(Rect { x: (l + r) / 2.0, y: a.rect.y, w: 0.0, h: a.rect.h }) });
                }
            }
        }
    }
    Some(NewDrop { row, before: 0, gap: None })
}

/// Where a dragged window would make a new space (new_space_drop, grid_space_drop)
#[derive(Clone, Debug, PartialEq)]
pub struct NewDrop {
    pub row: usize,
    /// the space it goes in front of (0: after the last)
    pub before: i32,
    /// the gap's marker: x is its middle, y and h the spaces' pictures
    pub gap: Option<Rect>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wm::spaces::Geo;

    fn g(x: f32, y: f32, w: f32, h: f32) -> Geo {
        Geo { x, y, w, h }
    }

    #[test]
    fn windows_sit_where_they_are_on_their_display() {
        let here = g(0.0, 0.0, 1920.0, 1080.0);
        let r = place_in((100.0, 50.0), (800.0, 600.0), here, &[here]);
        assert_eq!(r, Rect { x: 100.0, y: 50.0, w: 800.0, h: 600.0 });
        // still on the other (larger) display: mapped across
        let other = g(1920.0, 0.0, 3840.0, 2160.0);
        let r = place_in((1920.0 + 400.0, 200.0), (800.0, 400.0), here, &[here, other]);
        assert_eq!(r, Rect { x: 200.0, y: 100.0, w: 400.0, h: 200.0 });
    }

    #[test]
    fn stacking_like_hyprland() {
        let tiled = Client::default();
        let floating = Client { floating: true, focus_history_id: 2, ..Default::default() };
        let newer = Client { floating: true, focus_history_id: 0, ..Default::default() };
        let full = Client { fullscreen: 2, ..Default::default() };
        assert!(stack(&tiled) < stack(&floating) && stack(&floating) < stack(&newer) && stack(&newer) < stack(&full));
        assert!(is_full(&full) && !is_full(&Client { fullscreen: 1, ..Default::default() }));
    }

    #[test]
    fn the_grid_under_the_search() {
        assert_eq!(columns(false, 3), 3);
        assert_eq!(columns(false, 9), 5);
        assert_eq!(columns(true, 9), 6);
        assert_eq!(cell_w(1920.0, 1080.0, 5, false, 0.0, &[]), 300.0);
        assert_eq!(cell_w(1280.0, 800.0, 5, false, 0.0, &[]), (1280.0 - 160.0 - 96.0) / 5.0);
        // one display, sixteen spaces on 1366x768: the four lines fit the height
        let a = 768.0 / 1366.0;
        let cw = cell_w(1366.0, 768.0, 5, false, 0.0, &[(16, a)]);
        let lines = 4.0;
        let total = lines * (cw * a + 8.0 + SMALL_H) + (lines - 1.0) * 24.0;
        assert!(64.0 + SEARCH_H + 2.0 * SEARCH_M + 40.0 + total <= 768.0 - 48.0 + 0.01, "{cw} {total}");
        // a few spaces: as wide as before
        assert_eq!(cell_w(1920.0, 1080.0, 5, false, 0.0, &[(3, 1080.0 / 1920.0)]), 300.0);
        let rows = vec![("DP-1".to_string(), vec![1, 2, 3, 4, 5, 6, 7], 0.5625)];
        let gr = grid(1920.0, 1080.0, &rows, 5, 300.0, false, false);
        let c = &gr[0].cells;
        assert_eq!(c.len(), 7);
        // centred, five a line
        assert_eq!(c[0].rect.x, ((1920.0 - (5.0 * 300.0 + 4.0 * 24.0)) / 2.0f32).round());
        assert_eq!(c[5].rect.x, c[0].rect.x);
        assert!(c[5].rect.y > c[0].rect.y + c[0].rect.h);
        // never above the search
        assert!(c[0].rect.y >= 64.0 + 92.0 + 40.0);
        // (a dragged space: a little is nothing, it can be put back; most of
        // the way to a place is that place)
        let far = c[2].rect.x - c[0].rect.x;
        assert_eq!(place_for(c, 0, 1, (20.0, 5.0)), 1);
        assert_eq!(place_for(c, 0, 1, (far * 0.9, 0.0)), 3);
        // 1 goes after 3: 2 and 3 step back one, it takes the third's place
        let a = aside(c, 1, 3);
        assert_eq!(a[0], (far, 0.0));
        assert!((a[1].0 + far / 2.0).abs() < 0.5 && (a[2].0 + far / 2.0).abs() < 0.5);
        assert!(aside(c, 1, 1).iter().all(|d| *d == (0.0, 0.0)));
    }

    #[test]
    fn rows_per_display_shrink_to_fit() {
        let rows = [(5, 0.5625), (5, 0.5625), (5, 0.5625), (5, 0.5625)];
        let w = cell_w(1920.0, 1080.0, 5, true, 0.0, &rows);
        assert!(w < 300.0 && w >= 80.0);
    }

    #[test]
    fn the_mac_strip() {
        let rows = vec![("DP-1".to_string(), vec![1, 2, 3], 0.5625)];
        let m = mac(1920.0, 1080.0, &rows, false, false);
        let t = &m.rows[0].tiles;
        assert_eq!(t[0].rect.w, 170.0); // (120 / 0.5625 is wider: capped)
        assert_eq!(t[1].rect.x - t[0].rect.x, 194.0);
        // the + right after the last space, the strip and it centred
        let p = m.rows[0].plus;
        assert_eq!(p.x, t[2].rect.x + t[2].rect.w + 24.0);
        assert_eq!(t[0].rect.x, ((1920.0 - (3.0 * 170.0 + 2.0 * 24.0 + 24.0 + 36.0)) / 2.0f32).round());
        assert_eq!(m.rows[0].plus.w, 36.0);
        assert_eq!(m.bar_h, 20.0 + 120.0 + 26.0 + 20.0);
        assert_eq!(place_for(t, 0, 1, (t[2].rect.x - t[0].rect.x, 0.0)), 3);
    }

    #[test]
    fn zones_on_their_edges() {
        let z = vec![Zone { name: "DP-1".into(), side: Side::Right, index: 0, count: 1 }, Zone { name: "DP-2".into(), side: Side::Top, index: 0, count: 1 }];
        let b = zones(1920.0, 1080.0, 12.0, &z, |_| 60.0, None);
        assert_eq!(b[0].rect, Rect { x: 1920.0 - 16.0 - 96.0, y: (540.0f32 - 34.0).round(), w: 96.0, h: 68.0 });
        assert_eq!((b[1].rect.y, b[1].rect.w, b[1].rect.h), (12.0, 120.0, 44.0));
        // held over: its spaces open below the head
        let b = zones(1920.0, 1080.0, 12.0, &z, |_| 60.0, Some(("DP-1", &[101, 102, 103])));
        assert_eq!(b[0].chips.len(), 3);
        assert_eq!(b[0].chips[2].1, Rect { x: 8.0, y: 68.0 + 44.0, w: 36.0, h: 36.0 });
        assert_eq!(b[0].rect.h, 68.0 + 80.0 + 8.0);
    }

    /// A grid as the Overview lays it out: its cells and each row's +
    fn laid(rows: &[(String, Vec<i32>, f32)], rows_mode: bool) -> (Vec<CellBox>, Vec<Rect>) {
        let cols = columns(rows_mode, rows.iter().map(|r| r.1.len() + 1).max().unwrap());
        let cw = cell_w(1920.0, 1080.0, cols, rows_mode, 0.0, &rows.iter().map(|r| (r.1.len() + 1, r.2)).collect::<Vec<_>>());
        let g = grid(1920.0, 1080.0, rows, cols, cw, rows_mode, false);
        (g.iter().flat_map(|r| r.cells.clone()).collect(), g.iter().map(|r| r.plus).collect())
    }

    #[test]
    fn the_grid_has_a_plus_after_each_rows_last_space() {
        // two spaces: beside the second, a cell like it
        let (c, p) = laid(&[("eDP-1".into(), vec![1, 2], 0.5625)], false);
        assert_eq!((p[0].x, p[0].y, p[0].w, p[0].h), (c[1].rect.x + c[1].rect.w + 24.0, c[1].rect.y, c[1].rect.w, c[1].rect.h));
        // the three centred together
        assert!((c[0].rect.x + p[0].x + p[0].w - 1920.0).abs() <= 1.0);
        // a full line: it wraps to the next
        let (c, p) = laid(&[("eDP-1".into(), vec![1, 2, 3, 4, 5], 0.5625)], false);
        assert_eq!(p[0].x, c[0].rect.x);
        assert!(p[0].y > c[0].title.y + c[0].title.h);
        // one for each display, and the next display's row starts below it
        let (c, p) = laid(&[("A".into(), vec![1, 2, 3, 4, 5, 6], 0.5625), ("B".into(), vec![101], 0.5625)], true);
        assert_eq!(p.len(), 2);
        assert!(p[0].y > c[0].rect.y && c[6].rect.y > p[0].y + p[0].h);
        assert_eq!(p[1].y, c[6].rect.y);
        // twenty spaces on 1366x768: the last line, the + alone on it, is on the screen
        let a = 768.0 / 1366.0;
        let cw = cell_w(1366.0, 768.0, 5, false, 0.0, &[(21, a)]);
        let g = grid(1366.0, 768.0, &[("eDP-1".into(), (1..=20).collect(), a)], 5, cw, false, false);
        assert!(g[0].plus.y + g[0].plus.h + 8.0 + SMALL_H <= 768.0);
    }

    #[test]
    fn the_arrows_reach_every_space_and_the_plus() {
        let (c, p) = laid(&[("eDP-1".into(), vec![1, 2, 3, 4, 5, 6, 7], 0.5625)], false);
        let s = spots(&c, &p);
        assert_eq!(s.iter().map(|x| x.0).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6, 7, -1]);
        assert_eq!(step(&s, 2, 1, 0), 3);
        assert_eq!(step(&s, 7, 1, 0), -1);
        assert_eq!(step(&s, -1, 1, 0), -1);
        assert_eq!(step(&s, 1, -1, 0), 1);
        // down a line: the one below; past the line's end, its last (the +)
        assert_eq!((step(&s, 1, 0, 1), step(&s, 2, 0, 1), step(&s, 5, 0, 1)), (6, 7, -1));
        assert_eq!((step(&s, 7, 0, -1), step(&s, 1, 0, -1), step(&s, 6, 0, 1)), (2, 1, 6));
        assert_eq!(step(&[], 4, 1, 0), 4);
        assert_eq!((plus_row(plus_id(0)), plus_row(plus_id(2)), plus_row(3)), (Some(0), Some(2), None));
    }

    #[test]
    fn down_goes_to_the_next_displays_row_whatever_its_length() {
        // one space on A, four on B: down from A's only space is B's first
        let (c, p) = laid(&[("A".into(), vec![1], 0.5625), ("B".into(), vec![101, 102, 103, 104], 0.5625)], true);
        let s = spots(&c, &p);
        let below = step(&s, 1, 0, 1);
        assert!([101, 102, 103].contains(&below), "{below}");
        let x = |id: i32| s.iter().find(|q| q.0 == id).unwrap().1.center().0;
        assert!(s.iter().filter(|q| q.0 > 100).all(|q| (q.1.center().0 - x(1)).abs() >= (x(below) - x(1)).abs()));
        assert!([1, -1].contains(&step(&s, 104, 0, -1)));
        // the strip's one row: nothing above or below, the + at its end
        let m = mac(1920.0, 1080.0, &[("A".into(), vec![1, 2], 0.5625)], false, false);
        let s = spots(&m.rows[0].tiles, &[m.rows[0].plus]);
        assert_eq!((step(&s, 1, 0, 1), step(&s, 2, 0, -1), step(&s, 2, 1, 0)), (1, 2, -1));
    }

    #[test]
    fn a_window_dropped_on_the_grids_plus_or_between_cells_makes_a_space() {
        let (c, p) = laid(&[("eDP-1".into(), vec![1, 2, 3, 4, 5, 6], 0.5625)], false);
        let mid = |i: usize| c[i].rect.center().1;
        let at = |px: f32, py: f32| grid_space_drop(&c, &p, px, py).map(|d| (d.row, d.before, d.gap.map(|g| g.x)));
        // on a space or its title: a move there
        assert_eq!(at(c[1].rect.x + 5.0, mid(1)), None);
        assert_eq!(at(c[1].rect.x + 5.0, c[1].title.y + 2.0), None);
        assert_eq!(space_at(&c, c[1].rect.x + 5.0, c[1].title.y + 2.0), 2);
        // the +, its title too
        let (px, py) = p[0].center();
        assert_eq!(at(px, py), Some((0, 0, None)));
        assert_eq!(at(px, p[0].y + p[0].h + 10.0), Some((0, 0, None)));
        assert_eq!(plus_at(&p, false, px, p[0].y + p[0].h + 10.0), None);
        // between 1 and 2: in front of 2, marked in the middle
        let g = c[1].rect.x - 12.0;
        assert_eq!(at(g, mid(0)), Some((0, 2, Some(g))));
        // left of the first: in front of it
        assert_eq!(at(c[0].rect.x - 5.0, mid(0)).map(|d| d.1), Some(1));
        // a full line's end, and the next line's start: in front of 6
        assert_eq!(at(c[4].rect.x + c[4].rect.w + 5.0, mid(4)).map(|d| d.1), Some(6));
        assert_eq!(at(c[5].rect.x - 5.0, mid(5)).map(|d| d.1), Some(6));
        // between the last and the +: after the last
        assert_eq!(at(c[5].rect.x + c[5].rect.w + 5.0, mid(5)), Some((0, 0, None)));
        // the background: nothing
        assert_eq!(at(20.0, mid(0)), None);
        assert_eq!(at(c[0].rect.x + 5.0, 1070.0), None);
    }

    #[test]
    fn a_window_dropped_in_another_displays_row_goes_there() {
        let (c, p) = laid(&[("A".into(), vec![1, 2], 0.5625), ("B".into(), vec![101, 102], 0.5625)], true);
        let (px, py) = p[1].center();
        assert_eq!(grid_space_drop(&c, &p, px, py).map(|d| (d.row, d.before)), Some((1, 0)));
        assert_eq!(grid_space_drop(&c, &p, c[3].rect.x - 6.0, c[3].rect.center().1).map(|d| (d.row, d.before)), Some((1, 102)));
    }

    #[test]
    fn a_window_dropped_off_the_spaces_makes_a_new_one() {
        // three spaces on one display, the + after them
        let m = mac(1920.0, 1080.0, &[("eDP-1".into(), vec![1, 2, 3], 1080.0 / 1920.0)], false, false);
        let cells: Vec<CellBox> = m.rows[0].tiles.clone();
        let plus = vec![m.rows[0].plus];
        let (a, b) = (&cells[0], &cells[1]);
        let mid_y = a.rect.y + a.rect.h / 2.0;
        // onto a space: that's a move there, not a new one
        assert_eq!(new_space_drop(&cells, &plus, m.bar_h, a.rect.x + 5.0, mid_y), None);
        // onto its title too
        assert_eq!(new_space_drop(&cells, &plus, m.bar_h, a.rect.x + 5.0, a.title.y + 2.0), None);
        // the +: a new one after the last
        let (px, py) = plus[0].center();
        assert_eq!(new_space_drop(&cells, &plus, m.bar_h, px, py).map(|d| (d.row, d.before)), Some((0, 0)));
        // between 1 and 2: in front of 2, with the marker in the gap's middle
        let gx = (a.rect.x + a.rect.w + b.rect.x) / 2.0;
        let d = new_space_drop(&cells, &plus, m.bar_h, gx, mid_y).unwrap();
        assert_eq!((d.row, d.before), (0, 2));
        assert_eq!(d.gap.map(|g| g.x), Some(gx));
        // elsewhere on the bar (left of everything, above the strip): after the last
        assert_eq!(new_space_drop(&cells, &plus, m.bar_h, 10.0, mid_y).map(|d| d.before), Some(0));
        assert_eq!(new_space_drop(&cells, &plus, m.bar_h, gx, 2.0).map(|d| d.before), Some(0));
        // below the bar: nothing (the drag is cancelled)
        assert_eq!(new_space_drop(&cells, &plus, m.bar_h, gx, m.bar_h + 40.0), None);
    }

    #[test]
    fn a_new_space_goes_on_the_row_it_was_dropped_by() {
        let rows = vec![("A".to_string(), vec![1, 2], 0.5625), ("B".to_string(), vec![101, 102], 0.5625)];
        let m = mac(1920.0, 1080.0, &rows, true, false);
        let cells: Vec<CellBox> = m.rows.iter().flat_map(|r| r.tiles.clone()).collect();
        let plus: Vec<Rect> = m.rows.iter().map(|r| r.plus).collect();
        let b = &m.rows[1].tiles;
        let gx = (b[0].rect.x + b[0].rect.w + b[1].rect.x) / 2.0;
        let d = new_space_drop(&cells, &plus, m.bar_h, gx, b[0].rect.y + 4.0).unwrap();
        assert_eq!((d.row, d.before), (1, 102));
        let (px, py) = plus[1].center();
        assert_eq!(new_space_drop(&cells, &plus, m.bar_h, px, py).map(|d| (d.row, d.before)), Some((1, 0)));
    }

    #[test]
    fn pictures_taken_ahead_are_as_large_as_drawn() {
        assert_eq!(ahead((1920, 1200), 1920.0, 1.0, false), (300, 188));
        assert_eq!(ahead((960, 1200), 1920.0, 2.0, true), (170, 213));
        // (a sliver still has a picture)
        assert_eq!(ahead((10, 10), 1920.0, 1.0, true), (4, 4));
    }
}
