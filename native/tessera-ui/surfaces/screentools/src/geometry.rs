//! The region selector's and the toolbar's pure parts (compare
//! shell/common/ScreenGeometry.js, RegionSelector.qml and ScreenToolbar.qml).

use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

/// Clipped to a `width` × `height` screen (windows partly off it included)
pub fn clip(r: Rect, width: f32, height: f32) -> Rect {
    if ![r.x, r.y, r.w, r.h, width, height].iter().all(|v| v.is_finite()) || width <= 0.0 || height <= 0.0 {
        return Rect::default();
    }
    let left = r.x.min(width).max(0.0);
    let top = r.y.min(height).max(0.0);
    let right = (r.x + r.w.max(0.0)).min(width).max(left);
    let bottom = (r.y + r.h.max(0.0)).min(height).max(top);
    Rect::new(left, top, right - left, bottom - top)
}

/// Whole pixels, for grim and the recorders
pub fn integer_clip(r: Rect, width: f32, height: f32) -> Rect {
    let c = clip(r, width, height);
    let (left, top) = (c.x.floor(), c.y.floor());
    let right = width.floor().min((c.x + c.w).ceil());
    let bottom = height.floor().min((c.y + c.h).ceil());
    Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    /// too small to be anything (a click)
    None,
    /// a roughly straight drag: its ends are opposite corners
    Box,
    /// anything else drawn round something: its bounding box counts
    Circle,
}

pub fn extent(points: &[(f32, f32)]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &(x, y) in points {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// Circle to search: what a drawn stroke is (ScreenGeometry.strokeKind)
pub fn stroke_kind(points: &[(f32, f32)]) -> Stroke {
    if points.len() < 2 {
        return Stroke::None;
    }
    let e = extent(points);
    if e.w.max(e.h) < 8.0 {
        return Stroke::None;
    }
    let (a, b) = (points[0], points[points.len() - 1]);
    let chord = (b.0 - a.0).hypot(b.1 - a.1);
    if chord < 24.0 {
        return Stroke::Circle; // (it ends near where it began)
    }
    let mut length = 0.0f32;
    let mut stray = 0.0f32;
    for (i, p) in points.iter().enumerate() {
        if i > 0 {
            length += (p.0 - points[i - 1].0).hypot(p.1 - points[i - 1].1);
        }
        stray = stray.max(((b.0 - a.0) * (a.1 - p.1) - (a.0 - p.0) * (b.1 - a.1)).abs() / chord);
    }
    if length <= 1.2 * chord + 16.0 && stray <= 12f32.max(0.12 * chord) {
        Stroke::Box
    } else {
        Stroke::Circle
    }
}

/// The area a stroke selects, clipped: a box from end to end, or a shape's
/// bounding box padded by `pad`
pub fn stroke_box(points: &[(f32, f32)], pad: f32, width: f32, height: f32) -> Rect {
    let kind = stroke_kind(points);
    if kind == Stroke::None {
        return Rect::default();
    }
    let e = if kind == Stroke::Box { extent(&[points[0], points[points.len() - 1]]) } else { extent(points) };
    let p = if kind == Stroke::Box { 0.0 } else { pad };
    clip(Rect::new(e.x - p, e.y - p, e.w + 2.0 * p, e.h + 2.0 * p), width, height)
}

/// The box between two corners
pub fn box_between(a: (f32, f32), b: (f32, f32)) -> Rect {
    Rect::new(a.0.min(b.0), a.1.min(b.1), (b.0 - a.0).abs(), (b.1 - a.1).abs())
}

/// The windows on a monitor's showing workspace, in its own coordinates
/// (Hyprland's `j/monitors` and `j/clients`), front first
pub fn windows_on(monitors: &Value, clients: &Value, monitor: &str) -> Vec<Rect> {
    let Some(m) = monitors.as_array().and_then(|a| a.iter().find(|m| m["name"].as_str() == Some(monitor))) else { return Vec::new() };
    let (mx, my) = (m["x"].as_f64().unwrap_or(0.0) as f32, m["y"].as_f64().unwrap_or(0.0) as f32);
    let ws = m["activeWorkspace"]["id"].as_i64();
    // (a special workspace (scratchpad) shown over it: id 0 when none)
    let special = m["specialWorkspace"]["id"].as_i64().filter(|&id| id != 0);
    let mon_id = m["id"].as_i64();
    let mut list: Vec<((u8, u8, i64), Rect)> = clients
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|c| c["mapped"].as_bool() != Some(false) && c["hidden"].as_bool() != Some(true))
                .filter_map(|c| {
                    let on = c["workspace"]["id"].as_i64();
                    let pinned = c["pinned"].as_bool() == Some(true) && mon_id.is_some() && c["monitor"].as_i64() == mon_id;
                    // (the special workspace's windows are over the others)
                    let layer = if special.is_some() && on == special {
                        0
                    } else if (ws.is_some() && on == ws) || pinned {
                        1
                    } else {
                        return None;
                    };
                    let at = c["at"].as_array()?;
                    let size = c["size"].as_array()?;
                    let f = |v: &Value| v.as_f64().unwrap_or(0.0) as f32;
                    let floating = c["floating"].as_bool() == Some(true) || pinned;
                    Some(((layer, u8::from(!floating), c["focusHistoryID"].as_i64().unwrap_or(i64::MAX)), Rect::new(f(&at[0]) - mx, f(&at[1]) - my, f(&size[0]), f(&size[1]))))
                })
                .collect()
        })
        .unwrap_or_default();
    // (on top first where windows overlap: the special workspace's, then
    // floating over tiled, then the most recently focused)
    list.sort_by_key(|(k, _)| *k);
    list.into_iter().map(|(_, r)| r).collect()
}

