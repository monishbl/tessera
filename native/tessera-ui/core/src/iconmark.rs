//! A logo told apart from what it sits on, from the picture alone: no theme,
//! no list of apps (Clear, Tinted and Themed icons, see appicon.rs).
//!
//! The icon is cut into areas of one colour (or one smooth gradient). Those
//! along its outline are the plate, whatever its shape (a squircle, a disc,
//! a tilted box); what they enclose is the mark. A thin frame round the
//! plate is peeled off first. A plain plate (a disc, a square, a squircle)
//! only holds the mark and goes; one with a shape of its own (Stremio's
//! diamond) is what you know it by: it stays, the mark cut out of it. An icon with no plate, or whose inside is too
//! small to stand for it, is a drawing: it's kept whole, and its tones are
//! spread by colour as well as light so its parts stay apart.
use crate::appicon::Img;

/// The side icons are measured at
pub const N: usize = 96;

#[derive(Clone, Debug)]
pub struct Marks {
    /// it sat on a plate: only `mask`'s part is the logo
    pub plated: bool,
    /// its plate has a shape of its own: that's drawn, less the mark
    pub cut: bool,
    /// N×N: where the logo is, the plate's colour (as if nothing were on
    /// it), and how far the logo stands from it around there
    mask: Vec<f32>,
    under: Vec<[f32; 3]>,
    reach: Vec<f32>,
    /// the logo's box, 0..1 (left, top, right, bottom)
    pub bbox: [f32; 4],
    /// tones: the colours' main axis, and its range over the logo
    axis: [f32; 3],
    lo: f32,
    hi: f32,
    /// how far its tones are apart, 0 (one tone) to 1
    range: f32,
}

