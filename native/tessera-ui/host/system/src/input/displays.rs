//! Displays (Settings → Displays) and the display connect effect, replacing
//! shell/services/Displays.qml and shell/services/DisplayFx.qml.
//!
//! Displays: resolution, refresh rate, scale, rotation, mirroring and
//! arrangement applied live with `hyprctl eval hl.monitor(…)`; saved in
//! config displays.monitors (one tab-separated line per changed display, by
//! the display itself and not its connector: `Saved`) and in <config
//! dir>/monitors.lua (loaded by hyprland.lua at login); put back on start,
//! after a config reload and when a display is plugged in, only where Hyprland
//! differs; risky changes wait 15 s for Keep, then go back.
//!
//! A closed lid beside another display that's on: the built-in one leaves the
//! desktop until it opens or the other goes (`lid_step`; hypr/tessera/
//! displays.lua turns it off, and undoes it without the shell).
//!
//! The built-in display turned with the computer (rotation.rs says how far,
//! "displays.turn"): only on screen, never in the settings or monitors.lua.
//! Everything saved, compared and shown in Settings is the display as it
//! stands upright (`Turned::own`); only what Hyprland is told is turned.
//!
//! DisplayFx: which way a connected/removed display is (the arrangement), the
//! "runs" the connect overlay shows (modules/osd/DisplayConnect.qml reads
//! bus "displayfx"), the connect sound and Spaces handover.
//!
//! Calls (prefix "displays"): set [name, changes], setMany [[{name,changes}]],
//! keep, revert, reset (QML resetAll), identify, refresh, preview [effect,
//! side] (also ipc target "displays" fn preview, as DisplayConnect.qml's
//! IpcHandler). State for other services: bus "displays" and "displayfx".

use super::common::*;
use crate::net::common::Watch;
use serde_json::{json, Value};
use std::any::Any;
use tessera_core::host::{Host, Service};

#[derive(Clone, Debug, PartialEq)]
pub struct Mon {
    pub name: String,
    pub description: String,
    pub label: String,
    pub width: i64,
    pub height: i64,
    pub refresh: f64,
    pub mode: String,
    pub x: i64,
    pub y: i64,
    pub scale: f64,
    pub transform: i64,
    pub enabled: bool,
    pub mirror: String,
    pub built_in: bool,
    pub modes: Vec<Value>,
}

/// A saved entry (name -> state), Displays.savedMap's values
#[derive(Clone, Debug, PartialEq)]
pub struct St {
    pub mode: String,
    pub x: i64,
    pub y: i64,
    pub scale: f64,
    pub transform: i64,
    pub enabled: bool,
    pub mirror: String,
}

pub fn rate_text(r: f64) -> String {
    format!("{:.2}", (r * 100.0).round() / 100.0)
}

/// JS's number to string (1 -> "1", 1.5 -> "1.5")
pub fn js_num(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

fn is_builtin(name: &str) -> bool {
    name.starts_with("eDP") || name.starts_with("LVDS") || name.starts_with("DSI")
}

pub fn nice_name(m: &Value) -> String {
    let name = m["name"].as_str().unwrap_or("");
    if is_builtin(name) {
        return "Built-in display".into();
    }
    let model = m["model"].as_str().unwrap_or("").trim();
    let make = m["make"].as_str().unwrap_or("").trim();
    if !model.is_empty() && model != "0x0000" {
        return if model.starts_with(make) || make.is_empty() { model.to_string() } else { format!("{make} {model}") };
    }
    name.to_string()
}

/// "1920x1080@60.00Hz" -> {w,h,r,text}; duplicates dropped
pub fn parse_modes(list: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for s in list.as_array().into_iter().flatten().filter_map(Value::as_str) {
        let Some(body) = s.strip_suffix("Hz") else { continue };
        let Some((wh, r)) = body.split_once('@') else { continue };
        let Some((w, h)) = wh.split_once('x') else { continue };
        let (Ok(w), Ok(h)) = (w.parse::<i64>(), h.parse::<i64>()) else { continue };
        if r.is_empty() || !r.chars().all(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        let Ok(rate) = r.parse::<f64>() else { continue };
        let text = format!("{w}x{h}@{r}");
        if out.iter().any(|m| m["text"] == text) {
            continue;
        }
        out.push(json!({"w": w, "h": h, "r": rate, "text": text}));
    }
    out
}

fn mirror_name(list: &[Value], of: &Value) -> String {
    let key = match of {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    list.iter().find(|m| m["id"].to_string().trim_matches('"') == key).and_then(|m| m["name"].as_str()).map(String::from).unwrap_or(key)
}

/// Is it on? Hyprland's "disabled", but the focused display is on whatever
/// that says (audit #155/#174: the only display, showing Settings, read as
/// off in a nested session, so its switch was off and the arrangement empty)
pub fn is_on(m: &Value) -> bool {
    !m["disabled"].as_bool().unwrap_or(false) || m["focused"].as_bool() == Some(true)
}

pub fn parse(list: &[Value]) -> Vec<Mon> {
    let mut mons = parse_raw(list);
    // (none on: one is, the one drawing this; the first with a size)
    if !mons.is_empty() && !mons.iter().any(|m| m.enabled) {
        let i = mons.iter().position(|m| m.width > 0 && m.height > 0).unwrap_or(0);
        mons[i].enabled = true;
    }
    mons
}

/// The real displays connected now, on or off, for `keep_one_on`
pub fn outs_of(list: &[Value]) -> Vec<Out> {
    parse_raw(list)
        .into_iter()
        .map(|m| {
            let on = !list.iter().any(|v| v["name"] == m.name.as_str() && v["disabled"] == true);
            Out { on, built_in: m.built_in, name: m.name }
        })
        .collect()
}

fn parse_raw(list: &[Value]) -> Vec<Mon> {
    list.iter()
        .filter(|m| {
            let n = m["name"].as_str().unwrap_or("");
            !(n.starts_with("HEADLESS") || n.starts_with("TESSERA-") || n == "FALLBACK")
        })
        .map(|m| {
            let name = m["name"].as_str().unwrap_or("").to_string();
            let refresh = m["refreshRate"].as_f64().unwrap_or(0.0);
            let (w, h) = (m["width"].as_i64().unwrap_or(0), m["height"].as_i64().unwrap_or(0));
            let of = &m["mirrorOf"];
            let mirror = if !of.is_null() && of.as_str() != Some("none") && of.as_str() != Some("") { mirror_name(list, of) } else { String::new() };
            Mon {
                description: m["description"].as_str().unwrap_or("").into(),
                label: nice_name(m),
                width: w,
                height: h,
                refresh,
                mode: format!("{w}x{h}@{}", rate_text(refresh)),
                x: m["x"].as_i64().unwrap_or(0),
                y: m["y"].as_i64().unwrap_or(0),
                scale: m["scale"].as_f64().unwrap_or(1.0),
                transform: m["transform"].as_i64().unwrap_or(0),
                enabled: is_on(m),
                mirror,
                built_in: is_builtin(&name),
                modes: parse_modes(&m["availableModes"]),
                name,
            }
        })
        .collect()
}

/// A display's saved settings, kept by what it is (24 Dec: by connector, a
/// monitor at work got the one at home's resolution, or its "off", on the
/// same port). `sel` is how Hyprland names it too: "desc:<make model serial>",
/// or the connector for one without a description and for the second of two
/// the same (the rule Spaces uses, wm/spacemap.rs). `of`: the description a
/// connector's line was saved for, so it's never another display's; empty in
/// a line from before 24 Dec, whoever's it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub sel: String,
    pub of: String,
    pub st: St,
}

/// A display's (sel, of) among those connected
pub fn key_of(m: &Mon, mons: &[Mon]) -> (String, String) {
    let d = m.description.trim();
    if d.is_empty() {
        (m.name.clone(), String::new())
    } else if mons.iter().any(|o| o.description.trim() == d && o.name < m.name) {
        (m.name.clone(), d.to_string())
    } else {
        (format!("desc:{d}"), String::new())
    }
}

/// Which saved entry is this display's
pub fn entry_of(saved: &[Saved], m: &Mon, mons: &[Mon]) -> Option<usize> {
    let d = m.description.trim();
    // (its own connector's line first: one of two the same, now alone)
    if !d.is_empty() {
        if let Some(i) = saved.iter().position(|s| s.sel == m.name && s.of == d) {
            return Some(i);
        }
    }
    let (sel, of) = key_of(m, mons);
    saved.iter().position(|s| s.sel == sel && s.of == of)
}

/// Lines from before 24 Dec go to the display that's on their connector now,
/// as they did until then (what it mirrors too). One whose connector has
/// nothing on it waits; a display with its own entry leaves the line for the
/// one it was meant for. None: nothing to move.
pub fn by_identity(saved: &[Saved], mons: &[Mon]) -> Option<Vec<Saved>> {
    let mut out = saved.to_vec();
    for m in mons.iter().filter(|m| !m.description.trim().is_empty()) {
        if entry_of(&out, m, mons).is_some() {
            continue;
        }
        if let Some(i) = out.iter().position(|s| s.sel == m.name && s.of.is_empty()) {
            (out[i].sel, out[i].of) = key_of(m, mons);
            out[i].st.mirror = mirror_sel(&out[i].st.mirror, mons);
        }
    }
    (out != saved).then_some(out)
}

/// What a display mirrors, as saved: by what it is
fn mirror_sel(name: &str, mons: &[Mon]) -> String {
    mons.iter().find(|m| m.name == name).map_or_else(|| name.to_string(), |m| key_of(m, mons).0)
}

/// …and the connector it's on now
fn mirror_now(sel: &str, mons: &[Mon]) -> String {
    mons.iter().find(|m| key_of(m, mons).0 == sel).map_or_else(|| sel.to_string(), |m| m.name.clone())
}

/// Would a rule for `sel` also reach this display? (Hyprland takes "desc:" as
/// the start of a description: two the same, or one model's name in another's)
fn reaches(sel: &str, m: &Mon) -> bool {
    sel.strip_prefix("desc:").is_some_and(|d| m.description.trim().starts_with(d))
}

/// The order rules go to Hyprland in, whose last match counts: a shorter
/// description before a longer one, connectors last
fn rule_order(sel: &str) -> (bool, usize) {
    (!sel.starts_with("desc:"), if sel.starts_with("desc:") { sel.len() } else { 0 })
}

pub fn line_of(e: &Saved) -> String {
    let s = &e.st;
    let mut f = vec![e.sel.clone(), s.mode.clone(), s.x.to_string(), s.y.to_string(), js_num(s.scale), s.transform.to_string(), (if s.enabled { "1" } else { "0" }).into(), s.mirror.clone()];
    if !e.of.is_empty() {
        f.push(e.of.clone());
    }
    f.join("\t")
}

/// Config lines -> entries in order (Displays.savedMap)
pub fn saved_map(lines: &[String]) -> Vec<Saved> {
    let mut out: Vec<Saved> = Vec::new();
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 8 || f[0].is_empty() {
            continue;
        }
        let st = St {
            mode: f[1].into(),
            x: f[2].parse().unwrap_or(0),
            y: f[3].parse().unwrap_or(0),
            scale: f[4].parse::<f64>().ok().filter(|s| *s != 0.0).unwrap_or(1.0),
            transform: f[5].parse().unwrap_or(0),
            enabled: f[6] != "0",
            mirror: f[7].into(),
        };
        let of = f.get(8).copied().unwrap_or("");
        if let Some(e) = out.iter_mut().find(|e| e.sel == f[0] && e.of == of) {
            e.st = st;
        } else {
            out.push(Saved { sel: f[0].into(), of: of.into(), st });
        }
    }
    out
}

pub fn spec(name: &str, s: &St) -> String {
    format!("hl.monitor({})", table(name, s))
}

/// `spec`'s table
fn table(name: &str, s: &St) -> String {
    if !s.enabled {
        return format!("{{ output = {}, disabled = true }}", lua_str(name));
    }
    let mode = if s.mode.is_empty() { "preferred" } else { &s.mode };
    // (every field, every time: Hyprland adds a rule to the one with the same
    // name, so a display turned off, rotated or mirrored stayed so when the
    // field was left out; 24 Dec)
    format!(
        "{{ output = {}, mode = {}, position = {}, scale = {}, transform = {}, mirror = {}, disabled = false }}",
        lua_str(name),
        lua_str(mode),
        lua_str(&format!("{}x{}", s.x, s.y)),
        js_num(s.scale),
        s.transform,
        lua_str(&s.mirror)
    )
}

/// `first`: the installer's lines kept (before the rest: the last match counts)
pub fn file_text(map: &[Saved], first: &[String]) -> String {
    let mut s = String::from("-- Generated by Tessera from Settings → Displays; changes here are overwritten.\n-- Loaded from hyprland.lua: pcall(dofile, TESSERA_USER_DIR .. \"/monitors.lua\")\n");
    for l in first {
        s += l;
        s.push('\n');
    }
    let mut rules: Vec<&Saved> = map.iter().collect();
    rules.sort_by_key(|e| rule_order(&e.sel)); // (stable: else as saved)
    for e in rules {
        // (one of two the same, off: by its connector alone this could be
        // another display's, or the only one's. The shell turns it off once
        // it has seen which it is)
        if !e.of.is_empty() && !e.st.enabled {
            continue;
        }
        s += &spec(&e.sel, &e.st);
        s.push('\n');
    }
    s
}

/// The installer's lines (install.sh write_scale: a scale for each screen) in
/// monitors.lua `text`, for the displays with nothing saved: the first save of
/// one display's settings replaced the file, and the others lost their scale
/// at the next login (25 Dec)
pub fn installer_lines(text: &str, map: &[Saved], mons: &[Mon]) -> Vec<String> {
    text.lines()
        .filter(|l| {
            let Some((name, rest)) = l.strip_prefix("hl.monitor({ output = \"").and_then(|r| r.split_once('"')) else { return false };
            let own = rest.strip_prefix(", mode = \"preferred\", position = \"auto\", scale = ").and_then(|r| r.strip_suffix(" })"));
            own.is_some_and(|s| s.parse::<f64>().is_ok())
                && !map.iter().any(|e| e.sel == name)
                && !mons.iter().any(|m| m.name == name && entry_of(map, m, mons).is_some())
        })
        .map(str::to_string)
        .collect()
}

/// "1920x1080@60" -> (1920, 1080, Some(60))
fn mode_parts(m: &str) -> Option<(i64, i64, Option<f64>)> {
    let (w, rest) = m.split_once('x')?;
    let w: i64 = w.parse().ok()?;
    let h_end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    let h: i64 = rest[..h_end].parse().ok()?;
    let r = rest[h_end..].strip_prefix('@').and_then(|r| {
        let e = r.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(r.len());
        r[..e].parse::<f64>().ok()
    });
    Some((w, h, r))
}

pub fn same(a: &St, b: &St) -> bool {
    if a.enabled != b.enabled {
        return false;
    }
    if !a.enabled {
        return true;
    }
    let mode_same = if a.mode == "preferred" || b.mode == "preferred" {
        true
    } else {
        match (mode_parts(&a.mode), mode_parts(&b.mode)) {
            (Some((aw, ah, ar)), Some((bw, bh, br))) => aw == bw && ah == bh && (ar.is_none() || br.is_none() || (ar.unwrap() - br.unwrap()).abs() < 0.5),
            _ => a.mode == b.mode,
        }
    };
    mode_same && a.x == b.x && a.y == b.y && (a.scale - b.scale).abs() < 0.01 && a.transform == b.transform && a.mirror == b.mirror
}

/// A connected display for `keep_one_on`: whether Hyprland has it on (its
/// "disabled" as it is, without `parse`'s guess that one must be)
#[derive(Clone, Debug, PartialEq)]
pub struct Out {
    pub name: String,
    pub built_in: bool,
    pub on: bool,
}

/// Never every display off (24 Dec: the built-in panel turned off beside an
/// external one, then the external unplugged, or a login without it, left a
/// black laptop). `todo` is about to be applied; when that would leave no
/// display on, the one that must be on: the built-in panel, else one that's
/// on already, else any (`tried`: that many went before it and didn't light)
pub fn keep_one_on(outs: &[Out], todo: &[(String, St)], tried: usize) -> Option<String> {
    let after = |o: &Out| todo.iter().rev().find(|(n, _)| *n == o.name).map_or(o.on, |(_, s)| s.enabled);
    if outs.iter().any(after) {
        return None;
    }
    let mut order: Vec<&Out> = outs.iter().collect();
    order.sort_by_key(|o| (!o.built_in, !o.on)); // (stable: else as Hyprland lists them)
    (!order.is_empty()).then(|| order[tried % order.len()].name.clone())
}

/// How that display comes on: as saved, but on and mirroring nothing (what it
/// mirrored may be gone); the display's own mode when none is saved, or when
/// the saved one didn't light it
pub fn lit(saved: Option<&St>, tried: usize) -> St {
    let mut s = saved.cloned().unwrap_or(St { mode: String::new(), x: 0, y: 0, scale: 1.0, transform: 0, enabled: true, mirror: String::new() });
    s.enabled = true;
    s.mirror.clear();
    if tried > 0 || s.mode.is_empty() || s.mode.starts_with("0x0") {
        s.mode = "preferred".into();
    }
    s
}

#[derive(Clone, Debug, PartialEq)]
pub enum LidDo {
    Nothing,
    /// the built-in display off the desktop
    Off(String),
    /// …and back
    On,
    /// it came back by itself (displays.lua): nothing to undo
    Forget,
}

/// What the lid asks of the built-in display. `away`: the one the lid has off
pub fn lid_wants(closed: Option<bool>, outs: &[Out], away: Option<&str>) -> LidDo {
    let other = outs.iter().any(|o| o.on && !o.built_in);
    let panel = outs.iter().find(|o| o.built_in);
    match (closed == Some(true) && other, away) {
        (true, None) if panel.is_some_and(|p| p.on) => LidDo::Off(panel.map(|p| p.name.clone()).unwrap_or_default()),
        (false, Some(n)) if outs.iter().any(|o| o.on && o.name == n) => LidDo::Forget,
        (false, Some(_)) => LidDo::On,
        _ => LidDo::Nothing,
    }
}

/// A line of logind's that says the lid changed, or the computer woke
fn lid_line(l: &str) -> bool {
    l.contains("'LidClosed'") || (l.contains("PrepareForSleep") && l.contains("false"))
}

fn mode_same(a: &str, b: &str) -> bool {
    let mk = |m: &str| St { enabled: true, mode: m.into(), x: 0, y: 0, scale: 1.0, transform: 0, mirror: String::new() };
    same(&mk(a), &mk(b))
}

/// The nearest scale Hyprland takes for a mode of W x H: a 120th that leaves
/// whole pixels both ways, looked for exactly as it does
/// (CMonitor::applyMonitorRule, src/output/Monitor.cpp, 0.57.2). Settings
/// offered 175% on 1920x1080, which Hyprland answers with 167% and a red
/// notice, at each login too (29 Dec)
pub fn clean_scale(w: i64, h: i64, scale: f64) -> f64 {
    if w <= 0 || h <= 0 || scale <= 0.0 {
        return 1.0;
    }
    let (w, h) = (w as f64, h as f64);
    let whole = |s: f64| s > 0.0 && (w / s).fract() == 0.0 && (h / s).fract() == 0.0;
    let n = (scale * 120.0).round();
    (0..90).flat_map(|i| [(n + i as f64) / 120.0, (n - i as f64) / 120.0]).find(|s| whole(*s)).unwrap_or(1.0)
}

/// …for a saved display, by its own mode, else the one it's in
fn clean_for(m: &Mon, mode: &str, scale: f64) -> f64 {
    let (w, h) = mode_parts(mode).map_or((m.width, m.height), |(w, h, _)| (w, h));
    if w <= 0 || h <= 0 { scale } else { clean_scale(w, h, scale) }
}

/// The scales to offer for a display: the usual ones as Hyprland can do them
/// there, the larger only where they leave room for a window, and its own
pub fn offered_scales(w: i64, h: i64, now: f64) -> Vec<f64> {
    let (long, short) = (w.max(h) as f64, w.min(h) as f64);
    let mut out: Vec<f64> = Vec::new();
    for v in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
        let c = clean_scale(w, h, v);
        if (c <= 1.0 || (long / c >= 960.0 && short / c >= 540.0)) && !out.iter().any(|o| (o - c).abs() < 0.01) {
            out.push(c);
        }
    }
    if now > 0.0 && !out.iter().any(|o| (o - now).abs() < 0.01) {
        out.push(now);
    }
    out.sort_by(f64::total_cmp);
    out
}