/// What the selection is for, in the hint (RegionSelector's `verb`)
pub fn verb(mode: &str) -> &'static str {
    match mode {
        "screenshot" => "capture",
        "ocr" => "copy text",
        "translate" => "translate",
        "record" | "record-window" => "record",
        _ => "",
    }
}

/// The bar at the bottom of every capture overlay (the area selector's,
/// Circle to Search's): what the screen can be captured for, (its mode, icon
/// and name). Each shortcut opens with its own picked (25 Dec)
pub const MODES: [(&str, &str, &str); 6] = [
    ("screenshot", "camera", "Screenshot"),
    ("record", "record", "Record"),
    ("ocr", "text-t", "Copy text"),
    ("translate", "translate", "Translate"),
    // (Ask AI, Circle to Search and Lens are one: something is circled, then
    // it's asked about or searched for; circles() says which shortcut opened it)
    ("circle", "sparkle", "Ask or search"),
    ("color", "eyedropper", "Colour"),
];

/// The modes that are Circle to Search's window: "ask" and "lens" are its
/// other shortcuts (Lens searches the web as soon as something is circled)
pub fn circles(mode: &str) -> bool {
    matches!(mode, "circle" | "ask" | "lens")
}

/// The mode's place in the bar (-1: none)
pub fn mode_index(mode: &str) -> i32 {
    let mode = match mode {
        "record-window" => "record",
        m if circles(m) => "circle",
        m => m,
    };
    MODES.iter().position(|m| m.0 == mode).map_or(-1, |i| i as i32)
}

/// The mode `by` places along from this one, round the ends (Tab, the arrows)
pub fn mode_step(mode: &str, by: i32) -> &'static str {
    let n = MODES.len() as i32;
    MODES[(mode_index(mode).max(0) + by).rem_euclid(n) as usize].0
}

