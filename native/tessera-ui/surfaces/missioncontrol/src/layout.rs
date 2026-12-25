//! Mission Control's places (shell/modules/missioncontrol/MissionControl.qml):
//! the spaces bar along the top and the current space's windows spread out
//! below in the grid that keeps them largest.

pub use crate::wm::Rect;

/// The spaces bar's cards: 150 px wide, the screen's shape
pub const CARD_W: f32 = 150.0;
pub const BAR_Y: f32 = 44.0;
pub const TITLE_H: f32 = 15.0;
pub const GAP: f32 = 32.0;
/// room under each window for its icon or chip
pub const UNDER: f32 = 28.0;

pub fn card_h(screen: (f32, f32)) -> f32 {
    (screen.1 * CARD_W / screen.0.max(1.0)).round()
}

/// The narrowest a card gets when many spaces share the bar
pub const CARD_MIN_W: f32 = 90.0;

/// The cards, centred, 16 px apart; narrower (to 90 px) when 150 px ones
/// would run off the screen's sides
pub fn cards(n: usize, screen: (f32, f32)) -> Vec<Rect> {
    let gaps = (n.max(1) - 1) as f32 * 16.0;
    let fit = ((screen.0 - 32.0 - gaps) / n.max(1) as f32).floor();
    let w = CARD_W.min(fit).max(CARD_MIN_W);
    let h = (screen.1 * w / screen.0.max(1.0)).round();
    let total = n as f32 * w + gaps;
    let x0 = ((screen.0 - total) / 2.0).round();
    (0..n).map(|i| Rect { x: x0 + i as f32 * (w + 16.0), y: BAR_Y, w, h }).collect()
}

/// Where the windows go: below the bar, 48 px in from the edges
pub fn stage(screen: (f32, f32)) -> Rect {
    let top = BAR_Y + card_h(screen) + 6.0 + TITLE_H + 40.0;
    Rect { x: 48.0, y: top, w: screen.0 - 96.0, h: screen.1 - top - 48.0 }
}

/// The columns and rows that keep the smallest window largest, and that scale
pub fn fit(sizes: &[(f32, f32)], w: f32, h: f32) -> (usize, usize, f32) {
    let n = sizes.len();
    if n == 0 {
        return (1, 1, 0.0);
    }
    let mut best = (1, n, 0.0f32);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
        let ch = (h - GAP * (rows - 1) as f32 - UNDER * rows as f32) / rows as f32;
        let worst = sizes.iter().map(|(sw, sh)| (cw / sw.max(1.0)).min(ch / sh.max(1.0))).fold(f32::INFINITY, f32::min);
        if worst > best.2 {
            best = (cols, rows, worst);
        }
    }
    best
}

/// Each window's place on the stage (a short last row is centred)
pub fn tiles(sizes: &[(f32, f32)], stage: Rect) -> Vec<Rect> {
    let (cols, rows, scale) = fit(sizes, stage.w, stage.h);
    let k = scale.min(0.9);
    let cell_w = (stage.w - GAP * (cols - 1) as f32) / cols as f32;
    let cell_h = (stage.h - GAP * (rows - 1) as f32) / rows as f32;
    let n = sizes.len();
    sizes
        .iter()
        .enumerate()
        .map(|(i, (sw, sh))| {
            let (col, row) = (i % cols, i / cols);
            let in_row = cols.min(n - row * cols);
            let offset = (cols - in_row) as f32 * (cell_w + GAP) / 2.0;
            let (w, h) = (sw * k, sh * k);
            Rect { x: stage.x + offset + col as f32 * (cell_w + GAP) + (cell_w - w) / 2.0, y: stage.y + row as f32 * (cell_h + GAP) + (cell_h - UNDER - h) / 2.0, w, h }
        })
        .collect()
}

/// "All Windows | This Space", between the spaces and the windows
pub fn switch(screen: (f32, f32)) -> Rect {
    Rect { x: ((screen.0 - SWITCH_W) / 2.0).round(), y: stage(screen).y - 34.0, w: SWITCH_W, h: 28.0 }
}
pub const SWITCH_W: f32 = 220.0;

/// All windows, an app's together: its panel's margin, its heading, the two
/// lines under each window, between windows and between panels
pub const PAD: f32 = 14.0;
pub const HEAD: f32 = 44.0;
pub const LABEL: f32 = 42.0;
const BETWEEN: f32 = 14.0;
const APART: f32 = 16.0;
/// a panel is no narrower: room for its app's name
const PANEL_MIN: f32 = 170.0;