/// Logical size: what windows see (scaled, turned for 90°/270°)
pub fn logical_size(m: &Mon, s: Option<(&str, f64, i64)>) -> (i64, i64) {
    let (mode, scale, transform) = s.map(|(a, b, c)| (a.to_string(), b, c)).unwrap_or((m.mode.clone(), m.scale, m.transform));
    let (mut w, mut h) = mode_parts(&mode).map(|(w, h, _)| (w, h)).unwrap_or((m.width, m.height));
    if transform % 2 == 1 {
        std::mem::swap(&mut w, &mut h);
    }
    let sc = if scale == 0.0 { 1.0 } else { scale };
    (round(w as f64 / sc), round(h as f64 / sc))
}

fn st_json(s: &St) -> Value {
    json!({"mode": s.mode, "x": s.x, "y": s.y, "scale": s.scale, "transform": s.transform, "enabled": s.enabled, "mirror": s.mirror})
}

// ── Turned with the computer ──────────────────────────────────────────────

/// Is this display really on?
fn is_lit(outs: &[Out], name: &str) -> bool {
    outs.iter().any(|o| o.name == name && o.on)
}

/// Where a display is and which way up
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: i64,
    pub y: i64,
    pub transform: i64,
}

fn place_of(m: &Mon) -> Place {
    Place { x: m.x, y: m.y, transform: m.transform }
}

/// The built-in display while the computer is turned
#[derive(Clone, Debug, PartialEq)]
pub struct Turned {
    pub name: String,
    /// quarter turns from upright
    pub turn: i64,
    /// how it stands upright: what the settings know
    pub own: Place,
    /// what Hyprland was told last
    pub sent: Place,
}

/// A transform `turn` quarter turns on. On top of the display's own: many
/// tablets' panels are built in sideways, and stand upright at 90° or 270°
pub fn turned_transform(own: i64, turn: i64) -> i64 {
    own / 4 * 4 + (own % 4 + turn).rem_euclid(4)
}

/// Where a display of `w` x `h` goes, turned: on the edge it shares with its
/// neighbours, so the pointer still reaches them, and over none of them. None:
/// there is no such place (one on each side), so it doesn't turn
pub fn turned_place(own: Place, (w, h): (i64, i64), turn: i64, others: &[(i64, i64, i64, i64)]) -> Option<Place> {
    let transform = turned_transform(own.transform, turn);
    if turn % 2 == 0 {
        return Some(Place { transform, ..own });
    }
    let over = |x: i64, y: i64, w: i64, h: i64| others.iter().any(|o| x < o.0 + o.2 && o.0 < x + w && y < o.1 + o.3 && o.1 < y + h);
    let beside = |x: i64, y: i64, w: i64, h: i64| {
        others
            .iter()
            .filter(|o| {
                let across = y < o.1 + o.3 && o.1 < y + h;
                let down = x < o.0 + o.2 && o.0 < x + w;
                (across && (x + w == o.0 || o.0 + o.2 == x)) || (down && (y + h == o.1 || o.1 + o.3 == y))
            })
            .count()
    };
    let before = beside(own.x, own.y, w, h);
    let (right, bottom) = (own.x + w - h, own.y + h - w);
    [(own.x, own.y), (right, own.y), (own.x, bottom), (right, bottom)]
        .into_iter()
        .find(|(x, y)| !over(*x, *y, h, w) && beside(*x, *y, h, w) >= before)
        .map(|(x, y)| Place { x, y, transform })
}