pub fn hint(mode: &str) -> String {
    match mode {
        "color" => "Click a colour to copy it. Esc to cancel.".into(),
        "record-window" => "Click a window to record it. Esc to cancel.".into(),
        "circle" => "Circle anything, or click a window, to ask about it or search for it. Esc to cancel.".into(),
        "ask" => "Circle anything, or click a window, to ask AI about it. Esc to cancel.".into(),
        "lens" => "Circle anything, or click a window, to search the web for it. Esc to cancel.".into(),
        m => format!("Drag to select an area to {}, or click a window. Esc to cancel.", verb(m)),
    }
}

// ── The toolbar (ScreenToolbar.qml's tools) ────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// a separator
    Sep,
    /// Options, the menu above the bar
    Options,
    /// a screenshot of the whole screen
    Shot,
    /// pick a region for this ("screenshot", "ocr", "translate", "ask")
    Select(&'static str),
    /// record this area now ("screen", "window", "region"), or stop
    Record(&'static str),
    /// recording only: choose the area, Record starts it
    Area(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub icon: &'static str,
    pub label: &'static str,
    pub act: Act,
}

pub fn tools(record_only: bool, recording: bool) -> Vec<Tool> {
    let t = |icon, label, act| Tool { icon, label, act };
    let sep = || Tool { icon: "", label: "", act: Act::Sep };
    if record_only {
        return vec![t("monitor", "Entire screen", Act::Area("screen")), t("app-window", "Window", Act::Area("window")), t("selection", "Selected region", Act::Area("region")), sep(), t("", "Options", Act::Options)];
    }
    let mut v = vec![
        t("monitor", "Capture screen", Act::Shot),
        t("selection", "Capture selection", Act::Select("screenshot")),
        sep(),
        t("text-t", "Copy text", Act::Select("ocr")),
        t("translate", "Translate", Act::Select("translate")),
        t("sparkle", "Ask AI", Act::Select("ask")),
        sep(),
        t("record", if recording { "Stop recording" } else { "Record screen" }, Act::Record("screen")),
    ];
    if !recording {
        v.push(t("app-window", "Record window", Act::Record("window")));
        v.push(t("selection-plus", "Record selection", Act::Record("region")));
    }
    v.push(sep());
    v.push(t("", "Options", Act::Options));
    v
}

/// How the bar's buttons count, for fitting it on a narrow screen (#1071):
/// labelled when it fits, icons only when not, and in two rows, broken at
/// the separator `split`, when even that is too wide. Row one is the tools
/// before `split`; row two the rest (Options is always the last).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fit {
    pub tools: i32,
    pub seps: i32,
    pub opts: i32,
    /// the separator it breaks at (-1: none)
    pub split: i32,
    /// before the break: its tools and separators
    pub tools_a: i32,
    pub seps_a: i32,
}

pub fn fit(tools: &[Tool]) -> Fit {
    let is_sep = |t: &Tool| matches!(t.act, Act::Sep);
    let buttons = |s: &[Tool]| s.iter().filter(|t| !is_sep(t)).count() as i32;
    let total = buttons(tools);
    // (the separator that halves the buttons best; the earlier on a tie)
    let split = tools
        .iter()
        .enumerate()
        .filter(|(_, t)| is_sep(t))
        .min_by_key(|(i, _)| (total - 2 * buttons(&tools[..*i])).abs())
        .map(|(i, _)| i);
    let count = |s: &[Tool], what: fn(&Act) -> bool| s.iter().filter(|t| what(&t.act)).count() as i32;
    let tool = |a: &Act| !matches!(a, Act::Sep | Act::Options);
    let sep = |a: &Act| matches!(a, Act::Sep);
    let before = split.map_or(&tools[..0], |i| &tools[..i]);
    Fit {
        tools: count(tools, tool),
        seps: count(tools, sep),
        opts: count(tools, |a| matches!(a, Act::Options)),
        split: split.map_or(-1, |i| i as i32),
        tools_a: count(before, tool),
        seps_a: count(before, sep),
    }
}

/// What the format's choice means (the note under it)
pub fn codec_note(codec: &str) -> &'static str {
    match codec {
        "h264" => "Plays everywhere",
        "hevc" => "Smaller files; some players and sites can't play it",
        _ => "Smallest files; needs a recent graphics card to record",
    }
}