/// Each app's panel and its windows' places: every window equally high, as
/// high as lets them all fit; the panels side by side, line by line, centred
pub fn grouped(groups: &[Vec<(f32, f32)>], stage: Rect) -> Vec<(Rect, Vec<Rect>)> {
    let tallest = groups.iter().flatten().map(|s| s.1 * 0.9).fold(0.0, f32::max).min(stage.h);
    let mut h = tallest.max(24.0);
    loop {
        let (placed, high) = at_height(groups, stage, h);
        if high <= stage.h || h <= 24.0 {
            let down = ((stage.h - high) / 2.0).max(0.0);
            return placed
                .into_iter()
                .map(|(p, t)| (Rect { y: p.y + down, ..p }, t.into_iter().map(|r| Rect { y: r.y + down, ..r }).collect()))
                .collect();
        }
        h = (h - 4.0).max(24.0);
    }
}

fn at_height(groups: &[Vec<(f32, f32)>], stage: Rect, h: f32) -> (Vec<(Rect, Vec<Rect>)>, f32) {
    let inner = stage.w - 2.0 * PAD;
    // (each panel by itself, at 0, 0)
    let mut panels: Vec<(Rect, Vec<Rect>)> = groups
        .iter()
        .map(|g| {
            let (mut x, mut y, mut wide) = (0.0f32, 0.0f32, 0.0f32);
            let mut t: Vec<Rect> = Vec::new();
            for (sw, sh) in g {
                let w = (h * (sw / sh.max(1.0)).clamp(0.6, 2.2)).min(inner);
                if x > 0.0 && x + w > inner {
                    (x, y) = (0.0, y + h + LABEL + BETWEEN);
                }
                t.push(Rect { x: PAD + x, y: HEAD + y, w, h });
                x += w + BETWEEN;
                wide = wide.max(x - BETWEEN);
            }
            let w = (wide + 2.0 * PAD).max(PANEL_MIN);
            // (fewer than its heading's room: in the middle)
            let aside = (w - 2.0 * PAD - wide) / 2.0;
            t.iter_mut().for_each(|r| r.x += aside);
            (Rect { x: 0.0, y: 0.0, w, h: HEAD + y + h + LABEL + 4.0 }, t)
        })
        .collect();
    let (mut from, mut y) = (0, 0.0);
    while from < panels.len() {
        let (mut to, mut w) = (from, 0.0);
        while to < panels.len() && (to == from || w + APART + panels[to].0.w <= stage.w) {
            w += panels[to].0.w + if to > from { APART } else { 0.0 };
            to += 1;
        }
        let mut x = stage.x + (stage.w - w) / 2.0;
        let high = panels[from..to].iter().map(|p| p.0.h).fold(0.0, f32::max);
        for (p, t) in &mut panels[from..to] {
            let (dx, dy) = (x.round(), (stage.y + y).round());
            (p.x, p.y) = (dx, dy);
            t.iter_mut().for_each(|r| {
                r.x += dx;
                r.y += dy;
            });
            x += p.w + APART;
        }
        y += high + APART;
        from = to;
    }
    (panels, (y - APART).max(0.0))
}