/// The turned display, noted for a shell that starts again meanwhile: what it
/// finds on screen isn't how the display stands
fn turned_note() -> std::path::PathBuf {
    tessera_core::util::xdg("XDG_RUNTIME_DIR", ".cache").join("tessera-turned.json")
}

fn session() -> String {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default()
}

pub fn turned_text(t: &Turned, session: &str) -> String {
    let p = |p: &Place| json!([p.x, p.y, p.transform]);
    json!({"session": session, "name": t.name, "turn": t.turn, "own": p(&t.own), "sent": p(&t.sent)}).to_string()
}

/// …read back: this Hyprland's, and still so on screen
pub fn turned_from(text: &str, session: &str, mons: &[Mon]) -> Option<Turned> {
    let v: Value = serde_json::from_str(text).ok()?;
    let p = |v: &Value| Some(Place { x: v[0].as_i64()?, y: v[1].as_i64()?, transform: v[2].as_i64()? });
    let t = Turned { name: v["name"].as_str()?.into(), turn: v["turn"].as_i64()?, own: p(&v["own"])?, sent: p(&v["sent"])? };
    let on_screen = mons.iter().any(|m| m.name == t.name && place_of(m) == t.sent);
    (v["session"].as_str() == Some(session) && on_screen).then_some(t)
}

// ── DisplayFx's geometry ──────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rel {
    pub edge: i64,
    pub focus: f64,
    pub other_edge: i64,
    pub other_focus: f64,
}

pub fn rect_of(m: &Value) -> Rect {
    let s = m["scale"].as_f64().filter(|s| *s != 0.0).unwrap_or(1.0);
    let w = round(m["width"].as_f64().unwrap_or(0.0) / s) as f64;
    let h = round(m["height"].as_f64().unwrap_or(0.0) / s) as f64;
    let (x, y) = (m["x"].as_f64().unwrap_or(0.0), m["y"].as_f64().unwrap_or(0.0));
    if m["transform"].as_i64().unwrap_or(0) % 2 != 0 {
        Rect { x, y, w: h, h: w }
    } else {
        Rect { x, y, w, h }
    }
}

/// Where `b` is, seen from `a`; None when they don't touch (or overlap)
pub fn relation(a: Rect, b: Rect) -> Option<Rel> {
    let tol = 8.0;
    let edge = if b.x >= a.x + a.w - tol {
        2
    } else if b.x + b.w <= a.x + tol {
        0
    } else if b.y >= a.y + a.h - tol {
        3
    } else if b.y + b.h <= a.y + tol {
        1
    } else {
        return None;
    };
    let vertical = edge == 0 || edge == 2;
    let lo = if vertical { a.y.max(b.y) } else { a.x.max(b.x) };
    let hi = if vertical { (a.y + a.h).min(b.y + b.h) } else { (a.x + a.w).min(b.x + b.w) };
    let mid = if hi > lo { (lo + hi) / 2.0 } else if vertical { b.y + b.h / 2.0 } else { b.x + b.w / 2.0 };
    let clamp = |v: f64| v.clamp(0.0, 1.0);
    Some(Rel {
        edge,
        focus: clamp(if vertical { (mid - a.y) / a.h } else { (mid - a.x) / a.w }),
        other_edge: (edge + 2) % 4,
        other_focus: clamp(if vertical { (mid - b.y) / b.h } else { (mid - b.x) / b.w }),
    })
}

fn distance(a: Rect, b: Rect) -> f64 {
    let dx = (a.x + a.w / 2.0) - (b.x + b.w / 2.0);
    let dy = (a.y + a.h / 2.0) - (b.y + b.h / 2.0);
    dx.hypot(dy)
}

/// The displays touching `r` (nearest first), each with its relation
pub fn neighbours(r: Rect, others: &[(String, Rect)]) -> Vec<(String, Rel, f64)> {
    let mut v: Vec<(String, Rel, f64)> = others.iter().filter_map(|(n, o)| relation(*o, r).map(|rel| (n.clone(), rel, distance(*o, r)))).collect();
    v.sort_by(|p, q| p.2.partial_cmp(&q.2).unwrap_or(std::cmp::Ordering::Equal));
    v
}

pub fn lead_for(fx: &str) -> i64 {
    match fx {
        "liquid" => 620,
        "extend" => 120,
        _ => 0,
    }
}

// ── The service ───────────────────────────────────────────────────────────

enum M {
    Raw(Raw),
    /// `hyprctl -j monitors all`
    Read(Value),
    /// `hyprctl -j monitors` (DisplayFx's)
    FxRead(Value),
    Settle(u64),
    FxSettle(u64),
    Countdown(u64),
    IdentifyEnd(u64),
    RestoreDelay(u64),
    Quiet(u64),
    HandoverLimit(u64),
    PreviewNext(u64, String, i64, String),
    Armed,
    /// logind's LidClosed, read
    Lid(Option<bool>),
    /// it changed, or the computer woke: read it once it has settled
    LidHeard,
    LidSettled(u64),
    LidWatchEnded,
}

struct Pending {
    name: String,
    /// (sel, of), as it was then
    key: (String, String),
    /// what was on screen (not `state` for a display kept on though saved off)
    live: St,
    /// its saved entry before (none: it had none)
    saved: Option<Saved>,
}

#[derive(Default)]
pub struct Displays {
    monitors: Vec<Mon>,
    /// the connected displays as Hyprland has them (keep_one_on)
    outs: Vec<Out>,
    /// times in a row a display was turned on because none was, and none came on
    lit_tries: usize,
    loaded: bool,
    reading: bool,
    read_again: bool,
    restore_pending: bool,
    saved: Vec<String>,
    pending_revert: Option<Vec<Pending>>,
    /// a risky change's saved state, written only when it's kept: saved at
    /// once, a black screen and a forced power-off left it for the next
    /// login too (audit #55)
    pending_save: Option<Vec<Saved>>,
    confirm_left: i64,
    countdown_gen: u64,
    settle_gen: u64,
    restore_gen: u64,
    identifying: bool,
    identify_gen: u64,
    // DisplayFx
    armed: bool,
    geometry: Vec<(String, Rect)>,
    added: Vec<String>,
    removed: Vec<String>,
    runs: Vec<Value>,
    serial: i64,
    hotplug_at: u64,
    waiting: Vec<String>,
    queued: Option<Vec<Value>>,
    burst_at: u64,
    fx_reading: bool,
    fx_read_again: bool,
    fx_settle_gen: u64,
    fx_settle_running: bool,
    removed_last: bool,
    quiet_since: u64,
    last_tick: u64,
    calm: i64,
    quiet_gen: u64,
    handover_gen: u64,
    preview_gen: u64,
    started: bool,
    // The lid
    /// logind's LidClosed (None: no lid, or not known yet)
    lid: Option<bool>,
    lid_gen: u64,
    lid_watch: Option<Watch>,
    /// the built-in display while the lid has it off: how it was
    lid_away: Option<(String, St)>,
    // Turned with the computer
    /// quarter turns from upright, as rotation.rs says
    turn: i64,
    turned: Option<Turned>,
    /// the config was read again, which puts the display upright: seen at the
    /// next read
    turn_reloaded: bool,
    /// what was last asked for, and how often in a row it wasn't done
    turn_asked: Option<(Place, u8)>,
}