/// The recording settings (Config.qml's recorder, its defaults)
#[derive(Clone, Debug, PartialEq)]
pub struct RecCfg {
    pub area: String,
    pub mic: String,
    pub system_audio: bool,
    pub cursor: bool,
    pub countdown: i64,
    pub fps: i64,
    pub codec: String,
    pub quality: String,
    pub folder: String,
}

impl RecCfg {
    pub fn from_cfg(cfg: &Value) -> Self {
        let r = &cfg["recorder"];
        let s = |k: &str, d: &str| r[k].as_str().unwrap_or(d).to_string();
        let b = |k: &str, d: bool| r[k].as_bool().unwrap_or(d);
        let i = |k: &str, d: i64| r[k].as_i64().unwrap_or(d);
        RecCfg {
            area: s("area", "screen"),
            mic: s("mic", ""),
            system_audio: b("systemAudio", true),
            cursor: b("cursor", true),
            countdown: i("countdown", 0),
            fps: i("fps", 60),
            codec: s("codec", "h264"),
            quality: s("quality", "high"),
            folder: s("folder", ""),
        }
    }
    /// One setting changed here (before the shell writes it back)
    pub fn set(&mut self, key: &str, v: &Value) {
        match key {
            "area" => self.area = v.as_str().unwrap_or("screen").into(),
            "mic" => self.mic = v.as_str().unwrap_or("").into(),
            "systemAudio" => self.system_audio = v.as_bool().unwrap_or(true),
            "cursor" => self.cursor = v.as_bool().unwrap_or(true),
            "countdown" => self.countdown = v.as_i64().unwrap_or(0),
            "fps" => self.fps = v.as_i64().unwrap_or(60),
            "codec" => self.codec = v.as_str().unwrap_or("h264").into(),
            "quality" => self.quality = v.as_str().unwrap_or("high").into(),
            "folder" => self.folder = v.as_str().unwrap_or("").into(),
            _ => {}
        }
    }
}

pub const CODECS: [&str; 3] = ["h264", "hevc", "av1"];
pub const QUALITIES: [&str; 4] = ["medium", "high", "very_high", "ultra"];
pub const COUNTDOWNS: [i64; 3] = [0, 3, 5];

/// How far the dock reaches up from the screen's bottom edge: its pill and
/// the gap under it, in each look (dock/src/layout.rs's Metrics: bar_h +
/// bottom_gap)
pub fn dock_reach(cfg: &Value, material: bool) -> f32 {
    let icon = (cfg["dock"]["iconSize"].as_f64().unwrap_or(48.0) as f32).clamp(16.0, 160.0);
    if material {
        icon.clamp(36.0, 56.0).round() + 2.0 * 8.0 + 16.0
    } else {
        let base = icon.round();
        base + 2.0 * (base * 0.26).round() + 6.0
    }
}

/// The toolbar's bottom margin: 16 px clear of the dock (it sat 3 to 6 px
/// above it and read as one crowded block), 14 from the edge without one
pub fn toolbar_bottom(cfg: &Value, material: bool) -> f32 {
    if cfg["dock"]["enabled"].as_bool().unwrap_or(true) {
        dock_reach(cfg, material) + 16.0
    } else {
        14.0
    }
}