/// The arrow keys (#534): the window nearest `from` in direction `d`
/// ((1, 0) right, (-1, 0) left, (0, 1) down, (0, -1) up), by their centres:
/// only those that lie that way, the nearest along it first, a step aside
/// counting double; None when nothing lies that way
pub fn nearest(rects: &[Rect], from: usize, d: (i32, i32)) -> Option<usize> {
    let c = |r: &Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (fx, fy) = c(rects.get(from)?);
    rects
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != from)
        .filter_map(|(i, r)| {
            let (x, y) = c(r);
            let (along, aside) = if d.0 != 0 { ((x - fx) * d.0 as f32, (y - fy).abs()) } else { ((y - fy) * d.1 as f32, (x - fx).abs()) };
            (along > 1.0).then_some((i, along + 2.0 * aside))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_go_to_the_nearest_window_that_way() {
        let r = |x: f32, y: f32| Rect { x, y, w: 100.0, h: 100.0 };
        // a b c
        //  d e
        let t = [r(0.0, 0.0), r(200.0, 0.0), r(400.0, 0.0), r(100.0, 200.0), r(300.0, 200.0)];
        assert_eq!(nearest(&t, 0, (1, 0)), Some(1));
        assert_eq!(nearest(&t, 1, (1, 0)), Some(2));
        assert_eq!(nearest(&t, 2, (1, 0)), None);
        assert_eq!(nearest(&t, 0, (0, 1)), Some(3));
        assert_eq!(nearest(&t, 2, (0, 1)), Some(4));
        assert_eq!(nearest(&t, 4, (-1, 0)), Some(3));
        assert_eq!(nearest(&t, 3, (0, -1)), Some(0));
        assert_eq!(nearest(&t, 0, (0, -1)), None);
        assert_eq!(nearest(&t, 9, (1, 0)), None);
    }

    #[test]
    fn every_apps_windows_stay_together_and_on_screen() {
        let screen = (1920.0, 1080.0);
        let s = stage(screen);
        assert!(switch(screen).y > BAR_Y + card_h(screen) + 6.0 + TITLE_H && switch(screen).y + 28.0 < s.y);
        let term = (950.0, 1000.0);
        for g in [vec![vec![(1900.0, 1000.0)]], vec![vec![term; 2], vec![(1900.0, 1000.0)], vec![(400.0, 700.0)]], vec![vec![term; 14], vec![(1900.0, 1000.0); 5], vec![(600.0, 400.0)]]] {
            let p = grouped(&g, s);
            assert_eq!(p.iter().map(|p| p.1.len()).collect::<Vec<_>>(), g.iter().map(Vec::len).collect::<Vec<_>>());
            let high = p[0].1[0].h;
            for (i, (r, t)) in p.iter().enumerate() {
                assert!(r.x >= s.x - 1.0 && r.x + r.w <= s.x + s.w + 1.0 && r.y >= s.y - 1.0 && r.y + r.h <= s.y + s.h + 1.0, "{r:?}");
                assert!(t.iter().all(|t| t.h == high && t.x >= r.x && t.x + t.w <= r.x + r.w && t.y >= r.y && t.y + t.h + LABEL <= r.y + r.h));
                for (q, _) in &p[i + 1..] {
                    assert!(r.x + r.w <= q.x || r.y + r.h <= q.y, "{r:?} over {q:?}");
                }
            }
            assert!(high > 80.0, "{high}");
        }
        assert!(grouped(&[], s).is_empty());
    }

    #[test]
    fn the_bar() {
        assert_eq!(card_h((1920.0, 1080.0)), 84.0);
        let c = cards(3, (1920.0, 1080.0));
        assert_eq!(c[0].x, ((1920.0 - 482.0) / 2.0f32).round());
        assert_eq!(c[1].x - c[0].x, 166.0);
        let s = stage((1920.0, 1080.0));
        assert_eq!((s.x, s.y, s.w), (48.0, 44.0 + 84.0 + 6.0 + 15.0 + 40.0, 1824.0));
    }

    #[test]
    fn many_spaces_narrow_the_cards_to_stay_on_screen() {
        // nine on 1366 px: 150 px ones would need 1478 px
        let c = cards(9, (1366.0, 768.0));
        assert!(c[0].w < CARD_W && c[0].w >= CARD_MIN_W);
        assert!(c[0].x >= 0.0 && c[8].x + c[8].w <= 1366.0);
        assert_eq!(c[0].h, (768.0 * c[0].w / 1366.0f32).round());
    }

    #[test]
    fn windows_as_large_as_they_fit() {
        // one window: alone, never larger than 90 %
        let t = tiles(&[(1920.0, 1080.0)], Rect { x: 0.0, y: 0.0, w: 1824.0, h: 843.0 });
        assert!(t[0].w <= 1920.0 * 0.9 + 0.01);
        // two wide windows on a wide stage: side by side
        let (cols, rows, _) = fit(&[(1600.0, 900.0), (1600.0, 900.0)], 1824.0, 600.0);
        assert_eq!((cols, rows), (2, 1));
        // three: the short last row is centred
        let t = tiles(&[(800.0, 800.0), (800.0, 800.0), (800.0, 800.0)], Rect { x: 0.0, y: 0.0, w: 1000.0, h: 1000.0 });
        let (cols, _, _) = fit(&[(800.0, 800.0), (800.0, 800.0), (800.0, 800.0)], 1000.0, 1000.0);
        assert_eq!(cols, 2);
        assert!((t[2].x + t[2].w / 2.0 - 500.0).abs() < 0.5);
        assert_eq!(fit(&[], 100.0, 100.0), (1, 1, 0.0));
    }
}