impl Displays {
    fn sandbox() -> bool {
        tessera_core::env::sandboxed()
    }
    fn ignored(name: &str) -> bool {
        name.is_empty() || name.starts_with("HEADLESS") || name == "FALLBACK" || (name.starts_with("TESSERA-") && !Self::sandbox())
    }
    fn cfg_lines(h: &Host) -> Vec<String> {
        h.cfg()["displays"]["monitors"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
    }
    fn style(h: &Host) -> String {
        if h.cfg().is_null() {
            return "off".into();
        }
        h.cfg()["displays"]["connectAnimation"].as_str().unwrap_or("extend").to_string()
    }
    fn still(h: &Host) -> bool {
        h.cfg()["appearance"]["reduceMotion"] == true
    }
    fn motion_scale() -> f64 {
        crate::bus::field("cooldown", "motionScale").as_f64().unwrap_or(1.0)
    }
    fn kept_rate(name: &str) -> Option<f64> {
        crate::bus::get("cooldown")["savedRates"][name].as_f64()
    }

    fn refresh(&mut self, h: &mut Host) {
        if self.reading {
            self.read_again = true;
            return;
        }
        self.reading = true;
        let send = h.sender("Displays");
        std::thread::spawn(move || send(Box::new(M::Read(hyprctl_json(&["monitors", "all"])))));
    }

    fn publish(&self) {
        let monitors: Vec<Value> = self
            .monitors
            .iter()
            .map(|m| {
                let (lw, lh) = logical_size(m, None);
                let scales: Vec<Value> = offered_scales(m.width, m.height, m.scale)
                    .iter()
                    .map(|v| {
                        let (w, h) = logical_size(m, Some((&m.mode, *v, m.transform)));
                        json!({"v": v, "w": w, "h": h})
                    })
                    .collect();
                // (Settings arranges and rotates the display as it stands upright)
                let up = self.state_of(m);
                let (uw, uh) = logical_size(m, Some((&m.mode, m.scale, up.transform)));
                json!({
                    "own": {"x": up.x, "y": up.y, "w": uw, "h": uh, "transform": up.transform},
                    "name": m.name, "description": m.description, "label": m.label, "width": m.width, "height": m.height,
                    "refresh": m.refresh, "mode": m.mode, "x": m.x, "y": m.y, "scale": m.scale, "transform": m.transform,
                    "enabled": m.enabled, "lidClosed": self.lid_away.as_ref().is_some_and(|(n, _)| *n == m.name), "mirror": m.mirror, "builtIn": m.built_in, "modes": m.modes,
                    "lw": lw, "lh": lh, "number": self.number_of(&m.name), "scales": scales
                })
            })
            .collect();
        let lowered: Vec<String> = crate::bus::get("cooldown")["savedRates"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
        crate::bus::put(
            "displays",
            json!({
                "loaded": self.loaded, "confirming": self.pending_revert.is_some(), "confirmLeft": self.confirm_left,
                "identifying": self.identifying, "monitors": monitors, "saved": self.saved.len(), "lowered": lowered
            }),
        );
    }

    fn publish_fx(&self) {
        crate::bus::put("displayfx", json!({"runs": self.runs, "hotplugAt": self.hotplug_at, "settling": self.settling()}));
    }

    fn settling(&self) -> bool {
        self.hotplug_at > 0 && now_ms().saturating_sub(self.hotplug_at) < 4000
    }

    /// Numbers left to right, then top to bottom (as in the arrangement)
    fn number_of(&self, name: &str) -> usize {
        let mut order: Vec<&Mon> = self.monitors.iter().collect();
        order.sort_by(|a, b| a.x.cmp(&b.x).then(a.y.cmp(&b.y)));
        order.iter().position(|m| m.name == name).map(|i| i + 1).unwrap_or(0)
    }

    /// A display as it is; the built-in one a closed lid has off, as it was
    /// (24 Dec: anything saved meanwhile would have saved it as off for good)
    fn now_of(&self, m: &Mon) -> St {
        match &self.lid_away {
            Some((n, s)) if *n == m.name && !m.enabled => s.clone(),
            _ => self.state_of(m),
        }
    }

    /// …the one turned with the computer, as it stands upright
    fn state_of(&self, m: &Mon) -> St {
        let mut mode = m.mode.clone();
        if let Some(kept) = Self::kept_rate(&m.name) {
            mode = format!("{}x{}@{}", m.width, m.height, rate_text(kept));
        }
        let p = self.turned.as_ref().filter(|t| t.name == m.name).map_or_else(|| place_of(m), |t| t.own);
        St { mode, x: p.x, y: p.y, scale: m.scale, transform: p.transform, enabled: m.enabled, mirror: m.mirror.clone() }
    }

    /// What Hyprland is told for a display that should be `s`: turned with the
    /// computer. `entries`: other changes made with it
    fn as_turned(&self, name: &str, s: &St, entries: &[(String, St)]) -> St {
        let Some(t) = self.turned.as_ref().filter(|t| t.name == name && t.turn != 0) else { return s.clone() };
        let Some(m) = self.monitors.iter().find(|m| m.name == name).filter(|_| s.enabled && s.mirror.is_empty()) else { return s.clone() };
        let others: Vec<(i64, i64, i64, i64)> = self
            .monitors
            .iter()
            .filter(|o| o.name != name)
            .filter_map(|o| {
                let e = entries.iter().rev().find(|(n, _)| *n == o.name).map_or_else(|| self.state_of(o), |(_, s)| s.clone());
                let (w, h) = logical_size(o, Some((&e.mode, e.scale, e.transform)));
                (e.enabled && e.mirror.is_empty()).then_some((e.x, e.y, w, h))
            })
            .collect();
        let own = Place { x: s.x, y: s.y, transform: s.transform };
        match turned_place(own, logical_size(m, Some((&s.mode, s.scale, s.transform))), t.turn, &others) {
            Some(p) => St { x: p.x, y: p.y, transform: p.transform, ..s.clone() },
            None => s.clone(),
        }
    }

    fn save(&mut self, map: &[Saved]) {
        self.saved = map.iter().map(line_of).collect();
        crate::util::config_set("displays.monitors", json!(self.saved));
        let kept = installer_lines(&std::fs::read_to_string(Self::lua_file()).unwrap_or_default(), map, &self.monitors);
        // (in order: a thread for each write could leave an older arrangement
        // in the file than in the settings, 24 Dec)
        tessera_core::cfgfile::write_later(Self::lua_file(), file_text(map, &kept).into_bytes());
    }

    fn lua_file() -> std::path::PathBuf {
        tessera_core::theme::config_path().with_file_name("monitors.lua")
    }

    /// Lines from before 24 Dec, given to the displays connected now
    fn migrate(&mut self) {
        let saved = saved_map(&self.saved);
        if let Some(new) = by_identity(&saved, &self.monitors) {
            if let Some(p) = self.pending_save.as_mut() {
                *p = by_identity(p, &self.monitors).unwrap_or_else(|| p.clone());
            }
            self.save(&new);
        }
    }

    fn eval_all(&mut self, h: &mut Host, entries: &[(String, St)]) {
        let mut entries = entries.to_vec();
        // (the built-in display under a closed lid: saved, on once it opens)
        if let Some((n, _)) = &self.lid_away {
            let after = |o: &Out| entries.iter().rev().find(|(e, _)| *e == o.name).map_or(o.on, |(_, s)| s.enabled);
            if self.outs.iter().any(|o| o.name != *n && after(o)) {
                entries.retain(|(e, _)| e != n);
            }
        }
        // (a sandbox's own display isn't among them: its host window stayed off for a reason)
        if let Some(name) = keep_one_on(&self.outs, &entries, self.lit_tries).filter(|_| !Self::sandbox()) {
            // (live only: the saved "off" stays, for when another display is back)
            entries.retain(|(n, _)| *n != name);
            if !self.outs.iter().any(|o| o.name == name && o.on) && self.lit_tries < 6 {
                let saved = self.wanted();
                let own = self.monitors.iter().find(|m| m.name == name).and_then(|m| entry_of(&saved, m, &self.monitors));
                let s = lit(own.map(|i| &saved[i].st), self.lit_tries);
                eprintln!("tessera-ui: displays: none would be on: turning on {name}");
                self.lit_tries += 1;
                entries.push((name, s));
            }
        }
        if entries.is_empty() {
            return;
        }
        // (a change to the display that's turned is to how it stands upright)
        if let Some(name) = self.turned.as_ref().map(|t| t.name.clone()) {
            if let Some((_, s)) = entries.iter().rev().find(|(n, s)| *n == name && s.enabled) {
                let now = self.as_turned(&name, s, &entries);
                if let Some(t) = self.turned.as_mut() {
                    t.own = Place { x: s.x, y: s.y, transform: s.transform };
                    t.sent = Place { x: now.x, y: now.y, transform: now.transform };
                }
                self.turned_save();
            }
        }
        hyprctl_eval(&self.rules(&entries).iter().map(|(n, s)| spec(n, s)).collect::<Vec<_>>().join("\n"));
        self.settle_gen += 1;
        after(h.sender("Displays"), 700, M::Settle(self.settle_gen));
    }

    /// What to tell Hyprland for these displays: by what each is, as the file
    /// does, and the others a rule would also reach (two the same) told theirs
    /// again after it
    fn rules(&self, entries: &[(String, St)]) -> Vec<(String, St)> {
        let mons = &self.monitors;
        let sel = |n: &str| mons.iter().find(|m| m.name == n).map_or_else(|| n.to_string(), |m| key_of(m, mons).0);
        let mut out: Vec<(String, St)> = entries.iter().map(|(n, s)| (sel(n), St { mirror: mirror_sel(&s.mirror, mons), ..self.as_turned(n, s, entries) })).collect();
        for m in mons.iter().filter(|m| !entries.iter().any(|(n, _)| *n == m.name)) {
            if out.iter().any(|(s, _)| reaches(s, m)) {
                let now = self.as_turned(&m.name, &self.state_of(m), entries);
                out.push((sel(&m.name), St { mirror: mirror_sel(&now.mirror, mons), ..now }));
            }
        }
        out.sort_by_key(|(s, _)| rule_order(s));
        out
    }

    /// The displays as they should be: a change waiting for Keep counts (24
    /// Dec: a display just turned back on was plugged in as far as Hyprland
    /// says, and the older saved "off" was put back half a second later)
    fn wanted(&self) -> Vec<Saved> {
        self.pending_save.clone().unwrap_or_else(|| saved_map(&self.saved))
    }

    fn restore(&mut self, h: &mut Host) {
        let saved = self.wanted();
        let mut todo: Vec<(String, St)> = Vec::new();
        for m in &self.monitors {
            let Some(i) = entry_of(&saved, m, &self.monitors) else { continue };
            let own = &saved[i].st;
            // (a scale saved before 29 Dec may be one Hyprland doesn't take: it
            // never matched what's on screen, and was asked for again each time)
            let s = &St { mirror: mirror_now(&own.mirror, &self.monitors), scale: clean_for(m, &own.mode, own.scale), ..own.clone() };
            let mut now = self.now_of(m);
            if Self::kept_rate(&m.name).is_some() {
                now.mode = s.mode.clone();
            }
            if same(&now, s) {
                continue;
            }
            let mut want = s.clone();
            if m.enabled && s.enabled && mode_same(&now.mode, &s.mode) {
                want.mode = m.mode.clone();
            }
            todo.push((m.name.clone(), want));
        }
        self.eval_all(h, &todo);
    }

    pub fn set_many(&mut self, h: &mut Host, list: &[Value]) {
        let mut saved = self.wanted();
        let mut entries: Vec<(String, St)> = Vec::new();
        let mut before: Vec<Pending> = Vec::new();
        let mut risky = false;
        for item in list {
            let name = item["name"].as_str().unwrap_or("").to_string();
            let changes = &item["changes"];
            let Some(m) = self.monitors.iter().find(|x| x.name == name) else { continue };
            let old = self.now_of(m);
            let entry = entry_of(&saved, m, &self.monitors);
            let had = entry.map(|i| St { mirror: mirror_now(&saved[i].st.mirror, &self.monitors), ..saved[i].st.clone() });
            let mut next = had.clone().unwrap_or_else(|| old.clone());
            if let Some(v) = changes["mode"].as_str() {
                next.mode = v.into();
            }
            if let Some(v) = changes["x"].as_f64() {
                next.x = round(v);
            }
            if let Some(v) = changes["y"].as_f64() {
                next.y = round(v);
            }
            if let Some(v) = changes["scale"].as_f64() {
                next.scale = v;
            }
            if let Some(v) = changes["transform"].as_i64() {
                next.transform = v;
            }
            if let Some(v) = changes["enabled"].as_bool() {
                next.enabled = v;
            }
            if let Some(v) = changes["mirror"].as_str() {
                next.mirror = v.into();
            }
            // (on only because no other display was: it stays on, and its saved
            // "off" stays saved)
            let kept_off = changes["enabled"].is_null() && old.enabled && !next.enabled;
            if kept_off {
                next.enabled = true;
            }
            // Positions always come from what's on screen now unless changed
            if changes.get("x").is_none() {
                next.x = old.x;
                next.y = old.y;
            }
            if next.enabled && (next.mode.is_empty() || next.mode.starts_with("0x0")) {
                next.mode = "preferred".into();
            }
            next.scale = clean_for(m, &next.mode, next.scale); // (another resolution may not take the scale it had)
            if next.enabled && !old.enabled && had.is_none() && changes.get("x").is_none() {
                next.x = self
                    .monitors
                    .iter()
                    .filter(|o| o.enabled && o.mirror.is_empty() && o.name != name)
                    .map(|o| o.x + logical_size(o, None).0)
                    .fold(0, i64::max);
                next.y = 0;
            }
            if same(&old, &next) {
                continue;
            }
            let old_j = st_json(&old);
            for k in ["mode", "scale", "transform", "enabled", "mirror"] {
                if !changes[k].is_null() && changes[k] != old_j[k] {
                    // (numbers compare by value: 1 and 1.0)
                    let eq = changes[k].as_f64().zip(old_j[k].as_f64()).is_some_and(|(a, b)| a == b);
                    if !eq {
                        risky = true;
                    }
                }
            }
            let live = if kept_off { old.clone() } else { had.clone().unwrap_or_else(|| old.clone()) };
            let key = entry.map_or_else(|| key_of(m, &self.monitors), |i| (saved[i].sel.clone(), saved[i].of.clone()));
            before.push(Pending { name: name.clone(), key: key.clone(), live, saved: entry.map(|i| saved[i].clone()) });
            let keep = Saved { sel: key.0, of: key.1, st: St { enabled: next.enabled && !kept_off, mirror: mirror_sel(&next.mirror, &self.monitors), ..next.clone() } };
            // (one the same as this, with nothing saved, would get this one's
            // settings at the next login: its own are saved with them)
            let twins: Vec<Saved> = self
                .monitors
                .iter()
                .filter(|o| o.name != name && reaches(&keep.sel, o) && entry_of(&saved, o, &self.monitors).is_none())
                .map(|o| {
                    let (sel, of) = key_of(o, &self.monitors);
                    let st = self.now_of(o);
                    Saved { sel, of, st: St { mirror: mirror_sel(&st.mirror, &self.monitors), ..st } }
                })
                .collect();
            match entry {
                Some(i) => saved[i] = keep,
                None => saved.push(keep),
            }
            saved.extend(twins);
            entries.push((name, next));
        }
        if entries.is_empty() {
            return;
        }
        // The last display that's on can't be turned off (Settings doesn't
        // offer it; its list can be a moment old)
        if entries.iter().any(|(_, s)| !s.enabled) && keep_one_on(&self.outs, &entries, 0).is_some() {
            eprintln!("tessera-ui: displays: the only display that's on stays on");
            self.publish();
            return;
        }
        // A second change while confirming keeps the oldest state to go back to
        // and adds the states of displays it hadn't touched, so 'Go back' undoes both
        if let Some(p) = self.pending_revert.as_mut() {
            for b in before {
                if !p.iter().any(|x| x.name == b.name) {
                    p.push(b);
                }
            }
            if risky {
                // (a new risky change gets its own full countdown)
                self.confirm_left = 15;
                self.countdown_gen += 1;
                after(h.sender("Displays"), 1000, M::Countdown(self.countdown_gen));
            }
        } else if risky {
            self.pending_revert = Some(before);
            self.confirm_left = 15;
            self.countdown_gen += 1;
            after(h.sender("Displays"), 1000, M::Countdown(self.countdown_gen));
        }
        if self.pending_revert.is_some() {
            // (live only until Keep: what's on disk stays the last kept)
            self.pending_save = Some(saved);
        } else {
            self.save(&saved);
        }
        self.eval_all(h, &entries);
        self.publish();
    }

    fn keep(&mut self) {
        self.countdown_gen += 1;
        self.pending_revert = None;
        if let Some(saved) = self.pending_save.take() {
            self.save(&saved);
        }
        self.publish();
    }

    fn revert(&mut self, h: &mut Host) {
        self.countdown_gen += 1;
        self.pending_save = None;
        let back = self.pending_revert.take().unwrap_or_default();
        let mut saved = saved_map(&self.saved);
        for b in &back {
            saved.retain(|e| (&e.sel, &e.of) != (&b.key.0, &b.key.1));
            saved.extend(b.saved.clone());
        }
        self.save(&saved);
        let entries: Vec<(String, St)> = back.into_iter().map(|b| (b.name, b.live)).collect();
        self.eval_all(h, &entries);
        self.publish();
    }

    /// Back to what Hyprland picks by itself
    fn reset_all(&mut self, h: &mut Host) {
        // (a change waiting for Keep goes too: at 0 its "go back" wrote the old
        // settings again)
        self.countdown_gen += 1;
        self.pending_revert = None;
        self.pending_save = None;
        self.saved.clear();
        crate::util::config_set("displays.monitors", json!([]));
        // (after a write asked for before it, which would bring the file back)
        tessera_core::cfgfile::FILES.run(|| {
            let _ = std::fs::remove_file(Self::lua_file());
            crate::util::run_async(&["hyprctl", "reload", "config-only"]);
        });
        self.settle_gen += 1;
        after(h.sender("Displays"), 700, M::Settle(self.settle_gen));
        self.publish();
    }

    // ── The lid ──

    /// Hear the lid, on a computer that has one
    fn lid_hear(&mut self, h: &Host) {
        let send = h.sender("Displays");
        let ended = h.sender("Displays");
        self.lid_watch = Some(Watch::start(
            &["gdbus", "monitor", "--system", "--dest", "org.freedesktop.login1", "--object-path", "/org/freedesktop/login1"],
            None,
            move |l| {
                if lid_line(&l) {
                    send(Box::new(M::LidHeard));
                }
            },
            move |_, stopped| {
                if !stopped {
                    ended(Box::new(M::LidWatchEnded));
                }
            },
        ));
    }

    fn lid_read(h: &Host) {
        let send = h.sender("Displays");
        tessera_core::inhibit::lid_closed_then(move |c| send(Box::new(M::Lid(c))));
    }

    /// The built-in display off the desktop while the lid is closed and
    /// another display is on, back when either ends. Only Hyprland is told,
    /// never the settings or monitors.lua, and hypr/tessera/displays.lua turns
    /// it off only beside a display that's on, and puts it back by itself when
    /// the lid opens or that one goes, with the shell gone too
    fn lid_step(&mut self, h: &mut Host) {
        match lid_wants(self.lid, &self.outs, self.lid_away.as_ref().map(|(n, _)| n.as_str())) {
            LidDo::Nothing => {}
            LidDo::Forget => self.lid_away = None,
            LidDo::Off(name) => {
                let Some(m) = self.monitors.iter().find(|m| m.name == name) else { return };
                // (as it is on screen, whatever Settings has saved)
                let now = St { mode: m.mode.clone(), enabled: true, ..self.state_of(m) };
                let sel = key_of(m, &self.monitors).0;
                let on = table(&sel, &St { mirror: mirror_sel(&now.mirror, &self.monitors), ..self.as_turned(&name, &now, &[]) });
                hyprctl_eval(&format!("if TESSERA_LID_CLOSE then TESSERA_LID_CLOSE({}, {on}) end", lua_str(&name)));
                self.lid_away = Some((name, now));
                self.settle(h);
            }
            LidDo::On => {
                self.lid_away = None;
                hyprctl_eval("if TESSERA_LID_OPEN then TESSERA_LID_OPEN() end");
                self.restore_pending = true; // (what was changed meanwhile)
                self.settle(h);
            }
        }
    }

    // ── Turned with the computer ──

    fn turned_save(&self) {
        let (file, text) = (turned_note(), self.turned.as_ref().map(|t| turned_text(t, &session())));
        tessera_core::cfgfile::FILES.run(move || {
            let _ = match text {
                Some(t) => std::fs::write(file, t),
                None => std::fs::remove_file(file),
            };
        });
    }

    /// After a config reload the display is as its rules say again, upright
    fn turn_seen(&mut self) {
        let Some(t) = self.turned.as_mut().filter(|_| self.turn_reloaded) else { return };
        let Some(live) = self.monitors.iter().find(|m| m.name == t.name && m.enabled).map(place_of) else { return };
        if live != t.sent {
            (t.own, t.sent, t.turn) = (live, live, 0);
            self.turn_reloaded = false;
            self.turn_asked = None;
        }
    }

    /// The built-in display as the computer is held. Under a closed lid it
    /// waits; asked for three times without effect, it stays as it is
    fn turn_step(&mut self, h: &mut Host) {
        if self.lid_away.is_some() || (self.turned.is_none() && self.turn == 0) {
            return;
        }
        // (a sandbox's only display is a window: it stands for the built-in one)
        let alone = Self::sandbox() && self.monitors.len() == 1;
        // (really on: beside only virtual displays, `monitors` has one that's off as on)
        let Some(m) = self.monitors.iter().find(|m| (m.built_in || alone) && m.enabled && m.mirror.is_empty() && (Self::sandbox() || is_lit(&self.outs, &m.name))).cloned() else { return };
        let live = place_of(&m);
        let mut t = self.turned.take().filter(|t| t.name == m.name).unwrap_or(Turned { name: m.name.clone(), turn: 0, own: live, sent: live });
        t.turn = self.turn;
        self.turned = Some(t);
        // (its mode as it is now: a cool-down's lower rate stays)
        let own = St { mode: m.mode.clone(), ..self.state_of(&m) };
        let next = self.as_turned(&m.name, &own, &[]);
        let place = Place { x: next.x, y: next.y, transform: next.transform };
        if place == live {
            if let Some(t) = self.turned.as_mut() {
                t.sent = live;
            }
            if self.turn == 0 {
                self.turned = None;
            }
            self.turn_asked = None;
            self.turned_save();
            return;
        }
        let tries = self.turn_asked.filter(|(p, _)| *p == place).map_or(0, |(_, n)| n);
        if tries >= 3 {
            return;
        }
        self.turn_asked = Some((place, tries + 1));
        self.turn_reloaded = false;
        self.eval_all(h, &[(m.name, own)]);
        // (soon: touch and pens follow what's published)
        self.settle_gen += 1;
        after(h.sender("Displays"), 250, M::Settle(self.settle_gen));
    }

    fn settle(&mut self, h: &Host) {
        self.settle_gen += 1;
        after(h.sender("Displays"), 700, M::Settle(self.settle_gen));
    }

    fn identify(&mut self, h: &mut Host) {
        self.identifying = true;
        self.identify_gen += 1;
        after(h.sender("Displays"), 2500, M::IdentifyEnd(self.identify_gen));
        self.publish();
    }

    // ── DisplayFx ──

    fn show(&mut self, list: Vec<Value>, style: &str) {
        let keep: Vec<Value> = self.runs.iter().filter(|r| r["pending"] != true && !list.iter().any(|x| x["screen"] == r["screen"])).cloned().collect();
        self.runs = keep;
        for mut x in list {
            self.serial += 1;
            let mut r = json!({"id": self.serial, "style": style, "reverse": 0, "focus": 0.5, "pending": false});
            if let Value::Object(o) = &mut x {
                for (k, v) in std::mem::take(o) {
                    r[k] = v;
                }
            }
            self.runs.push(r);
        }
        self.publish_fx();
    }

    /// Overlay finished (DisplayConnect tells: displays.finish [id])
    fn finish(&mut self, h: &mut Host, id: i64) {
        let r = self.runs.iter().find(|x| x["id"] == id).cloned();
        self.runs.retain(|x| x["id"] != id);
        if let Some(r) = r {
            if r["role"] == 0 {
                self.handover(h, r["screen"].as_str().unwrap_or(""));
            }
        }
        self.publish_fx();
    }

    fn handover(&mut self, h: &mut Host, screen: &str) {
        if !self.waiting.iter().any(|n| n == screen) {
            return;
        }
        self.waiting.retain(|n| n != screen);
        h.ask("spaces.arrive", json!([screen]));
    }

    fn fx_event(&mut self, h: &mut Host, e: &Raw) {
        let n = e.name.as_str();
        if n != "monitoraddedv2" && n != "monitorremovedv2" {
            return;
        }
        let name = e.data.split(',').nth(1).unwrap_or("").to_string();
        if Self::ignored(&name) {
            return;
        }
        self.hotplug_at = now_ms();
        self.removed_last = n == "monitorremovedv2";
        if n == "monitoraddedv2" {
            self.added.push(name.clone());
        } else {
            self.removed.push(name.clone());
        }
        let style = Self::style(h);
        if style != "off" && self.armed {
            let mut names: Vec<String> = h.st.outputs_now().into_iter().map(|(_, n)| n).filter(|s| *s != name).collect();
            if n == "monitoraddedv2" {
                names.push(name.clone());
            }
            let still = Self::still(h);
            let want: Vec<String> = names.into_iter().filter(|s| !Self::ignored(s) && (*s == name || !still) && !self.runs.iter().any(|r| r["screen"] == *s)).collect();
            for s in want {
                self.serial += 1;
                self.runs.push(json!({"id": self.serial, "screen": s, "role": if s == name {0} else {1}, "edge": 0, "focus": 0.5, "reverse": 0, "style": style, "pending": true}));
            }
            self.publish_fx();
        }
        // The first event is read at once; the rest of a burst once it's quiet
        // for a moment, at most 600 ms on
        let quiet = !self.fx_settle_running && !self.fx_reading && now_ms().saturating_sub(self.burst_at) > 600;
        if quiet {
            self.burst_at = now_ms();
        }
        let interval = if quiet { 0 } else { (600 - now_ms().saturating_sub(self.burst_at) as i64).clamp(0, 150) as u64 };
        self.fx_settle_gen += 1;
        self.fx_settle_running = true;
        after(h.sender("Displays"), interval, M::FxSettle(self.fx_settle_gen));
    }

    fn fx_read(&mut self, h: &mut Host) {
        if self.fx_reading {
            self.fx_read_again = true;
            return;
        }
        self.fx_reading = true;
        let send = h.sender("Displays");
        std::thread::spawn(move || send(Box::new(M::FxRead(hyprctl_json(&["monitors"])))));
    }

    fn happen(&mut self, h: &mut Host, now: Vec<(String, Rect)>) {
        let before = std::mem::replace(&mut self.geometry, now.clone());
        let has = |l: &[(String, Rect)], n: &str| l.iter().any(|(k, _)| k == n);
        let uniq = |v: &[String]| {
            let mut o: Vec<String> = Vec::new();
            for x in v {
                if !o.contains(x) {
                    o.push(x.clone());
                }
            }
            o
        };
        let arrived: Vec<String> = uniq(&self.added).into_iter().filter(|n| has(&now, n) && !has(&before, n)).collect();
        let left: Vec<String> = uniq(&self.removed).into_iter().filter(|n| !has(&now, n) && has(&before, n)).collect();
        // (an event that came while this was being read waits for the next read)
        let more = self.fx_settle_running || self.fx_read_again;
        self.added = if more { self.added.iter().filter(|n| !arrived.contains(n) && !has(&now, n)).cloned().collect() } else { vec![] };
        self.removed = if more { self.removed.iter().filter(|n| !left.contains(n) && has(&now, n)).cloned().collect() } else { vec![] };
        let style = Self::style(h);
        if (arrived.is_empty() && left.is_empty()) || !self.armed {
            if !more {
                self.runs.retain(|r| r["pending"] != true);
                self.publish_fx();
            }
            return;
        }
        let mut list: Vec<Value> = Vec::new();
        let mut side = "";
        let side_of = |edge: i64| if edge == 0 { "left" } else if edge == 2 { "right" } else { "" };
        let old: Vec<(String, Rect)> = now.iter().filter(|(n, _)| !arrived.contains(n)).cloned().collect();
        for n in &arrived {
            let r = now.iter().find(|(k, _)| k == n).map(|(_, r)| *r).unwrap();
            let near = neighbours(r, &old);
            let first = near.first();
            list.push(json!({
                "screen": n, "role": 0, "edge": first.map(|f| f.1.other_edge).unwrap_or(0),
                "focus": first.map(|f| f.1.other_focus).unwrap_or(0.5), "lead": if first.is_some() { lead_for(&style) } else { 0 }
            }));
            for x in &near {
                list.push(json!({"screen": x.0, "role": 1, "edge": x.1.edge, "focus": x.1.focus, "reverse": 0}));
            }
            if let Some(f) = first {
                if side.is_empty() {
                    side = side_of(f.1.edge);
                }
            }
        }
        for n in &left {
            let r = before.iter().find(|(k, _)| k == n).map(|(_, r)| *r).unwrap();
            let near = neighbours(r, &now);
            for x in &near {
                list.push(json!({"screen": x.0, "role": 1, "edge": x.1.edge, "focus": x.1.focus, "reverse": 1}));
            }
            if let Some(f) = near.first() {
                if side.is_empty() {
                    side = side_of(f.1.edge);
                }
            }
        }
        if style != "off" {
            let l = if Self::still(h) { list.iter().filter(|r| r["role"] == 0).cloned().collect() } else { list.clone() };
            self.when_quiet(h, l);
        } else {
            self.runs.retain(|r| r["pending"] != true);
        }
        let screens: Vec<String> = h.st.outputs_now().into_iter().map(|(_, n)| n).collect();
        for n in &arrived {
            if style != "off" && list.iter().any(|r| r["screen"] == *n && r["role"] == 0) && screens.contains(n) {
                self.waiting.push(n.clone());
            } else {
                h.ask("spaces.arrive", json!([n]));
            }
        }
        if !self.waiting.is_empty() {
            self.handover_gen += 1;
            after(h.sender("Displays"), 3500, M::HandoverLimit(self.handover_gen));
        }
        if h.cfg()["displays"]["directionalSound"].as_bool().unwrap_or(true) && !h.cfg().is_null() {
            self.sound(h, !arrived.is_empty(), side);
        }
        self.publish_fx();
    }

    /// The connect / disconnect sound, panned toward the display (your own
    /// sound file, if you picked one, plays as it is)
    fn sound(&self, h: &mut Host, connected: bool, side: &str) {
        let base = if connected { "displays" } else { "displaysOff" };
        let own = h.cfg()["sounds"]["displaysFile"].as_str().is_some_and(|s| !s.is_empty());
        let name = if !side.is_empty() && !own { format!("{base}{}", if side == "left" { "Left" } else { "Right" }) } else { base.to_string() };
        h.ask("sound.play", json!([name]));
    }

    /// A screen that was just added makes the GUI thread wait on the first
    /// frame of each window; the effect starts once that has passed
    fn when_quiet(&mut self, h: &mut Host, list: Vec<Value>) {
        let q = match self.queued.take() {
            Some(q) => {
                let keep: Vec<Value> = q.into_iter().filter(|r| !list.iter().any(|x| x["screen"] == r["screen"])).collect();
                keep.into_iter().chain(list).collect()
            }
            None => list,
        };
        self.queued = Some(q);
        self.quiet_since = now_ms();
        self.last_tick = now_ms();
        self.calm = 0;
        self.quiet_gen += 1;
        after(h.sender("Displays"), 16, M::Quiet(self.quiet_gen));
    }

    fn quiet_tick(&mut self, h: &mut Host) {
        let t = now_ms();
        self.calm = if t - self.last_tick < 30 { self.calm + 1 } else { 0 };
        self.last_tick = t;
        let sync_wait = if Self::sandbox() { 0 } else if self.removed_last { 900 } else { 1800 };
        if (self.calm >= 3 || t - self.quiet_since > 600) && t.saturating_sub(self.hotplug_at) >= sync_wait {
            let list = self.queued.take().unwrap_or_default();
            let style = Self::style(h);
            self.show(list, &style);
        } else {
            after(h.sender("Displays"), 16, M::Quiet(self.quiet_gen));
        }
    }

    /// Settings' Preview buttons and `qs ipc call displays preview liquid left`
    fn preview(&mut self, h: &mut Host, effect: &str, side: &str) {
        let style = Self::style(h);
        let fx = if ["extend", "liquid", "warp"].contains(&effect) { effect.to_string() } else if style != "off" { style } else { "extend".into() };
        let edge: i64 = match side {
            "left" => 0,
            "top" => 1,
            "bottom" => 3,
            _ => 2,
        };
        let focused = h.st.shell.get::<tessera_core::services::hypr::Snapshot>().map(|s| s.focused.clone()).filter(|f| !f.is_empty());
        let screen = focused.or_else(|| h.st.outputs_now().into_iter().next().map(|(_, n)| n)).unwrap_or_default();
        if screen.is_empty() {
            return;
        }
        self.runs.retain(|r| r["screen"] != screen);
        self.serial += 1;
        self.runs.push(json!({"id": self.serial, "screen": screen, "role": 1, "edge": edge, "focus": 0.5, "reverse": 0, "style": fx, "pending": false}));
        self.preview_gen += 1;
        let ms = ((match fx.as_str() { "liquid" => 660.0, "extend" => 260.0, _ => 650.0 }) * Self::motion_scale()).round() as u64;
        after(h.sender("Displays"), ms, M::PreviewNext(self.preview_gen, screen, edge, fx));
        h.ask("sound.play", json!([if edge == 0 { "displaysLeft" } else if edge == 2 { "displaysRight" } else { "displays" }, true]));
        self.publish_fx();
    }
}

impl Service for Displays {
    fn name(&self) -> &'static str {
        "Displays"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["displays", "displayfx"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["displays"]
    }
    fn start(&mut self, h: &mut Host) {
        self.started = true;
        self.saved = Self::cfg_lines(h);
        spawn_hypr_events(&["configreloaded", "monitoraddedv2", "monitorremovedv2"], h.sender("Displays"));
        // (events arrive as Raw; wrap them)
        after(h.sender("Displays"), 5000, M::Armed);
        self.refresh(h);
        self.fx_read(h);
    }
    fn config_changed(&mut self, h: &mut Host) {
        let lines = Self::cfg_lines(h);
        if lines != self.saved {
            self.saved = lines;
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let a = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
        match call.split_once('.').map(|x| x.1).unwrap_or("") {
            "set" => {
                let name = a(0).as_str().unwrap_or("").to_string();
                self.set_many(h, &[json!({"name": name, "changes": a(1)})]);
            }
            "setMany" => {
                let l = a(0).as_array().cloned().unwrap_or_default();
                self.set_many(h, &l);
            }
            "keep" => self.keep(),
            "revert" => self.revert(h),
            "reset" | "resetAll" => self.reset_all(h),
            "identify" => self.identify(h),
            "refresh" => self.refresh(h),
            "preview" => self.preview(h, a(0).as_str().unwrap_or(""), a(1).as_str().unwrap_or("left")),
            // [quarter turns from upright] (rotation.rs)
            "turn" => {
                self.turn = a(0).as_i64().unwrap_or(0).rem_euclid(4);
                self.turn_asked = None;
                if self.loaded {
                    self.turn_step(h);
                }
            }
            "finish" => self.finish(h, a(0).as_i64().unwrap_or(0)),
            other => eprintln!("tessera-ui: displays: no call {other}"),
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        if func == "preview" {
            self.preview(h, args.first().map(String::as_str).unwrap_or(""), args.get(1).map(String::as_str).unwrap_or(""));
        }
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Raw>() {
            Ok(e) => {
                match e.name.as_str() {
                    "configreloaded" | "monitoraddedv2" => {
                        if e.name == "configreloaded" {
                            self.lid_away = None; // (a reload turns it on again: asked for anew)
                            self.turn_reloaded = true;
                        }
                        self.restore_pending = true;
                        self.restore_gen += 1;
                        after(h.sender("Displays"), 500, M::RestoreDelay(self.restore_gen));
                    }
                    "monitorremovedv2" => {
                        self.restore_gen += 1;
                        after(h.sender("Displays"), 500, M::RestoreDelay(self.restore_gen));
                    }
                    _ => {}
                }
                self.fx_event(h, &e);
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Raw(_) => {}
            M::Read(v) => {
                self.reading = false;
                if let Some(list) = v.as_array() {
                    self.monitors = parse(list);
                    self.outs = outs_of(list);
                    if self.outs.iter().any(|o| o.on) {
                        self.lit_tries = 0;
                    }
                    let first = !self.loaded;
                    self.loaded = true;
                    if first {
                        self.turned = turned_from(&std::fs::read_to_string(turned_note()).unwrap_or_default(), &session(), &self.monitors);
                    }
                    self.turn_seen();
                    self.migrate();
                    // (only a laptop has a lid; logind answers on any computer)
                    if first && !Self::sandbox() && self.outs.iter().any(|o| o.built_in) {
                        Self::lid_read(h);
                    }
                    if self.restore_pending {
                        self.restore_pending = false;
                        self.restore(h);
                    } else if first {
                        self.restore(h);
                    } else {
                        // (nothing to put back, but one display has to be on)
                        self.eval_all(h, &[]);
                    }
                    self.lid_step(h);
                    self.turn_step(h);
                    self.publish();
                }
                if self.read_again {
                    self.read_again = false;
                    self.refresh(h);
                }
            }
            M::FxRead(v) => {
                self.fx_reading = false;
                let list = v.as_array().cloned().unwrap_or_default();
                let now: Vec<(String, Rect)> = list
                    .iter()
                    .filter(|m| !Self::ignored(m["name"].as_str().unwrap_or("")) && m["disabled"] != true)
                    .map(|m| (m["name"].as_str().unwrap_or("").to_string(), rect_of(m)))
                    .collect();
                self.happen(h, now);
                if self.fx_read_again {
                    self.fx_read_again = false;
                    self.fx_read(h);
                }
            }
            M::Settle(g) => {
                if g == self.settle_gen {
                    self.refresh(h);
                }
            }
            M::FxSettle(g) => {
                if g == self.fx_settle_gen {
                    self.fx_settle_running = false;
                    self.fx_read(h);
                }
            }
            M::Countdown(g) => {
                if g == self.countdown_gen && self.pending_revert.is_some() {
                    self.confirm_left -= 1;
                    if self.confirm_left <= 0 {
                        self.revert(h);
                    } else {
                        after(h.sender("Displays"), 1000, M::Countdown(g));
                        self.publish();
                    }
                }
            }
            M::IdentifyEnd(g) => {
                if g == self.identify_gen {
                    self.identifying = false;
                    self.publish();
                }
            }
            M::RestoreDelay(g) => {
                if g == self.restore_gen {
                    self.refresh(h);
                    self.fx_read(h);
                }
            }
            M::Quiet(g) => {
                if g == self.quiet_gen && self.queued.is_some() {
                    self.quiet_tick(h);
                }
            }
            M::HandoverLimit(g) => {
                if g == self.handover_gen {
                    for n in self.waiting.clone() {
                        self.handover(h, &n);
                    }
                }
            }
            M::PreviewNext(g, screen, edge, fx) => {
                if g == self.preview_gen {
                    self.runs.retain(|r| r["screen"] != screen);
                    self.serial += 1;
                    self.runs.push(json!({"id": self.serial, "screen": screen, "role": 0, "edge": edge, "focus": 0.5, "reverse": 0, "style": fx, "pending": false}));
                    self.publish_fx();
                }
            }
            M::Armed => self.armed = true,
            M::Lid(c) => {
                if c.is_some() && self.lid_watch.is_none() {
                    self.lid_hear(h);
                }
                let first = self.lid.is_none();
                self.lid = c.or(self.lid);
                if first && c == Some(false) {
                    // (off since before the shell started again, the lid
                    // opened meanwhile: displays.lua knows)
                    hyprctl_eval("if TESSERA_LID_OPEN then TESSERA_LID_OPEN() end");
                }
                if c.is_some() && self.loaded {
                    self.refresh(h);
                }
            }
            M::LidHeard => {
                // (a lid closed and opened again at once changes nothing, and
                // one about to sleep the computer mostly has by then)
                self.lid_gen += 1;
                after(h.sender("Displays"), 800, M::LidSettled(self.lid_gen));
            }
            M::LidSettled(g) => {
                if g == self.lid_gen {
                    Self::lid_read(h);
                }
            }
            M::LidWatchEnded => {
                self.lid_watch = None;
                // (the bus restarted, or gdbus was ended: heard again shortly)
                self.lid_gen += 1;
                after(h.sender("Displays"), 10_000, M::LidSettled(self.lid_gen));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installers_scales_stay_for_displays_with_nothing_saved() {
        let mons = parse(&[json!({"name": "eDP-1", "description": "Panel", "width": 2880, "height": 1800, "refreshRate": 60.0, "scale": 2.0}), json!({"name": "DP-1", "description": "Screen A", "width": 3840, "height": 2160, "refreshRate": 60.0, "scale": 1.5})]);
        let line = |n: &str, s: &str| format!("hl.monitor({{ output = \"{n}\", mode = \"preferred\", position = \"auto\", scale = {s} }})");
        let text = format!("-- Written by the Tessera installer: a scale for each screen.\n{}\n{}\n{}\n", line("eDP-1", "2"), line("DP-1", "1.5"), line("HDMI-A-1", "1.25"));
        let st = St { mode: "2880x1800@60.00".into(), x: 0, y: 0, scale: 1.75, transform: 0, enabled: true, mirror: String::new() };
        // the built-in display saved: its line goes, the others stay, one not connected too
        let map = [Saved { sel: "desc:Panel".into(), of: String::new(), st }];
        let kept = installer_lines(&text, &map, &mons);
        assert_eq!(kept, [line("DP-1", "1.5"), line("HDMI-A-1", "1.25")]);
        // …in front of the saved ones, and through every later save
        let file = file_text(&map, &kept);
        assert!(file.find("DP-1").unwrap() < file.find("desc:Panel").unwrap());
        assert_eq!(installer_lines(&file, &map, &mons), kept);
        // (our own lines are never taken for the installer's)
        assert!(installer_lines(&file_text(&map, &[]), &[], &mons).is_empty());
    }

    #[test]
    fn modes_and_names() {
        let m = parse_modes(&json!(["1920x1080@60.00Hz", "1920x1080@60.00Hz", "2560x1440@144.00Hz", "bad"]));
        assert_eq!(m.len(), 2);
        assert_eq!(m[1]["text"], "2560x1440@144.00");
        assert_eq!(rate_text(59.9512), "59.95");
        assert_eq!(nice_name(&json!({"name": "eDP-1"})), "Built-in display");
        assert_eq!(nice_name(&json!({"name": "DP-1", "make": "Dell", "model": "U2720Q"})), "Dell U2720Q");
        assert_eq!(nice_name(&json!({"name": "DP-1", "make": "Dell", "model": "Dell U27"})), "Dell U27");
        assert_eq!(nice_name(&json!({"name": "DP-2", "model": "0x0000"})), "DP-2");
    }

    #[test]
    fn saved_lines_and_lua() {
        let s = St { mode: "1920x1080@60.00".into(), x: 0, y: 0, scale: 1.5, transform: 1, enabled: true, mirror: String::new() };
        let e = Saved { sel: "desc:Dell U27 1".into(), of: String::new(), st: s.clone() };
        let l = line_of(&e);
        assert_eq!(l, "desc:Dell U27 1\t1920x1080@60.00\t0\t0\t1.5\t1\t1\t");
        assert_eq!(saved_map(&[l]), vec![e]);
        let twin = Saved { sel: "DP-2".into(), of: "Dell U27 1".into(), st: s.clone() };
        assert_eq!(saved_map(&[line_of(&twin)]), vec![twin]);
        assert_eq!(spec("DP-1", &s), "hl.monitor({ output = \"DP-1\", mode = \"1920x1080@60.00\", position = \"0x0\", scale = 1.5, transform = 1, mirror = \"\", disabled = false })");
        let off = St { enabled: false, ..s.clone() };
        assert_eq!(spec("DP-2", &off), "hl.monitor({ output = \"DP-2\", disabled = true })");
        assert!(same(&St { mode: "1920x1080@60".into(), ..s.clone() }, &St { mode: "1920x1080@60.01".into(), ..s.clone() }));
        assert!(!same(&s, &St { scale: 2.0, ..s.clone() }));
    }

    #[test]
    fn arrangement() {
        let a = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let b = Rect { x: 1920.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let r = relation(a, b).unwrap();
        assert_eq!((r.edge, r.other_edge, r.focus, r.other_focus), (2, 0, 0.5, 0.5));
        assert!(relation(a, Rect { x: 100.0, y: 100.0, w: 50.0, h: 50.0 }).is_none());
        let n = neighbours(b, &[("A".into(), a)]);
        assert_eq!(n[0].0, "A");
        assert_eq!(lead_for("liquid"), 620);
    }

    fn st(enabled: bool) -> St {
        St { mode: "1920x1200@60.00".into(), x: 1920, y: 0, scale: 1.25, transform: 0, enabled, mirror: "DP-1".into() }
    }

    #[test]
    fn one_display_always_stays_on() {
        let o = |name: &str, on: bool| Out { name: name.into(), built_in: is_builtin(name), on };
        let off = |n: &str| (n.to_string(), st(false));
        let on = |n: &str| (n.to_string(), st(true));
        // docked, the panel off: as chosen
        assert_eq!(keep_one_on(&[o("eDP-1", true), o("DP-1", true)], &[off("eDP-1")], 0), None);
        assert_eq!(keep_one_on(&[o("eDP-1", false), o("DP-1", true)], &[], 0), None);
        // the external unplugged, or a login without it: the panel
        assert_eq!(keep_one_on(&[o("eDP-1", false)], &[], 0), Some("eDP-1".into()));
        // on again, and the saved "off" about to be put back
        assert_eq!(keep_one_on(&[o("eDP-1", true)], &[off("eDP-1")], 0), Some("eDP-1".into()));
        // both off: the panel first, then the other when it doesn't light
        let both = [o("DP-1", false), o("eDP-1", false)];
        assert_eq!(keep_one_on(&both, &[], 0), Some("eDP-1".into()));
        assert_eq!(keep_one_on(&both, &[], 1), Some("DP-1".into()));
        // no panel (a desktop): the one that's on, else any
        assert_eq!(keep_one_on(&[o("DP-1", false), o("DP-2", true)], &[off("DP-2")], 0), Some("DP-2".into()));
        assert_eq!(keep_one_on(&[o("DP-1", false), o("DP-2", false)], &[], 0), Some("DP-1".into()));
        // one off as another comes on: fine
        assert_eq!(keep_one_on(&[o("DP-1", true), o("DP-2", false)], &[off("DP-1"), on("DP-2")], 0), None);
        // nothing connected
        assert_eq!(keep_one_on(&[], &[], 0), None);
    }

    #[test]
    fn a_display_kept_on_uses_its_saved_settings_but_no_mirror() {
        let s = lit(Some(&st(false)), 0);
        assert!(s.enabled && s.mirror.is_empty() && s.mode == "1920x1200@60.00" && s.scale == 1.25);
        assert_eq!(lit(Some(&st(false)), 1).mode, "preferred");
        assert_eq!(lit(None, 0).mode, "preferred");
    }

    #[test]
    fn hyprlands_stand_in_output_is_no_display() {
        let l = [json!({"name": "eDP-1", "disabled": true, "focused": true}), json!({"name": "FALLBACK", "disabled": false})];
        assert_eq!(outs_of(&l), vec![Out { name: "eDP-1".into(), built_in: true, on: false }]);
    }

    #[test]
    fn a_change_waiting_for_keep_is_what_a_replug_puts_back() {
        let mut d = Displays { saved: vec![line_of(&entry("DP-1", st(false)))], ..Displays::default() };
        assert!(!d.wanted()[0].st.enabled);
        d.pending_save = Some(vec![entry("DP-1", st(true))]);
        assert!(d.wanted()[0].st.enabled);
    }

    fn entry(sel: &str, st: St) -> Saved {
        Saved { sel: sel.into(), of: String::new(), st }
    }
    fn mon(name: &str, description: &str) -> Mon {
        let mut m = parse(&[json!({"name": name, "description": description, "width": 1920, "height": 1200, "refreshRate": 60.0, "scale": 1.0})]).remove(0);
        m.built_in = is_builtin(name);
        m
    }
    fn plain(enabled: bool) -> St {
        St { mirror: String::new(), ..st(enabled) }
    }

    #[test]
    fn scales_are_ones_hyprland_takes() {
        let pc = |s: f64| (s * 100.0).round() as i64;
        let offered = |w, h, now| offered_scales(w, h, now).into_iter().map(pc).collect::<Vec<_>>();
        // whole pixels for every scale offered, on the sizes there are
        for (w, h) in [(1366, 768), (1920, 1080), (1920, 1200), (2256, 1504), (2560, 1440), (2560, 1600), (2880, 1800), (3440, 1440), (3840, 2160), (5120, 1440), (5120, 2880), (800, 1280), (1080, 1920)] {
            for s in offered_scales(w, h, 1.0) {
                assert!((w as f64 / s).fract() == 0.0 && (h as f64 / s).fract() == 0.0, "{w}x{h} at {s}");
                assert_eq!(clean_scale(w, h, s), s, "{w}x{h} at {s}: stays as it is");
            }
        }
        // 1.75 on 1080p isn't one (Hyprland's own answer, then its notice)
        assert!((clean_scale(1920, 1080, 1.75) - 200.0 / 120.0).abs() < 1e-9);
        assert!((clean_scale(2256, 1504, 1.25) - 141.0 / 120.0).abs() < 1e-9);
        assert_eq!(offered(1366, 768, 1.0), [100]); // (nothing larger leaves room)
        assert!(offered(3840, 2160, 1.0).contains(&300), "a sharp 4K laptop");
        assert!(!offered(1920, 1080, 1.0).contains(&300));
        // the one it's at is always there
        assert!(offered(1280, 720, 2.0).contains(&200));
        assert_eq!(clean_scale(0, 0, 1.5), 1.0); // (no mode yet)
    }

    #[test]
    fn another_monitor_on_the_same_port_keeps_its_own_settings() {
        let home = mon("DP-1", "Dell U2720Q AAA");
        let work = mon("DP-1", "LG 27UK BBB");
        let saved = [entry("desc:Dell U2720Q AAA", plain(false))];
        assert_eq!(entry_of(&saved, &home, &[home.clone()]), Some(0));
        assert_eq!(entry_of(&saved, &work, &[work.clone()]), None);
        // the same one on another port
        let moved = mon("HDMI-A-1", "Dell U2720Q AAA");
        assert_eq!(entry_of(&saved, &moved, &[moved.clone()]), Some(0));
    }

    #[test]
    fn settings_from_before_go_to_the_display_there_now() {
        let mons = [mon("eDP-1", "BOE 0x0 1"), mon("DP-1", "Dell U2720Q AAA")];
        // (the built-in one mirrors DP-1; DP-3's display isn't here)
        let old = saved_map(&[line_of(&entry("eDP-1", st(true))), line_of(&entry("DP-1", plain(false))), line_of(&entry("DP-3", plain(true)))]);
        let new = by_identity(&old, &mons).unwrap();
        assert_eq!(new.iter().map(|e| e.sel.as_str()).collect::<Vec<_>>(), ["desc:BOE 0x0 1", "desc:Dell U2720Q AAA", "DP-3"]);
        assert_eq!(new[0].st.mirror, "desc:Dell U2720Q AAA");
        assert_eq!(St { mirror: "DP-1".into(), ..new[0].st.clone() }, old[0].st);
        assert_eq!(new[1].st, old[1].st);
        // done once; and a display with its own doesn't take DP-3's
        assert_eq!(by_identity(&new, &mons), None);
        assert_eq!(by_identity(&new, &[mon("DP-3", "Dell U2720Q AAA")]), None);
    }

    #[test]
    fn two_the_same_are_told_apart_by_connector() {
        let two = [mon("DP-1", "Dell U27"), mon("DP-2", "Dell U27")];
        assert_eq!(key_of(&two[0], &two), ("desc:Dell U27".into(), String::new()));
        assert_eq!(key_of(&two[1], &two), ("DP-2".into(), "Dell U27".into()));
        let saved = [entry("desc:Dell U27", plain(true)), Saved { sel: "DP-2".into(), of: "Dell U27".into(), st: plain(false) }];
        assert_eq!((entry_of(&saved, &two[0], &two), entry_of(&saved, &two[1], &two)), (Some(0), Some(1)));
        // another display on that connector: not its "off"
        let other = mon("DP-2", "LG 27UK");
        assert_eq!(entry_of(&saved, &other, &[other.clone()]), None);
        // …which isn't in the file by connector either; and the last rule wins there
        let t = file_text(&saved, &[]);
        assert!(!t.contains("disabled = true"), "{t}");
        let t = file_text(&[Saved { st: plain(true), ..saved[1].clone() }, saved[0].clone()], &[]);
        assert!(t.find("desc:Dell U27").unwrap() < t.find("\"DP-2\"").unwrap());
        // changing the first tells the second its own again, after it
        let d = Displays { monitors: two.to_vec(), ..Displays::default() };
        assert_eq!(d.rules(&[("DP-1".into(), plain(true))]).iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["desc:Dell U27", "DP-2"]);
    }

    #[test]
    fn the_lid_and_the_built_in_display() {
        let o = |name: &str, on: bool| Out { name: name.into(), built_in: is_builtin(name), on };
        let docked = [o("eDP-1", true), o("DP-1", true)];
        assert_eq!(lid_wants(Some(true), &docked, None), LidDo::Off("eDP-1".into()));
        assert_eq!(lid_wants(Some(false), &docked, None), LidDo::Nothing);
        assert_eq!(lid_wants(None, &docked, None), LidDo::Nothing);
        // asked once, not again and again when Hyprland won't
        assert_eq!(lid_wants(Some(true), &docked, Some("eDP-1")), LidDo::Nothing);
        // never the only one on
        assert_eq!(lid_wants(Some(true), &[o("eDP-1", true)], None), LidDo::Nothing);
        assert_eq!(lid_wants(Some(true), &[o("eDP-1", true), o("DP-1", false)], None), LidDo::Nothing);
        // opened, or the other one gone
        let shut = [o("eDP-1", false), o("DP-1", true)];
        assert_eq!(lid_wants(Some(true), &shut, Some("eDP-1")), LidDo::Nothing);
        assert_eq!(lid_wants(Some(false), &shut, Some("eDP-1")), LidDo::On);
        assert_eq!(lid_wants(Some(true), &shut[..1], Some("eDP-1")), LidDo::On);
        // displays.lua had it back already
        assert_eq!(lid_wants(Some(true), &docked[..1], Some("eDP-1")), LidDo::Forget);
        // one you turned off in Settings stays off
        assert_eq!(lid_wants(Some(false), &shut, None), LidDo::Nothing);
        // a desktop
        assert_eq!(lid_wants(Some(true), &[o("DP-1", true), o("DP-2", true)], None), LidDo::Nothing);
    }

    #[test]
    fn a_closed_lid_is_never_saved_as_off() {
        let mut m = mon("eDP-1", "BOE 0x0 1");
        m.enabled = false;
        let d = Displays { monitors: vec![m.clone()], lid_away: Some(("eDP-1".into(), plain(true))), ..Displays::default() };
        assert_eq!(d.now_of(&m), plain(true));
        assert!(!Displays::default().now_of(&m).enabled);
    }

    #[test]
    fn a_built_in_screen_thats_off_is_never_turned() {
        // beside only a virtual display, the list has the laptop's as on
        let list = [json!({"name": "eDP-1", "disabled": true, "width": 1920, "height": 1080}), json!({"name": "HEADLESS-1", "disabled": false, "width": 1920, "height": 1080, "focused": true})];
        assert!(parse(&list)[0].enabled);
        assert!(!is_lit(&outs_of(&list), "eDP-1"));
        let list = [json!({"name": "eDP-1", "disabled": false, "width": 1920, "height": 1080, "focused": true})];
        assert!(is_lit(&outs_of(&list), "eDP-1"));
    }

    #[test]
    fn turned_on_the_edge_it_shares() {
        let own = Place { x: 0, y: 0, transform: 0 };
        let size = (1536, 960);
        let at = |turn, others: &[(i64, i64, i64, i64)]| turned_place(own, size, turn, others).map(|p| (p.x, p.y, p.transform));
        assert_eq!(at(1, &[]), Some((0, 0, 1)));
        assert_eq!(at(3, &[]), Some((0, 0, 3)));
        assert_eq!(at(2, &[(1536, 0, 1920, 1080)]), Some((0, 0, 2)));
        // a display on the right, left, above and below: still beside it
        assert_eq!(at(1, &[(1536, 0, 1920, 1080)]), Some((576, 0, 1)));
        assert_eq!(at(1, &[(-1920, 0, 1920, 1080)]), Some((0, 0, 1)));
        assert_eq!(at(1, &[(0, -1080, 1920, 1080)]), Some((0, 0, 1)));
        assert_eq!(at(1, &[(0, 960, 1920, 1080)]), Some((0, -576, 1)));
        // one on each side: no place that reaches both
        assert_eq!(at(1, &[(-1920, 0, 1920, 1080), (1536, 0, 1920, 1080)]), None);
        // a panel built in sideways, and a flipped one
        assert_eq!(turned_transform(3, 1), 0);
        assert_eq!(turned_transform(1, 3), 0);
        assert_eq!(turned_transform(5, 1), 6);
        assert_eq!(turned_transform(7, 1), 4);
    }

    #[test]
    fn a_turned_display_is_saved_as_it_stands_upright() {
        let mut m = mon("eDP-1", "BOE 0x0 1");
        (m.x, m.y, m.transform) = (0, 0, 1);
        let t = Turned { name: "eDP-1".into(), turn: 1, own: Place { x: 0, y: 0, transform: 0 }, sent: Place { x: 0, y: 0, transform: 1 } };
        let mut d = Displays { monitors: vec![m.clone()], turned: Some(t.clone()), turn: 1, ..Displays::default() };
        assert_eq!(d.now_of(&m).transform, 0, "saved and compared upright");
        // whatever Hyprland is told about it is turned, by its own rotation too
        let rule = |d: &Displays, transform| d.rules(&[("eDP-1".into(), St { transform, ..d.state_of(&m) })])[0].1.transform;
        assert_eq!(rule(&d, 0), 1);
        assert_eq!(rule(&d, 2), 3);
        // a reload put it upright: that's how it stands
        d.turn_reloaded = true;
        d.turn_seen();
        assert_eq!(d.turned.as_ref().unwrap(), &t, "read before the reload was done: nothing learned");
        d.monitors[0].transform = 3;
        d.turn_seen();
        assert_eq!((d.turned.as_ref().unwrap().own.transform, d.turned.as_ref().unwrap().turn), (3, 0));
    }

    #[test]
    fn a_turned_display_is_known_to_a_shell_started_again() {
        let mut m = mon("eDP-1", "");
        let t = Turned { name: "eDP-1".into(), turn: 1, own: place_of(&m), sent: Place { x: 5, y: 6, transform: 1 } };
        (m.x, m.y, m.transform) = (5, 6, 1);
        let text = turned_text(&t, "abc");
        assert_eq!(turned_from(&text, "abc", &[m.clone()]), Some(t));
        assert_eq!(turned_from(&text, "other", &[m.clone()]), None, "another login");
        m.transform = 0;
        assert_eq!(turned_from(&text, "abc", &[m]), None, "upright since");
        assert_eq!(turned_from("", "abc", &[]), None);
    }

    #[test]
    fn what_logind_says_about_the_lid() {
        assert!(lid_line("/org/freedesktop/login1: org.freedesktop.DBus.Properties.PropertiesChanged ('org.freedesktop.login1.Manager', {'LidClosed': <true>}, @as [])"));
        assert!(lid_line("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)"));
        assert!(!lid_line("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)"));
    }

    #[test]
    fn a_display_showing_something_is_on() {
        let m = |name: &str, extra: Value| {
            let mut v = json!({"name": name, "width": 1920, "height": 1080, "refreshRate": 60.0});
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            v
        };
        // (no "disabled" at all: on)
        assert!(parse(&[m("WAYLAND-1", json!({}))])[0].enabled);
        // disabled but focused: on
        assert!(is_on(&m("WAYLAND-1", json!({"disabled": true, "focused": true}))));
        // the only one, said off: on all the same (it draws this page)
        assert!(parse(&[m("WAYLAND-1", json!({"disabled": true}))])[0].enabled);
        // two, one truly off: kept off
        let two = parse(&[m("DP-1", json!({"disabled": false})), m("DP-2", json!({"disabled": true}))]);
        assert!(two[0].enabled && !two[1].enabled);
    }

    #[test]
    fn logical() {
        let m = Mon { name: "x".into(), description: "".into(), label: "".into(), width: 2560, height: 1440, refresh: 60.0, mode: "2560x1440@60.00".into(), x: 0, y: 0, scale: 2.0, transform: 1, enabled: true, mirror: "".into(), built_in: false, modes: vec![] };
        assert_eq!(logical_size(&m, None), (720, 1280));
    }
}