/// "~/Videos/…" for a folder under the home folder
pub fn tilde(path: &str, home: &str) -> String {
    if !home.is_empty() && (path == home || path.starts_with(&format!("{home}/"))) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_breaks_at_its_middle_separator() {
        let f = fit(&tools(false, false));
        // 8 tools, 3 separators, Options; two rows: 5 tools | 3 tools + Options
        assert_eq!((f.tools, f.seps, f.opts), (8, 3, 1));
        assert_eq!((f.split, f.tools_a, f.seps_a), (6, 5, 1));
        // recording: Stop recording alone in its group
        let f = fit(&tools(false, true));
        assert_eq!((f.tools, f.seps, f.opts), (6, 3, 1));
        assert_eq!((f.split, f.tools_a), (2, 2));
        // recording only: the areas, then Options
        let f = fit(&tools(true, false));
        assert_eq!((f.tools, f.seps, f.opts, f.split, f.tools_a, f.seps_a), (3, 1, 1, 3, 3, 0));
        assert_eq!(fit(&[]).split, -1);
    }
    use serde_json::json;

    #[test]
    fn clipping_to_the_screen() {
        assert_eq!(clip(Rect::new(-10.0, 5.0, 30.0, 10.0), 100.0, 50.0), Rect::new(0.0, 5.0, 20.0, 10.0));
        assert_eq!(clip(Rect::new(90.0, 40.0, 30.0, 30.0), 100.0, 50.0), Rect::new(90.0, 40.0, 10.0, 10.0));
        assert_eq!(clip(Rect::new(0.0, 0.0, 10.0, 10.0), 0.0, 50.0), Rect::default());
        assert_eq!(clip(Rect::new(f32::NAN, 0.0, 10.0, 10.0), 100.0, 50.0), Rect::default());
        assert_eq!(integer_clip(Rect::new(1.4, 2.6, 10.2, 3.1), 100.0, 50.0), Rect::new(1.0, 2.0, 11.0, 4.0));
    }

    #[test]
    fn a_straight_drag_is_a_box_a_round_one_a_circle() {
        assert_eq!(stroke_kind(&[(0.0, 0.0)]), Stroke::None);
        assert_eq!(stroke_kind(&[(0.0, 0.0), (3.0, 3.0)]), Stroke::None);
        let line: Vec<(f32, f32)> = (0..=50).map(|i| (i as f32 * 4.0, i as f32 * 2.0)).collect();
        assert_eq!(stroke_kind(&line), Stroke::Box);
        assert_eq!(stroke_box(&line, 12.0, 1000.0, 1000.0), Rect::new(0.0, 0.0, 200.0, 100.0));
        let circle: Vec<(f32, f32)> = (0..=60).map(|i| {
            let t = i as f32 / 60.0 * std::f32::consts::TAU;
            (300.0 + 100.0 * t.cos(), 300.0 + 80.0 * t.sin())
        }).collect();
        assert_eq!(stroke_kind(&circle), Stroke::Circle);
        let b = stroke_box(&circle, 12.0, 1000.0, 1000.0);
        assert!((b.x - 188.0).abs() < 0.5 && (b.w - 224.0).abs() < 0.5 && (b.h - 184.0).abs() < 1.0);
        // a hook: long way round from one end to the other
        let hook = vec![(0.0, 0.0), (200.0, 0.0), (200.0, 200.0), (100.0, 100.0)];
        assert_eq!(stroke_kind(&hook), Stroke::Circle);
    }

    #[test]
    fn windows_on_the_showing_workspace() {
        let mons = json!([{"name": "DP-1", "x": 1920, "y": 0, "activeWorkspace": {"id": 2}}]);
        let clients = json!([
            {"at": [1940, 50], "size": [800, 600], "workspace": {"id": 2}, "focusHistoryID": 1},
            {"at": [2000, 100], "size": [400, 300], "workspace": {"id": 2}, "focusHistoryID": 0},
            {"at": [0, 0], "size": [100, 100], "workspace": {"id": 1}, "focusHistoryID": 2}
        ]);
        let w = windows_on(&mons, &clients, "DP-1");
        assert_eq!(w, vec![Rect::new(80.0, 100.0, 400.0, 300.0), Rect::new(20.0, 50.0, 800.0, 600.0)]);
        assert!(windows_on(&mons, &clients, "HDMI-A-1").is_empty());
    }

    #[test]
    fn special_floating_and_pinned_windows_come_first() {
        let mons = json!([{"name": "DP-1", "id": 0, "x": 0, "y": 0, "activeWorkspace": {"id": 2}, "specialWorkspace": {"id": -98}}]);
        let clients = json!([
            {"at": [0, 0], "size": [10, 10], "workspace": {"id": 2}, "focusHistoryID": 0},
            {"at": [1, 1], "size": [10, 10], "workspace": {"id": 2}, "floating": true, "focusHistoryID": 3},
            {"at": [2, 2], "size": [10, 10], "workspace": {"id": -98}, "focusHistoryID": 4},
            {"at": [3, 3], "size": [10, 10], "workspace": {"id": 5}, "pinned": true, "floating": true, "monitor": 0, "focusHistoryID": 5},
            {"at": [4, 4], "size": [10, 10], "workspace": {"id": 5}, "focusHistoryID": 1}
        ]);
        let xs: Vec<f32> = windows_on(&mons, &clients, "DP-1").iter().map(|r| r.x).collect();
        assert_eq!(xs, vec![2.0, 1.0, 3.0, 0.0]);
    }

    #[test]
    fn hints_say_what_the_drag_is_for() {
        assert_eq!(hint("ocr"), "Drag to select an area to copy text, or click a window. Esc to cancel.");
        assert_eq!(hint("record-window"), "Click a window to record it. Esc to cancel.");
        assert!(["circle", "ask", "lens"].iter().all(|m| hint(m).starts_with("Circle anything") && mode_index(m) == mode_index("circle")));
        assert!(!circles("ocr") && !circles(""));
        // every mode in the bar is one the hint knows, and the keys go round them
        for (m, _, _) in MODES {
            assert!(!hint(m).contains("to ,"), "{m}: {}", hint(m));
        }
        assert_eq!((mode_index("screenshot"), mode_index("record-window"), mode_index("")), (0, 1, -1));
        assert_eq!((mode_step("screenshot", 1), mode_step("screenshot", -1), mode_step("color", 1)), ("record", "color", "screenshot"));
    }

    #[test]
    fn the_toolbar_tools() {
        let all = tools(false, false);
        assert_eq!(all.len(), 12);
        assert_eq!(all[0].act, Act::Shot);
        assert_eq!(all.iter().filter(|t| t.act == Act::Sep).count(), 3);
        // recording: Stop, and no other ways to record
        let rec = tools(false, true);
        assert_eq!(rec.len(), 10);
        assert!(rec.iter().any(|t| t.label == "Stop recording"));
        let only = tools(true, false);
        assert_eq!(only.iter().map(|t| t.label).collect::<Vec<_>>(), vec!["Entire screen", "Window", "Selected region", "", "Options"]);
    }

    #[test]
    fn recording_settings_and_their_place() {
        let c = RecCfg::from_cfg(&json!({}));
        assert_eq!((c.area.as_str(), c.fps, c.codec.as_str(), c.system_audio), ("screen", 60, "h264", true));
        let mut c = RecCfg::from_cfg(&json!({"recorder": {"fps": 30, "mic": "default"}}));
        assert_eq!((c.fps, c.mic.as_str()), (30, "default"));
        c.set("codec", &json!("av1"));
        assert_eq!(c.codec, "av1");
        // (Glass: 48 + 2 × 12 + 6, Material: 48 + 16 + 16; then 16 clear)
        assert_eq!(toolbar_bottom(&json!({}), false), 94.0);
        assert_eq!(toolbar_bottom(&json!({}), true), 96.0);
        assert_eq!(toolbar_bottom(&json!({"dock": {"enabled": false}}), false), 14.0);
        assert_eq!(tilde("/home/a/Videos/Screen Recordings", "/home/a"), "~/Videos/Screen Recordings");
        assert_eq!(tilde("/mnt/x", "/home/a"), "/mnt/x");
    }
}
