//! Tiling.qml: Tahoe-style tiling. A window goes to a half, quarter or third
//! of the screen, fills or centres, several arrange side by side, and Restore
//! returns it to its size before the first snap. Snapped windows float.
//! Picture in Picture for any window. The snap on a drag's drop (the glass
//! plugin's tessera-drag event) and the decorations' tile grid
//! (`tiling.snap [layout, address]`) come here; `qs ipc call tiling …`.
//!
//! (24 Dec) A snapped window follows its display: undocked, on another
//! display, or with another scale or gaps it takes the same half again, unless
//! you moved or resized it since. Where windows were before, and which are in
//! Picture in Picture, outlast a restart of the shell (state.json `tilingKept`,
//! for the same Hyprland: its window addresses mean nothing to another).

use super::hx::{self, Fresh};
use super::Io;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use tessera_core::host::Host;
use tessera_core::services::clients::Client;

/// [x, y, w, h] as fractions of the usable area
pub fn layout(name: &str) -> Option<[f64; 4]> {
    Some(match name {
        "left" => [0.0, 0.0, 0.5, 1.0],
        "right" => [0.5, 0.0, 0.5, 1.0],
        "top" => [0.0, 0.0, 1.0, 0.5],
        "bottom" => [0.0, 0.5, 1.0, 0.5],
        "topLeft" => [0.0, 0.0, 0.5, 0.5],
        "topRight" => [0.5, 0.0, 0.5, 0.5],
        "bottomLeft" => [0.0, 0.5, 0.5, 0.5],
        "bottomRight" => [0.5, 0.5, 0.5, 0.5],
        "leftThird" => [0.0, 0.0, 1.0 / 3.0, 1.0],
        "centerThird" => [1.0 / 3.0, 0.0, 1.0 / 3.0, 1.0],
        "rightThird" => [2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0],
        "leftTwoThirds" => [0.0, 0.0, 2.0 / 3.0, 1.0],
        "rightTwoThirds" => [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0],
        "fill" => [0.0, 0.0, 1.0, 1.0],
        "center" => [0.15, 0.1, 0.7, 0.8],
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct R {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Settings → Windows & Spaces → Gaps: (between, at the screen's edges)
pub fn gaps(cfg: &Value) -> (f64, f64) {
    match cfg["appearance"]["gaps"].as_str().unwrap_or("compact") {
        "none" => (0.0, 0.0),
        "comfortable" => (5.0, 10.0),
        _ => (3.0, 4.0),
    }
}

/// Usable area of a monitor (raw `j/monitors`) in global coordinates
pub fn area(mon: Option<&Value>, gap_out: f64) -> Area {
    let m = mon.cloned().unwrap_or(Value::Null);
    let r: Vec<f64> = m["reserved"].as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect()).unwrap_or_default();
    let r = |i: usize| r.get(i).copied().unwrap_or(0.0);
    let x = m["x"].as_f64().unwrap_or(0.0) + r(0);
    let y = m["y"].as_f64().unwrap_or(0.0) + r(1);
    let (mw, mh) = if m.is_null() { (1920.0, 1080.0) } else { tessera_core::services::clients::logical_of(&m) };
    let w = mw - r(0) - r(2);
    let h = mh - r(1) - r(3);
    Area { x: x + gap_out, y: y + gap_out, w: w - 2.0 * gap_out, h: h - 2.0 * gap_out }
}

/// Rect for a layout; edges shared with another tile get half the inner gap
pub fn rect(name: &str, a: Area, gap_in: f64) -> Option<R> {
    let f = layout(name)?;
    if name == "center" {
        return Some(rect_of(f, a, 0.0));
    }
    Some(rect_of(f, a, gap_in))
}

/// Rect for fractions [x, y, w, h] of the area; edges shared with another
/// tile (not at the area's edge) get half the inner gap (layouts.rs' plans too)
pub fn rect_of(f: [f64; 4], a: Area, gap_in: f64) -> R {
    let l = if f[0] > 0.001 { gap_in } else { 0.0 };
    let t = if f[1] > 0.001 { gap_in } else { 0.0 };
    let r = if f[0] + f[2] < 0.999 { gap_in } else { 0.0 };
    let b = if f[1] + f[3] < 0.999 { gap_in } else { 0.0 };
    R { x: (a.x + a.w * f[0] + l).round() as i64, y: (a.y + a.h * f[1] + t).round() as i64, w: (a.w * f[2] - l - r).round() as i64, h: (a.h * f[3] - t - b).round() as i64 }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Prev {
    floating: bool,
    at: (i32, i32),
    size: (i32, i32),
}

/// How a window was put where it is, to put it there again on another area
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Fit {
    /// a layout by name (`layout`)
    Layout(String),
    Pip,
    /// a place worked out elsewhere (layouts.rs): left as it is
    Free,
}

/// A window this put in place
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Kept {
    fit: Fit,
    want: R,
    /// where it really came to be (an app may refuse a size); None until looked
    got: Option<R>,
    /// its display's top left then: Hyprland carries a floating window along
    /// to another display by the difference
    origin: (i64, i64),
}

fn rect_now(c: &Client) -> R {
    R { x: c.at.0 as i64, y: c.at.1 as i64, w: c.size.0 as i64, h: c.size.1 as i64 }
}
fn origin_of(mon: Option<&Value>) -> (i64, i64) {
    mon.map(|m| (m["x"].as_i64().unwrap_or(0), m["y"].as_i64().unwrap_or(0))).unwrap_or_default()
}
fn near(a: (i64, i64), b: (i64, i64)) -> bool {
    (a.0 - b.0).abs() <= 2 && (a.1 - b.1).abs() <= 2
}

impl Kept {
    /// Still where it was put: neither moved nor resized by hand since
    /// (`origin`: its display's top left now)
    fn holds(&self, c: &Client, origin: (i64, i64)) -> bool {
        if c.fullscreen > 0 {
            return true; // (over it: it goes back there)
        }
        let Some(g) = self.got else { return c.floating };
        let n = rect_now(c);
        let along = (g.x - self.origin.0 + origin.0, g.y - self.origin.1 + origin.1);
        c.floating && near((n.w, n.h), (g.w, g.h)) && (near((n.x, n.y), (g.x, g.y)) || near((n.x, n.y), along))
    }
}

/// Where a fit puts this window in an area
fn fitted(fit: &Fit, a: Area, gap_in: f64, c: &Client, want: R) -> Option<R> {
    match fit {
        // (centred: it keeps its size, as when it was snapped)
        Fit::Layout(n) if n == "center" => Some(centred(a, if c.floating { (c.size.0 as i64, c.size.1 as i64) } else { ((a.w * 0.7).round() as i64, (a.h * 0.8).round() as i64) })),
        Fit::Layout(n) => rect(n, a, gap_in),
        Fit::Pip => Some(corner(a, (want.w, want.h))),
        Fit::Free => None,
    }
}
fn centred(a: Area, (w, h): (i64, i64)) -> R {
    R { x: (a.x + (a.w - w as f64) / 2.0).round() as i64, y: (a.y + (a.h - h as f64) / 2.0).round() as i64, w, h }
}
/// Picture in Picture's place: bottom right
fn corner(a: Area, (w, h): (i64, i64)) -> R {
    R { x: (a.x + a.w - w as f64 - 14.0) as i64, y: (a.y + a.h - h as f64 - 14.0) as i64, w, h }
}

/// Whether a window there would be in sight: its middle on a display
fn in_sight(p: &Prev, monitors: &[Value]) -> bool {
    let (x, y) = (p.at.0 as f64 + p.size.0 as f64 / 2.0, p.at.1 as f64 + p.size.1 as f64 / 2.0);
    monitors.iter().any(|m| {
        let a = area(Some(m), 0.0);
        x >= a.x && x <= a.x + a.w && y >= a.y && y <= a.y + a.h
    })
}

/// state.json's key for what's kept
const SAVED: &str = "tilingKept";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// HYPRLAND_INSTANCE_SIGNATURE
    hypr: String,
    previous: HashMap<String, Prev>,
    kept: HashMap<String, Kept>,
    pipped: HashSet<String>,
}

fn instance() -> String {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default()
}

#[derive(Default)]
pub struct Tiling {
    previous: HashMap<String, Prev>,
    kept: HashMap<String, Kept>,
    pipped: HashSet<String>,
    /// the gaps the windows were fitted with
    gaps: Option<(f64, f64)>,
    /// changed since it was last written
    dirty: bool,
}

pub(super) fn monitor_of<'a>(f: &'a Fresh, c: &Client) -> Option<&'a Value> {
    f.monitors.iter().find(|m| m["id"].as_i64() == Some(c.monitor as i64)).or_else(|| f.focused_monitor())
}

/// Where a floating window goes back to: its old place while a connected
/// display shows it, else the middle of the display it's on (24 Dec: Return
/// to previous size put it where an unplugged monitor had been, off screen).
/// (x, y, w, h)
fn back_to(at: (i32, i32), size: (i32, i32), monitors: &[Value], here: Area) -> R {
    let (cx, cy) = (at.0 as f64 + size.0 as f64 / 2.0, at.1 as f64 + size.1 as f64 / 2.0);
    let shows = |m: &Value| {
        let (x, y) = (m["x"].as_f64().unwrap_or(0.0), m["y"].as_f64().unwrap_or(0.0));
        let (w, h) = tessera_core::services::clients::logical_of(m);
        cx >= x && cx < x + w && cy >= y && cy < y + h
    };
    if monitors.iter().any(shows) {
        return R { x: at.0 as i64, y: at.1 as i64, w: size.0 as i64, h: size.1 as i64 };
    }
    let (w, h) = ((size.0 as f64).min(here.w), (size.1 as f64).min(here.h));
    R { x: (here.x + (here.w - w) / 2.0).round() as i64, y: (here.y + (here.h - h) / 2.0).round() as i64, w: w.round() as i64, h: h.round() as i64 }
}

impl Tiling {
    /// Float a window into a rect (its size and place before kept for Restore)
    pub(super) fn place(&mut self, c: &Client, r: R) {
        self.put(c, r, Fit::Free, (0, 0));
    }

    /// Kept for Restore: where it was before the first snap, or where you
    /// put it since (24 Dec: dragged away and snapped again, Restore went
    /// back to the place from before the first)
    fn note(&mut self, c: &Client, origin: (i64, i64)) {
        let k = hx::key(&c.address);
        if !self.kept.get(&k).is_some_and(|s| s.holds(c, origin)) {
            self.previous.insert(k, Prev { floating: c.floating, at: c.at, size: c.size });
        }
    }

    fn put(&mut self, c: &Client, r: R, fit: Fit, origin: (i64, i64)) {
        self.note(c, origin);
        self.dirty = true;
        self.kept.insert(hx::key(&c.address), Kept { fit, want: r, got: None, origin });
        Self::move_to(c, r);
    }

    fn move_to(c: &Client, r: R) {
        if c.fullscreen > 0 {
            hx::window_action(&c.address, "fullscreen", &[("mode", hx::q("maximized")), ("action", hx::q("unset"))]);
        }
        if !c.floating {
            hx::window_action(&c.address, "float", &[("action", hx::q("enable"))]);
        }
        // resize keeps the centre, so move afterwards
        hx::window_action(&c.address, "resize", &[("x", r.w.to_string()), ("y", r.h.to_string())]);
        hx::window_action(&c.address, "move", &[("x", r.x.to_string()), ("y", r.y.to_string())]);
    }

    fn snap_one(&mut self, f: &Fresh, g: (f64, f64), name: &str, c: &Client) {
        if layout(name).is_none() {
            return;
        }
        let mon = monitor_of(f, c);
        let fit = Fit::Layout(name.to_string());
        if let Some(r) = fitted(&fit, area(mon, g.1), g.0, c, rect_now(c)) {
            self.put(c, r, fit, origin_of(mon));
        }
    }

    /// Something the snapped windows' places depend on changed: look soon
    /// (once it has settled: displays, spaces and the bars come one by one)
    pub fn refit_soon(&self, io: &mut Io) {
        if self.kept.values().any(|k| k.fit != Fit::Free) {
            io.arm("tiling.refit", 700);
        }
    }

    pub fn tick_refit(&mut self, io: &mut Io) {
        io.fetch_then(|wm, h, _io, f| {
            let g = gaps(h.cfg());
            wm.tiling.gaps = Some(g);
            for (c, r) in wm.tiling.refits(&f, g) {
                Self::move_to(&c, r);
            }
        });
    }

    /// The windows to fit again, and where: still as they were put, in sight,
    /// and their place is another one now
    fn refits(&mut self, f: &Fresh, g: (f64, f64)) -> Vec<(Client, R)> {
        let mut out = Vec::new();
        if f.monitors.is_empty() {
            return out;
        }
        for c in f.clients.iter().filter(|c| c.floating && c.fullscreen == 0 && !c.workspace.name.starts_with("special:")) {
            let mon = monitor_of(f, c);
            let origin = origin_of(mon);
            let Some(k) = self.kept.get_mut(&hx::key(&c.address)) else { continue };
            if !k.holds(c, origin) {
                continue;
            }
            let Some(r) = fitted(&k.fit, area(mon, g.1), g.0, c, k.want) else { continue };
            let n = rect_now(c);
            // (in place already: also when the app didn't take the size)
            let there = r == k.want && k.got.is_some_and(|w| near((w.x, w.y), (n.x, n.y)));
            if there {
                k.origin = origin;
                continue;
            }
            self.dirty = true;
            *k = Kept { fit: k.fit.clone(), want: r, got: None, origin };
            out.push((c.clone(), r));
        }
        out
    }

    /// Windows were placed or restored (Wm, after each answer): that is kept,
    /// and a look follows at where they came to be
    pub fn placed(&mut self, io: &mut Io) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        self.save();
        if self.kept.values().any(|k| k.got.is_none()) {
            io.arm("tiling.settle", 500);
        }
    }

    pub fn tick_settle(&mut self, io: &mut Io) {
        io.fetch_then(|wm, _h, _io, f| {
            wm.tiling.settle(&f);
            wm.tiling.save();
        });
    }

    fn settle(&mut self, f: &Fresh) {
        for c in &f.clients {
            if let Some(k) = self.kept.get_mut(&hx::key(&c.address)).filter(|k| k.got.is_none()) {
                k.got = Some(rect_now(c));
            }
        }
    }

    fn save(&self) {
        let v = if self.kept.is_empty() && self.previous.is_empty() && self.pipped.is_empty() {
            Value::Null
        } else {
            serde_json::to_value(Saved { hypr: instance(), previous: self.previous.clone(), kept: self.kept.clone(), pipped: self.pipped.clone() }).unwrap_or(Value::Null)
        };
        hx::state_set(SAVED, v);
    }

    /// The shell starts: what the last run kept, for this same Hyprland
    pub fn begin(&mut self, h: &Host, io: &mut Io) {
        self.gaps = Some(gaps(h.cfg()));
        self.take(hx::state_get(SAVED), &instance());
        if self.kept.is_empty() && self.previous.is_empty() && self.pipped.is_empty() {
            return;
        }
        // (windows closed, or a display gone, while no shell was there)
        io.fetch_then(|wm, _h, io, f| {
            if !f.clients.is_empty() {
                wm.tiling.forget_gone(&f);
                wm.tiling.save();
                wm.tiling.refit_soon(io);
            }
        });
    }

    fn take(&mut self, saved: Value, hypr: &str) {
        if let Ok(s) = serde_json::from_value::<Saved>(saved) {
            if !hypr.is_empty() && s.hypr == hypr {
                (self.previous, self.kept, self.pipped) = (s.previous, s.kept, s.pipped);
            }
        }
    }

    fn forget_gone(&mut self, f: &Fresh) {
        let there: HashSet<String> = f.clients.iter().map(|c| hx::key(&c.address)).collect();
        self.previous.retain(|k, _| there.contains(k));
        self.kept.retain(|k, _| there.contains(k));
        self.pipped.retain(|k| there.contains(k));
    }

    pub fn config_changed(&mut self, h: &Host, io: &mut Io) {
        let g = gaps(h.cfg());
        if self.gaps.replace(g).is_some_and(|old| old != g) {
            self.refit_soon(io);
        }
    }

    /// Snap a window (the focused one when no address is given)
    pub fn snap(&mut self, io: &mut Io, name: &str, address: Option<String>) {
        if layout(name).is_none() {
            return;
        }
        let name = name.to_string();
        io.fetch_then(move |wm, h, _io, f| {
            let g = gaps(h.cfg());
            let target = address.unwrap_or_else(|| f.active.clone());
            if let Some(c) = f.client(&target).cloned() {
                wm.tiling.snap_one(&f, g, &name, &c);
            }
        });
    }

    /// Picture in Picture: small, bottom-right, on every space; again to put it back
    pub fn pip(&mut self, io: &mut Io) {
        io.fetch_then(move |wm, h, _io, f| {
            let g = gaps(h.cfg());
            let Some(c) = f.client(&f.active).cloned() else { return };
            let k = hx::key(&c.address);
            if wm.tiling.pipped.remove(&k) {
                hx::window_action(&c.address, "pin", &[("action", hx::q("disable"))]);
                wm.tiling.restore_one(&f, &c);
                return;
            }
            let mon = monitor_of(&f, &c);
            let w = 480.0;
            let ratio = (c.size.1.max(0) as f64 / (c.size.0.max(1) as f64)).clamp(0.3, 1.6);
            let hh = (w * ratio).round();
            wm.tiling.put(&c, corner(area(mon, g.1), (w as i64, hh as i64)), Fit::Pip, origin_of(mon));
            hx::window_action(&c.address, "pin", &[("action", hx::q("enable"))]);
            wm.tiling.pipped.insert(k);
        });
    }

    fn restore_one(&mut self, f: &Fresh, c: &Client) {
        self.kept.remove(&hx::key(&c.address));
        self.dirty = true;
        let Some(p) = self.previous.remove(&hx::key(&c.address)) else { return };
        if !p.floating {
            hx::window_action(&c.address, "float", &[("action", hx::q("disable"))]);
        } else if !in_sight(&p, &f.monitors) {
            // (the display it was on is gone: its size, in the middle of this one)
            let a = area(monitor_of(f, c), 0.0);
            Self::move_to(c, centred(a, ((p.size.0 as i64).min(a.w as i64), (p.size.1 as i64).min(a.h as i64))));
        } else {
            let r = back_to(p.at, p.size, &f.monitors, area(monitor_of(f, c), 0.0));
            hx::window_action(&c.address, "resize", &[("x", r.w.to_string()), ("y", r.h.to_string())]);
            hx::window_action(&c.address, "move", &[("x", r.x.to_string()), ("y", r.y.to_string())]);
        }
    }

    /// Back to the size and place before the first snap (or tiled again)
    pub fn restore(&mut self, io: &mut Io) {
        io.fetch_then(|wm, _h, _io, f| {
            if let Some(c) = f.client(&f.active).cloned() {
                wm.tiling.restore_one(&f, &c);
            }
        });
    }

    /// Arrange the most recent windows: leftRight | topBottom | quarters
    pub fn arrange(&mut self, io: &mut Io, kind: &str) {
        let plan: &[&str] = match kind {
            "leftRight" => &["left", "right"],
            "topBottom" => &["top", "bottom"],
            "quarters" => &["topLeft", "topRight", "bottomLeft", "bottomRight"],
            _ => return,
        };
        io.fetch_then(move |wm, h, _io, f| {
            let g = gaps(h.cfg());
            let ws = f.client(&f.active).map(|c| c.workspace.id).unwrap_or_else(|| f.focused_ws());
            let mut list: Vec<&Client> = f.clients.iter().filter(|c| c.workspace.id == ws && !c.hidden).collect();
            let active = hx::key(&f.active);
            list.sort_by_key(|c| if hx::key(&c.address) == active { -1 } else { c.focus_history_id as i64 });
            let wins: Vec<Client> = list.into_iter().take(plan.len()).cloned().collect();
            for (i, c) in wins.iter().enumerate() {
                wm.tiling.snap_one(&f, g, plan[i], c);
            }
        });
    }

    /// Hyprland's events: a closed window's kept sizes go; a drop on a zone tiles
    pub fn event(&mut self, io: &mut Io, name: &str, data: &str) {
        if name == "closewindow" {
            let k = hx::key(data);
            let known = self.previous.remove(&k).is_some() | self.kept.remove(&k).is_some() | self.pipped.remove(&k);
            if known {
                self.save();
            }
            return;
        }
        // Another display, scale or space, or a bar of ours that takes room
        // came or went: the snapped windows take their place again
        let bar = matches!(name, "openlayer" | "closelayer") && (data.starts_with("tessera:menubar") || data.starts_with("tessera:dock"));
        if bar || matches!(name, "monitoraddedv2" | "monitorremovedv2" | "moveworkspacev2" | "movewindowv2" | "configreloaded") {
            self.refit_soon(io);
        }
        if name != "tessera-drag" {
            return;
        }
        let p: Vec<&str> = data.split(',').collect();
        if p.len() >= 4 && p[0] == "drop" && p[2] != "none" && layout(p[2]).is_some() {
            self.snap(io, p[2], Some(p[3].to_string()));
        }
    }

    pub fn ipc(&mut self, io: &mut Io, func: &str, args: &[String]) -> Option<String> {
        match func {
            "snap" => self.snap(io, args.first().map(String::as_str).unwrap_or(""), None),
            "arrange" => self.arrange(io, args.first().map(String::as_str).unwrap_or("")),
            "restore" => self.restore(io),
            "pip" => self.pip(io),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(at: (i32, i32), size: (i32, i32)) -> Client {
        Client { address: "0xa".into(), at, size, floating: true, monitor: 0, ..Default::default() }
    }
    fn at(c: &Client, r: R) -> Client {
        Client { at: (r.x as i32, r.y as i32), size: (r.w as i32, r.h as i32), ..c.clone() }
    }
    fn screen(id: i64, x: i64, w: i64, h: i64, scale: f64) -> Value {
        serde_json::json!({"id": id, "x": x, "y": 0, "width": w, "height": h, "scale": scale, "reserved": [0, 0, 0, 0], "focused": true})
    }
    fn seen(c: &Client, m: Value) -> Fresh {
        Fresh { clients: vec![c.clone()], monitors: vec![m], ..Default::default() }
    }
    /// A window snapped to the left half of a 2560x1440 display at x 1920
    fn snapped() -> (Tiling, Client, R) {
        let c = Client { monitor: 1, ..win((2100, 200), (800, 600)) };
        let m = screen(1, 1920, 2560, 1440, 1.0);
        let r = rect("left", area(Some(&m), 4.0), 3.0).unwrap();
        let mut t = Tiling::default();
        t.note(&c, (1920, 0));
        t.kept.insert("a".into(), Kept { fit: Fit::Layout("left".into()), want: r, got: None, origin: (1920, 0) });
        let c = at(&c, r);
        t.settle(&seen(&c, m));
        (t, c, r)
    }

    #[test]
    fn a_snapped_window_takes_its_half_of_the_display_it_comes_to() {
        let (mut t, c, r) = snapped();
        // nothing changed: nothing moves
        assert!(t.refits(&seen(&c, screen(1, 1920, 2560, 1440, 1.0)), (3.0, 4.0)).is_empty());
        // undocked: Hyprland carries it to the laptop's display, same size
        let c = Client { monitor: 0, at: (c.at.0 - 1920, c.at.1), ..c };
        let laptop = screen(0, 0, 1920, 1200, 1.0);
        let out = t.refits(&seen(&c, laptop.clone()), (3.0, 4.0));
        let want = rect("left", area(Some(&laptop), 4.0), 3.0).unwrap();
        assert_eq!(out.iter().map(|x| x.1).collect::<Vec<_>>(), vec![want]);
        assert_ne!(want, r);
        // there now; a scale change fits it again, and other gaps too
        let c = at(&c, want);
        t.settle(&seen(&c, laptop));
        let scaled = screen(0, 0, 1920, 1200, 1.5);
        assert_eq!(t.refits(&seen(&c, scaled.clone()), (3.0, 4.0))[0].1, rect("left", area(Some(&scaled), 4.0), 3.0).unwrap());
    }

    #[test]
    fn a_window_you_moved_or_resized_since_is_left_alone() {
        let laptop = || screen(0, 0, 1920, 1200, 1.0);
        let (mut t, c, _) = snapped();
        let moved = Client { at: (c.at.0 + 90, c.at.1 + 60), ..c.clone() };
        assert!(t.refits(&seen(&moved, laptop()), (3.0, 4.0)).is_empty());
        let resized = Client { size: (c.size.0 - 200, c.size.1), ..c.clone() };
        assert!(t.refits(&seen(&resized, laptop()), (3.0, 4.0)).is_empty());
        let tiled = Client { floating: false, ..c.clone() };
        assert!(t.refits(&seen(&tiled, laptop()), (3.0, 4.0)).is_empty());
        // minimized: when it comes back
        let mut away = c;
        away.workspace.name = "special:minimized".into();
        assert!(t.refits(&seen(&away, laptop()), (3.0, 4.0)).is_empty());
    }

    #[test]
    fn restore_goes_back_to_where_you_put_it_last() {
        let (mut t, c, _) = snapped();
        // snapped again from the half: still the place from before the first
        t.note(&c, (1920, 0));
        assert_eq!(t.previous["a"].at, (2100, 200));
        // dragged away, then snapped: that place
        t.note(&Client { at: (3000, 300), ..c }, (1920, 0));
        assert_eq!(t.previous["a"].at, (3000, 300));
    }

    #[test]
    fn a_place_on_a_display_that_is_gone_is_out_of_sight() {
        let p = Prev { floating: true, at: (2100, 200), size: (800, 600) };
        assert!(in_sight(&p, &[screen(0, 0, 1920, 1200, 1.0), screen(1, 1920, 2560, 1440, 1.0)]));
        assert!(!in_sight(&p, &[screen(0, 0, 1920, 1200, 1.0)]));
    }

    #[test]
    fn what_is_kept_outlasts_the_shell_but_not_hyprland() {
        let (mut t, _, _) = snapped();
        t.pipped.insert("b".into());
        let v = serde_json::to_value(Saved { hypr: "h1".into(), previous: t.previous.clone(), kept: t.kept.clone(), pipped: t.pipped.clone() }).unwrap();
        let mut n = Tiling::default();
        n.take(v.clone(), "h1");
        assert_eq!((&n.previous, &n.kept, &n.pipped), (&t.previous, &t.kept, &t.pipped));
        // the window closed meanwhile goes
        n.forget_gone(&seen(&win((0, 0), (10, 10)), screen(0, 0, 1920, 1200, 1.0)));
        assert!(n.kept.contains_key("a") && n.pipped.is_empty());
        let mut other = Tiling::default();
        other.take(v, "h2");
        other.take(Value::Null, "h2");
        assert!(other.kept.is_empty() && other.previous.is_empty());
    }

    #[test]
    fn halves_share_the_inner_gap() {
        let a = Area { x: 4.0, y: 4.0, w: 1000.0, h: 600.0 };
        let l = rect("left", a, 3.0).unwrap();
        let r = rect("right", a, 3.0).unwrap();
        assert_eq!((l.x, l.w), (4, 497));
        assert_eq!((r.x, r.w), (507, 497));
        let c = rect("center", a, 3.0).unwrap();
        assert_eq!((c.x, c.w), (154, 700));
        assert!(rect("nope", a, 3.0).is_none());
    }

    #[test]
    fn a_window_comes_back_on_a_display_that_is_there() {
        let lap = serde_json::json!({"x": 0, "y": 0, "width": 2000, "height": 1000, "scale": 1.0});
        let ext = serde_json::json!({"x": 2000, "y": 0, "width": 2560, "height": 1440, "scale": 1.0});
        let here = area(Some(&lap), 0.0);
        let r = |x, y, w, h| R { x, y, w, h };
        // it was on the monitor: there while it's connected, else on the laptop
        assert_eq!(back_to((2500, 100), (800, 600), &[lap.clone(), ext], here), r(2500, 100, 800, 600));
        assert_eq!(back_to((2500, 100), (800, 600), &[lap.clone()], here), r(600, 200, 800, 600));
        // larger than the laptop: made to fit
        assert_eq!(back_to((2100, 0), (2400, 1400), &[lap], here), r(0, 0, 2000, 1000));
    }

    #[test]
    fn the_area_leaves_the_reserved_edge_and_the_gap() {
        let m = serde_json::json!({"x": 0, "y": 0, "width": 2000, "height": 1000, "scale": 2.0, "reserved": [0, 30, 0, 0]});
        let a = area(Some(&m), 4.0);
        assert_eq!((a.x, a.y, a.w, a.h), (4.0, 34.0, 992.0, 462.0));
    }
}