fn lab(c: [f32; 3]) -> [f32; 3] {
    let l = c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    let m = [
        (0.412_221_46 * l[0] + 0.536_332_55 * l[1] + 0.051_445_995 * l[2]).cbrt(),
        (0.211_903_5 * l[0] + 0.680_699_5 * l[1] + 0.107_396_96 * l[2]).cbrt(),
        (0.088_302_46 * l[0] + 0.281_718_85 * l[1] + 0.629_978_7 * l[2]).cbrt(),
    ];
    [
        0.210_454_26 * m[0] + 0.793_617_8 * m[1] - 0.004_072_047 * m[2],
        1.977_998_5 * m[0] - 2.428_592_2 * m[1] + 0.450_593_7 * m[2],
        0.025_904_037 * m[0] + 0.782_771_77 * m[1] - 0.808_675_77 * m[2],
    ]
}
fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Areas of one colour or smooth gradient (Felzenszwalb & Huttenlocher's
/// graph cut): each pixel's area, its root pixel; usize::MAX outside `on`
fn areas(px: &[[f32; 3]], on: &[bool]) -> Vec<usize> {
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut edges: Vec<(f32, usize, usize)> = Vec::with_capacity(N * N * 4);
    for y in 0..N {
        for x in 0..N {
            let i = y * N + x;
            if !on[i] {
                continue;
            }
            for (dx, dy) in [(1i32, 0i32), (0, 1), (1, 1), (-1, 1)] {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx < 0 || nx >= N as i32 || ny >= N as i32 {
                    continue;
                }
                let j = ny as usize * N + nx as usize;
                if on[j] {
                    edges.push((dist(px[i], px[j]), i, j));
                }
            }
        }
    }
    edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut p: Vec<usize> = (0..N * N).collect();
    let mut size = vec![1u32; N * N];
    let mut inner = vec![0f32; N * N];
    const K: f32 = 0.6;
    for &(w, i, j) in &edges {
        let (a, b) = (root(&mut p, i), root(&mut p, j));
        if a != b && w <= (inner[a] + K / size[a] as f32).min(inner[b] + K / size[b] as f32) {
            p[b] = a;
            size[a] += size[b];
            inner[a] = w;
        }
    }
    // (specks, and the soft pixels along edges, go to the nearest in colour)
    for &(_, i, j) in &edges {
        let (a, b) = (root(&mut p, i), root(&mut p, j));
        if a != b && size[a].min(size[b]) < 14 {
            p[b] = a;
            size[a] += size[b];
        }
    }
    (0..N * N).map(|i| if on[i] { root(&mut p, i) } else { usize::MAX }).collect()
}

/// The set's box (inclusive), its pixels, and how much of its hull it fills
fn shape(on: &[bool]) -> ([usize; 4], usize, f32) {
    let mut pts: Vec<(i64, i64)> = Vec::new();
    let (mut b, mut n) = ([N, N, 0, 0], 0);
    for y in 0..N {
        let row = &on[y * N..(y + 1) * N];
        let (Some(l), Some(r)) = (row.iter().position(|v| *v), row.iter().rposition(|v| *v)) else { continue };
        n += row.iter().filter(|v| **v).count();
        b = [b[0].min(l), b[1].min(y), b[2].max(r), b[3].max(y)];
        for q in [(l, y), (r + 1, y), (l, y + 1), (r + 1, y + 1)] {
            pts.push((q.0 as i64, q.1 as i64));
        }
    }
    if n == 0 {
        return (b, 0, 0.0);
    }
    pts.sort_unstable();
    pts.dedup();
    let cross = |o: (i64, i64), a: (i64, i64), b: (i64, i64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let half = |it: &mut dyn Iterator<Item = (i64, i64)>| {
        let mut h: Vec<(i64, i64)> = Vec::new();
        for q in it {
            while h.len() >= 2 && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        h
    };
    let mut h = half(&mut pts.iter().copied());
    h.extend(half(&mut pts.iter().rev().copied()));
    let a: i64 = (0..h.len()).map(|i| { let (p, q) = (h[i], h[(i + 1) % h.len()]); p.0 * q.1 - q.0 * p.1 }).sum();
    (b, n, n as f32 / (a.abs() as f32 / 2.0).max(1.0))
}

/// `on` grown (or, `by` negative, shrunk) by a square of that many pixels
fn grown(on: &[bool], by: i32) -> Vec<bool> {
    let (r, want) = (by.abs(), by > 0);
    let pass = |v: &[bool], step: usize, at: &dyn Fn(usize) -> usize| -> Vec<bool> {
        (0..N * N)
            .map(|i| {
                let c = at(i) as i32;
                (-r..=r).any(|d| {
                    let k = c + d;
                    if k < 0 || k >= N as i32 { !want } else { v[(i as i32 + d * step as i32) as usize] == want }
                }) == want
            })
            .collect()
    };
    pass(&pass(on, 1, &|i| i % N), N, &|i| i / N)
}

/// `on` with its holes filled
fn filled(on: &[bool]) -> Vec<bool> {
    let mut out = vec![false; N * N];
    let mut q: Vec<usize> = Vec::new();
    for i in 0..N * N {
        let (x, y) = (i % N, i / N);
        if (x == 0 || y == 0 || x == N - 1 || y == N - 1) && !on[i] {
            out[i] = true;
            q.push(i);
        }
    }
    while let Some(i) = q.pop() {
        let (x, y) = (i % N, i / N);
        for j in [(x > 0).then(|| i - 1), (x < N - 1).then(|| i + 1), (y > 0).then(|| i - N), (y < N - 1).then(|| i + N)].into_iter().flatten() {
            if !on[j] && !out[j] {
                out[j] = true;
                q.push(j);
            }
        }
    }
    out.iter().map(|v| !v).collect()
}

/// A plain holder: nearly a box, a squircle or a disc (any superellipse
/// filling its box)
fn plain(on: &[bool]) -> bool {
    let (b, n, _) = shape(on);
    if n == 0 {
        return true;
    }
    let (cx, cy) = ((b[0] + b[2]) as f32 / 2.0, (b[1] + b[3]) as f32 / 2.0);
    let (rx, ry) = ((b[2] + 1 - b[0]) as f32 / 2.0, (b[3] + 1 - b[1]) as f32 / 2.0);
    [2.0f32, 2.6, 3.5, 5.0, 9.0, 40.0].iter().any(|p| {
        let (mut both, mut either) = (0, 0);
        for (i, v) in on.iter().enumerate() {
            let (x, y) = (((i % N) as f32 - cx).abs() / rx, ((i / N) as f32 - cy).abs() / ry);
            let e = x.powf(*p) + y.powf(*p) <= 1.0;
            both += (*v && e) as usize;
            either += (*v || e) as usize;
        }
        both as f32 > 0.88 * either as f32
    })
}

/// How far a plate's colours are from one smooth gradient (least squares on
/// 1, x, y), root mean square in OKLab
fn unevenness(px: &[[f32; 3]], on: &[bool]) -> f32 {
    let (mut m, mut v, mut n) = ([[0f64; 3]; 3], [[0f64; 3]; 3], 0f64);
    let at = |i: usize| [1.0, (i % N) as f64 / N as f64 - 0.5, (i / N) as f64 / N as f64 - 0.5];
    for i in (0..N * N).filter(|i| on[*i]) {
        let f = at(i);
        n += 1.0;
        for r in 0..3 {
            for c in 0..3 {
                m[r][c] += f[r] * f[c];
                v[r][c] += f[r] * px[i][c] as f64;
            }
        }
    }
    if n < 3.0 {
        return 1.0;
    }
    for k in 0..3 {
        m[k][k] += 1e-6 * n;
        let d = m[k][k];
        m[k] = m[k].map(|q| q / d);
        v[k] = v[k].map(|q| q / d);
        for r in 0..3 {
            if r != k {
                let q = m[r][k];
                for c in 0..3 {
                    m[r][c] -= q * m[k][c];
                    v[r][c] -= q * v[k][c];
                }
            }
        }
    }
    let e: f64 = (0..N * N).filter(|i| on[*i]).map(|i| { let f = at(i); (0..3).map(|c| (px[i][c] as f64 - (0..3).map(|r| f[r] * v[r][c]).sum::<f64>()).powi(2)).sum::<f64>() }).sum();
    (e / n).sqrt() as f32
}

/// The plate and the mark on it inside `on`, or None: it isn't a plate
/// with something on it. (mark, the plate's own pixels)
fn on_plate(px: &[[f32; 3]], on: &[bool], area: &[usize]) -> Option<(Vec<bool>, Vec<bool>, Vec<[f32; 3]>)> {
    let (b, n, solid) = shape(on);
    if n == 0 {
        return None;
    }
    let (w, h) = ((b[2] + 1 - b[0]) as f32, (b[3] + 1 - b[1]) as f32);
    if n < N * N / 6 || solid < 0.9 || w / h > 2.0 || h / w > 2.0 {
        return None;
    }
    let core = grown(on, -2);
    let (mut size, mut rim) = (vec![0usize; N * N], vec![0usize; N * N]);
    let mut band = 0;
    for i in (0..N * N).filter(|i| on[*i]) {
        size[area[i]] += 1;
        if !core[i] {
            rim[area[i]] += 1;
            band += 1;
        }
    }
    // along the outline: the plate; only a line along it: a bevel, neither
    let edge = |a: usize| rim[a] * 25 > band || rim[a] * 2 > size[a];
    let line = |a: usize| rim[a] * 2 > size[a];
    let plate: Vec<bool> = (0..N * N).map(|i| on[i] && edge(area[i]) && !line(area[i])).collect();
    let pn = plate.iter().filter(|v| **v).count();
    if pn < n / 6 {
        return None;
    }
    // one colour, one gradient, or shades of one colour
    let (mut ma, mut mb) = (0f32, 0f32);
    for i in (0..N * N).filter(|i| plate[*i]) {
        ma += px[i][1] / pn as f32;
        mb += px[i][2] / pn as f32;
    }
    let spread = ((0..N * N).filter(|i| plate[*i]).map(|i| (px[i][1] - ma).powi(2) + (px[i][2] - mb).powi(2)).sum::<f32>() / pn as f32).sqrt();
    let uneven = unevenness(px, &plate);
    // (one area may be any gradient; several must be shades of one colour:
    // three coloured sides are a drawing)
    let mut kinds: Vec<usize> = (0..N * N).filter(|i| plate[*i]).map(|i| area[i]).collect();
    kinds.sort_unstable();
    kinds.dedup();
    if kinds.len() > 1 && spread > 0.09 {
        return None;
    }
    if uneven > 0.075 && (spread > 0.045 || uneven > 0.13) {
        return None;
    }
    // the plate as if nothing were on it: its colours spread inwards
    let mut under = px.to_vec();
    let mut have = plate.clone();
    let mut todo: Vec<usize> = (0..N * N).filter(|i| !have[*i]).collect();
    let near = |i: usize| {
        let (x, y) = (i % N, i / N);
        [(x > 0).then(|| i - 1), (x < N - 1).then(|| i + 1), (y > 0).then(|| i - N), (y < N - 1).then(|| i + N)].into_iter().flatten()
    };
    let fill = todo.clone();
    while !todo.is_empty() {
        let mut put = Vec::new();
        todo.retain(|&i| {
            let (mut s, mut k) = ([0f32; 3], 0f32);
            for j in near(i).filter(|j| have[*j]) {
                (0..3).for_each(|c| s[c] += under[j][c]);
                k += 1.0;
            }
            if k > 0.0 {
                put.push((i, s.map(|v| v / k)));
            }
            k == 0.0
        });
        if put.is_empty() {
            break;
        }
        for (i, c) in put {
            under[i] = c;
            have[i] = true;
        }
    }
    for _ in 0..24 {
        for &i in &fill {
            let (mut s, mut k) = ([0f32; 3], 0f32);
            for j in near(i) {
                (0..3).for_each(|c| s[c] += under[j][c]);
                k += 1.0;
            }
            under[i] = s.map(|v| v / k);
        }
    }
    // the mark: enclosed, and not the plate's own colour again (the inside
    // of an A, a soft shadow)
    let mut off = vec![0f32; N * N];
    for i in (0..N * N).filter(|i| on[*i]) {
        off[area[i]] += dist(px[i], under[i]);
    }
    let mut mark: Vec<bool> = (0..N * N).map(|i| on[i] && !edge(area[i]) && off[area[i]] / size[area[i]] as f32 > 0.07).collect();
    // not bits of the plate's own drawing: a stripe across it, slivers by its outline
    let whole = mark.iter().filter(|v| **v).count();
    let inner = grown(on, -4);
    let mut each: std::collections::HashMap<usize, ([usize; 4], bool)> = Default::default();
    for i in (0..N * N).filter(|i| mark[*i]) {
        let (x, y) = (i % N, i / N);
        let e = each.entry(area[i]).or_insert(([x, y, x, y], false));
        e.0 = [e.0[0].min(x), e.0[1].min(y), e.0[2].max(x), e.0[3].max(y)];
        e.1 |= !inner[i];
    }
    let stray = |a: usize| {
        let (q, by) = each[&a];
        let (aw, ah) = ((q[2] + 1 - q[0]) as f32 / w, (q[3] + 1 - q[1]) as f32 / h);
        by && size[a] * 7 < whole || aw > 0.8 && ah < 0.25 || ah > 0.8 && aw < 0.25
    };
    for i in 0..N * N {
        mark[i] = mark[i] && !stray(area[i]);
    }
    let (mbx, mn, full) = shape(&mark);
    if mn * 40 < n {
        return None;
    }
    // a blank panel (a screen, a page) isn't a logo; nor is shading, which
    // has no edge: the step across the mark's border says which
    let mut steps = Vec::new();
    let out = grown(&mark, 1);
    for i in (0..N * N).filter(|i| out[*i] && !mark[*i]) {
        let (x, y) = ((i % N) as i32, (i / N) as i32);
        let mut m = 0f32;
        for (dx, dy) in [(3, 0), (-3, 0), (0, 3), (0, -3)] {
            let (nx, ny) = (x + dx, y + dy);
            if (0..N as i32).contains(&nx) && (0..N as i32).contains(&ny) && mark[ny as usize * N + nx as usize] {
                m = m.max(dist(px[i], px[ny as usize * N + nx as usize]));
            }
        }
        steps.push(m);
    }
    steps.sort_unstable_by(f32::total_cmp);
    // (filling nearly all of it: what a frame goes round, not a logo)
    let inside = (mbx[2] + 1 - mbx[0]) as f32 > 0.85 * w && (mbx[3] + 1 - mbx[1]) as f32 > 0.85 * h;
    if steps.get(steps.len() / 3).is_none_or(|s| *s < 0.09) || full > 0.93 && mn * 4 > n && (inside || unevenness(px, &mark) < 0.05) {
        return None;
    }
    let (mw, mh) = ((mbx[2] + 1 - mbx[0]) as f32 / w, (mbx[3] + 1 - mbx[1]) as f32 / h);
    let clear = (0..N * N).filter(|i| mark[*i]).map(|i| dist(px[i], under[i])).sum::<f32>() / mn as f32;
    // (a lighter or darker shade of the plate's own colour is mostly its
    // drawing, a facet or a shadow: it must stand out far more)
    let mean = |set: &[bool], k: usize| (0..N * N).filter(|i| set[*i]).map(|i| px[i][k]).sum::<f32>() / set.iter().filter(|v| **v).count().max(1) as f32;
    let (ka, kb) = (mean(&mark, 1), mean(&mark, 2));
    let (c0, c1) = ((ma * ma + mb * mb).sqrt(), (ka * ka + kb * kb).sqrt());
    // (not a white with a breath of it)
    let same = c0 > 0.04 && c1 > 0.5 * c0 && (ma * ka + mb * kb) / (c0 * c1) > 0.94;
    let clear = if same { clear * 0.5 } else { clear };
    (mw.min(mh) >= 0.16 && mw.max(mh) >= 0.36 && (mw * w).max(mh * h) < 2.5 * (mw * w).min(mh * h) && clear > 0.12).then_some((mark, plate, under))
}

/// Measured on the icon drawn at N×N
pub fn separate(img: &Img) -> Marks {
    assert_eq!((img.w, img.h), (N, N));
    let rgb: Vec<[f32; 3]> = img.px.iter().map(|c| if c[3] > 0.0 { [0, 1, 2].map(|k| (c[k] / c[3]).min(1.0)) } else { [0.0; 3] }).collect();
    let px: Vec<[f32; 3]> = rgb.iter().map(|c| lab(*c)).collect();
    let on: Vec<bool> = img.px.iter().map(|c| c[3] >= 0.5).collect();
    let area = areas(&px, &on);
    // the outline's inside, then without its frame, and that one's
    let mut found = None;
    let mut s = on.clone();
    for _ in 0..3 {
        if let Some(f) = on_plate(&px, &s, &area) {
            found = Some(f);
            break;
        }
        let core = grown(&s, -2);
        let (mut size, mut rim) = (vec![0usize; N * N], vec![0usize; N * N]);
        let mut band = 0;
        for i in (0..N * N).filter(|i| s[*i]) {
            size[area[i]] += 1;
            if !core[i] {
                rim[area[i]] += 1;
                band += 1;
            }
        }
        let frame: Vec<bool> = (0..N * N).map(|i| s[i] && rim[area[i]] * 25 > band).collect();
        let (n, fnn) = (s.iter().filter(|v| **v).count(), frame.iter().filter(|v| **v).count());
        // (its soft inner edge goes with it)
        let inner = grown(&(0..N * N).map(|i| s[i] && !frame[i]).collect::<Vec<_>>(), -1);
        let inner: Vec<bool> = filled(&inner).iter().zip(&s).map(|(a, b)| *a && *b).collect();
        let k = inner.iter().filter(|v| **v).count();
        // a frame: thin (under 7% of the side), round nearly all of it
        if fnn > band * 7 / 2 || k * 2 < n || k + fnn / 2 > n {
            break;
        }
        s = inner;
    }
    let plated = found.is_some();
    let (mark, plate, under) = found.unwrap_or_else(|| (on.clone(), Vec::new(), px.clone()));
    let cut = plated && !plain(&s);
    let (b, _, _) = shape(if cut { &s } else { &mark });
    let bbox = if mark.iter().any(|v| *v) { [b[0], b[1], b[2] + 1, b[3] + 1].map(|v| v as f32 / N as f32) } else { [0.0, 0.0, 1.0, 1.0] };
    // reach: the farthest from the plate within 2 pixels, on the mark
    let off: Vec<f32> = (0..N * N).map(|i| if mark[i] { dist(px[i], under[i]) } else { 0.0 }).collect();
    let around = |v: &[f32], r: i32| -> Vec<f32> {
        (0..N * N)
            .map(|i| {
                let (x, y) = ((i % N) as i32, (i / N) as i32);
                let mut m = 0f32;
                for yy in (y - r).max(0)..=(y + r).min(N as i32 - 1) {
                    for xx in (x - r).max(0)..=(x + r).min(N as i32 - 1) {
                        m = m.max(v[yy as usize * N + xx as usize]);
                    }
                }
                m
            })
            .collect()
    };
    let reach = if plated { around(&off, 2) } else { Vec::new() };
    let mask = if plated { grown(&mark, 1).iter().map(|v| *v as u8 as f32).collect() } else { Vec::new() };

    // Tones: the main axis of the logo's colours (light counts most; hue
    // still parts two colours equally light)
    const HUE: f32 = 1.4;
    let inside = grown(&mark, -1);
    let pick = |set: &[bool]| (0..N * N).filter(|i| set[*i]).map(|i| [px[i][0], px[i][1] * HUE, px[i][2] * HUE]).collect::<Vec<_>>();
    let mut cs = pick(&inside);
    if cs.len() < 60 {
        cs = pick(&mark);
    }
    let n = cs.len().max(1) as f32;
    let mean = [0, 1, 2].map(|k| cs.iter().map(|c| c[k]).sum::<f32>() / n);
    let mut cov = [[0f32; 3]; 3];
    for c in &cs {
        for r in 0..3 {
            for k in 0..3 {
                cov[r][k] += (c[r] - mean[r]) * (c[k] - mean[k]) / n;
            }
        }
    }
    let mut axis = [1.0f32, 0.2, 0.1];
    for _ in 0..24 {
        let v = [0, 1, 2].map(|r| (0..3).map(|k| cov[r][k] * axis[k]).sum::<f32>());
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if l < 1e-9 {
            axis = [1.0, 0.0, 0.0];
            break;
        }
        axis = v.map(|q| q / l);
    }
    let dot = |c: [f32; 3]| c[0] * axis[0] + c[1] * axis[1] + c[2] * axis[2];
    // which end is the strong one: on a plate the farther from it, else the lighter
    let flip = if plated {
        let k = plate.iter().filter(|v| **v).count().max(1) as f32;
        let mut p = [0f32; 3];
        for i in (0..N * N).filter(|i| plate[*i]) {
            p = [p[0] + px[i][0] / k, p[1] + px[i][1] * HUE / k, p[2] + px[i][2] * HUE / k];
        }
        dot(mean) < dot(p)
    } else {
        axis[0] < 0.0
    };
    if flip {
        axis = axis.map(|v| -v);
    }
    let mut t: Vec<f32> = cs.iter().map(|c| c[0] * axis[0] + c[1] * axis[1] + c[2] * axis[2]).collect();
    t.sort_unstable_by(f32::total_cmp);
    let at = |p: f32| t.get((p * t.len().saturating_sub(1) as f32) as usize).copied().unwrap_or(0.0);
    let (lo, hi) = (at(0.04), at(0.96));
    // (nearly one tone: one tone, not its noise spread out)
    let range = smooth(0.07, 0.22, hi - lo);
    let lo = lo.min(hi - 0.1);
    Marks { plated, cut, mask, under, reach, bbox, axis: [axis[0], axis[1] * HUE, axis[2] * HUE], lo, hi, range }
}

impl Marks {
    fn at<const K: usize>(u: f32, v: f32, get: impl Fn(usize) -> [f32; K]) -> [f32; K] {
        let (x, y) = ((u * N as f32 - 0.5).clamp(0.0, N as f32 - 1.0), (v * N as f32 - 0.5).clamp(0.0, N as f32 - 1.0));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1, fx, fy) = ((x0 + 1).min(N - 1), (y0 + 1).min(N - 1), x.fract(), y.fract());
        let q = [get(y0 * N + x0), get(y0 * N + x1), get(y1 * N + x0), get(y1 * N + x1)];
        std::array::from_fn(|k| (q[0][k] * (1.0 - fx) + q[1][k] * fx) * (1.0 - fy) + (q[2][k] * (1.0 - fx) + q[3][k] * fx) * fy)
    }

    /// A tone (`look`) as ink strength, 1 the strongest: never too faint to
    /// see, all of it strong when the logo is one tone. `light`: a drawing on
    /// a light tile, where its dark parts are the strong ones
    pub fn ink(&self, tone: f32, light: bool) -> f32 {
        let t = if light && !self.plated { 1.0 - tone } else { tone };
        let floor = if light { 0.38 } else if self.plated { 0.2 } else { 0.0 };
        1.0 - self.range * (1.0 - floor) * (1.0 - t)
    }

    /// At (u, v), where the icon's colour is `rgb` (straight): how much of
    /// the logo is there (0..1), and its tone, 0 the weakest to 1
    pub fn look(&self, u: f32, v: f32, rgb: [f32; 3]) -> (f32, f32) {
        let c = lab(rgb);
        let t = c[0] * self.axis[0] + c[1] * self.axis[1] + c[2] * self.axis[2];
        let tone = ((t - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0);
        if !self.plated {
            return (1.0, tone);
        }
        let [m, r] = Self::at(u, v, |i| [self.mask[i], self.reach[i]]);
        let there = if m <= 0.0 { 0.0 } else { m * smooth(0.18, 0.75, dist(c, Self::at(u, v, |i| self.under[i])) / r.max(0.07)) };
        if self.cut { (1.0 - there, 1.0) } else { (there, tone) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An icon from colours over (x, y) in 0..1; None: nothing there
    fn icon(f: impl Fn(f32, f32) -> Option<[f32; 3]>) -> Img {
        let px = (0..N * N).map(|i| f((i % N) as f32 / N as f32, (i / N) as f32 / N as f32).map_or([0.0; 4], |c| [c[0], c[1], c[2], 1.0])).collect();
        Img { w: N, h: N, px }
    }
    const WHITE: [f32; 3] = [1.0; 3];
    const BLUE: [f32; 3] = [0.1, 0.2, 0.7];
    fn within(x: f32, y: f32, l: f32, t: f32, r: f32, b: f32) -> bool {
        (l..r).contains(&x) && (t..b).contains(&y)
    }
    /// How much of the logo is at (x, y)
    fn there(m: &Marks, i: &Img, x: f32, y: f32) -> f32 {
        let c = i.px[(y * N as f32) as usize * N + (x * N as f32) as usize];
        m.look(x, y, [c[0], c[1], c[2]]).0
    }

    #[test]
    fn a_logo_on_a_disc_or_a_tilted_box_is_told_apart() {
        // (32×32 took a tilted box for the logo, and lost the letter on it)
        for tilted in [false, true] {
            let i = icon(|x, y| {
                let on = if tilted { within(x, y, 0.04, 0.2, 0.96, 0.8) && x + y > 0.4 && x + y < 1.6 } else { (x - 0.5).hypot(y - 0.5) < 0.47 };
                on.then(|| if within(x, y, 0.4, 0.3, 0.6, 0.7) && !within(x, y, 0.46, 0.4, 0.54, 0.6) { WHITE } else { BLUE })
            });
            let m = separate(&i);
            assert!(m.plated, "tilted {tilted}");
            assert!(there(&m, &i, 0.42, 0.5) > 0.9);
            assert!(there(&m, &i, 0.5, 0.5) < 0.1, "the plate through the letter's hole");
            assert!(there(&m, &i, 0.25, 0.5) < 0.1);
            assert!((m.bbox[0] - 0.4).abs() < 0.03 && (m.bbox[3] - 0.7).abs() < 0.03, "{:?}", m.bbox);
        }
    }

    #[test]
    fn a_plate_with_its_own_shape_stays_with_the_mark_cut_out() {
        // (Stremio: a play triangle alone could be any player)
        let i = icon(|x, y| ((x - 0.5).abs() + (y - 0.5).abs() < 0.46).then(|| if x > 0.36 && (y - 0.5).abs() < (0.7 - x) * 0.7 { WHITE } else { [0.35, 0.2 + 0.2 * y, 0.9] }));
        let m = separate(&i);
        assert!(m.plated && m.cut);
        assert!(there(&m, &i, 0.45, 0.5) < 0.1 && there(&m, &i, 0.25, 0.5) > 0.9);
        assert!(m.bbox[0] < 0.08 && m.bbox[2] > 0.92, "{:?}", m.bbox);
    }

    #[test]
    fn a_gradient_is_a_plate_and_a_frame_is_peeled_off() {
        let i = icon(|x, y| {
            Some(if !within(x, y, 0.05, 0.05, 0.95, 0.95) {
                [0.6, 0.6, 0.6]
            } else if (x - 0.5).abs() + (y - 0.5).abs() < 0.22 {
                WHITE
            } else {
                [0.9 - 0.6 * y, 0.15, 0.2 + 0.6 * y]
            })
        });
        let m = separate(&i);
        assert!(m.plated);
        assert!(there(&m, &i, 0.5, 0.5) > 0.9 && there(&m, &i, 0.02, 0.5) < 0.1 && there(&m, &i, 0.2, 0.8) < 0.1);
    }

    #[test]
    fn drawings_are_kept_whole() {
        // three coloured sides (CMake), a screen (a blank panel), a bare shape
        let sides = icon(|x, y| (y > 0.05 && (x - 0.5).abs() < y * 0.5).then_some(if y > 0.75 { [0.1, 0.6, 0.2] } else if x < 0.5 { [0.1, 0.2, 0.8] } else { [0.8, 0.1, 0.1] }));
        let screen = icon(|x, y| Some(if within(x, y, 0.15, 0.15, 0.85, 0.85) { [0.85, 0.83, 0.75] } else { [0.35, 0.3, 0.2] }));
        let bare = icon(|x, y| ((0.25..0.45).contains(&(x - 0.5).hypot(y - 0.5))).then_some(BLUE));
        for i in [&sides, &screen, &bare] {
            assert!(!separate(i).plated);
        }
        // the sides stay apart by hue; one tone is strong all over, light or dark
        let m = separate(&sides);
        let t = |c| m.look(0.5, 0.5, c).1;
        assert!((t([0.1, 0.2, 0.8]) - t([0.8, 0.1, 0.1])).abs() > 0.2);
        let m = separate(&bare);
        for light in [false, true] {
            assert!(m.ink(m.look(0.5, 0.1, BLUE).1, light) > 0.95);
        }
    }

    #[test]
    fn nothing_or_noise_never_breaks_it() {
        separate(&icon(|_, _| None));
        separate(&icon(|x, y| (x == 0.0 && y == 0.0).then_some(WHITE)));
        separate(&icon(|x, y| Some([(x * 977.0).fract(), (y * 613.0).fract(), ((x + y) * 401.0).fract()])));
    }
}
