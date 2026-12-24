//! Focus.qml: Focus modes: Do Not Disturb, Work, Personal, Sleep and any you
//! add. A mode silences banners except from allowed apps (the notifications
//! surface reads focus.json for that), and can switch the wallpaper and
//! light/dark mode while it's on. Modes run on a schedule or for a while.
//! Modes and the current state live in <config>/focus.json. The menu bar
//! shows it through the shell's state `focus` {on, icon, name, status}.
//! A mode can also turn on by itself (`triggers`: an app in full screen,
//! Game Mode, a Wi-Fi network) and off again when that ends, never over a
//! mode you turned on or off yourself; when Focus ends, one notification
//! says how many it held (Notif's list knows: `notify.focusHeld`).
//! (This is not the focus history: that's focushist.rs.)

use super::hx;
use super::Io;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use tessera_core::host::Host;
use tessera_core::services::calendar as cal;
use tessera_core::services::hypr::Snapshot;
use tessera_core::util::{now_ms, strftime};

fn defaults() -> Vec<Value> {
    let m = |id: &str, name: &str, icon: &str, appearance: &str, from: &str, to: &str, days: Value| {
        json!({"id": id, "name": name, "icon": icon, "allowApps": [], "wallpaper": "", "appearance": appearance, "schedule": {"enabled": false, "from": from, "to": to, "days": days}})
    };
    vec![
        m("dnd", "Do Not Disturb", "moon", "", "22:00", "07:00", json!([0, 1, 2, 3, 4, 5, 6])),
        m("work", "Work", "briefcase", "", "09:00", "17:00", json!([1, 2, 3, 4, 5])),
        m("personal", "Personal", "user", "", "18:00", "22:00", json!([0, 1, 2, 3, 4, 5, 6])),
        m("sleep", "Sleep", "bed", "dark", "22:30", "07:00", json!([0, 1, 2, 3, 4, 5, 6])),
    ]
}

/// "HH:MM" as minutes since midnight (hours kept to 0-23, minutes to 0-59:
/// "25:99" is 23:59, not a time no clock reaches)
pub fn minutes(hhmm: &str) -> i64 {
    let mut p = hhmm.split(':').map(|x| x.trim().parse::<i64>().unwrap_or(0));
    p.next().unwrap_or(0).clamp(0, 23) * 60 + p.next().unwrap_or(0).clamp(0, 59)
}

/// Is a mode's schedule on at this local time? (minutes since midnight, weekday 0 = Sunday)
/// Windows may cross midnight.
pub fn scheduled_at(mode: &Value, now_min: i64, weekday: i64) -> bool {
    let s = &mode["schedule"];
    if s["enabled"] != true {
        return false;
    }
    let days: Vec<i64> = s["days"].as_array().map(|a| a.iter().filter_map(|d| d.as_i64()).collect()).unwrap_or_default();
    let (from, to) = (minutes(s["from"].as_str().unwrap_or("0:0")), minutes(s["to"].as_str().unwrap_or("0:0")));
    // (the same start and end, 00:00 to 00:00: the whole of those days)
    if from == to {
        return days.contains(&weekday);
    }
    if from < to {
        return days.contains(&weekday) && now_min >= from && now_min < to;
    }
    // Overnight: started today after `from`, or yesterday and before `to`
    let yesterday = (weekday + 6) % 7;
    (days.contains(&weekday) && now_min >= from) || (days.contains(&yesterday) && now_min < to)
}

// ── Turning on by itself ────────────────────────────────────────────────────

/// What a mode's triggers look at, read every couple of seconds
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// a window is in real full screen (not maximized) on a space shown now
    pub fullscreen: bool,
    pub game_mode: bool,
    /// the Wi-Fi network joined ("" none)
    pub ssid: String,
}

/// A window fills a screen: full screen proper (Hyprland's 2, or 3 with
/// maximized), on a space some monitor shows, not hidden in a group
pub fn fullscreen_now(s: &Snapshot) -> bool {
    s.clients.iter().any(|c| c.fullscreen & 2 != 0 && !c.hidden && s.active.values().any(|w| *w == c.workspace.id))
}

/// A mode has a trigger set
pub fn has_triggers(m: &Value) -> bool {
    let t = &m["triggers"];
    t["fullscreen"] == true || t["gameMode"] == true || t["ssid"].as_str().is_some_and(|x| !x.trim().is_empty())
}

/// Why a mode would be on by itself now (None: none of its triggers holds)
pub fn triggered(m: &Value, f: &Facts) -> Option<String> {
    let t = &m["triggers"];
    if t["gameMode"] == true && f.game_mode {
        return Some("On during Game Mode".into());
    }
    if t["fullscreen"] == true && f.fullscreen {
        return Some("On while an app is full screen".into());
    }
    let ssid = t["ssid"].as_str().unwrap_or("").trim();
    (!ssid.is_empty() && ssid == f.ssid.trim()).then(|| format!("On while on {ssid}"))
}

/// What the triggers do next
#[derive(Clone, Debug, PartialEq)]
pub enum Auto {
    Stay,
    /// turn this mode on (by itself)
    On(String),
    /// the mode they turned on: its trigger ended
    Off,
}

/// Turn a mode on or off by itself? Only over nothing, or over a mode they
/// turned on: one you turned on (by hand, a rule, its schedule) stays as it
/// is; a mode in `skip` (you turned it off while its trigger held) waits
/// for that trigger to end. The first mode in the list wins.
pub fn auto_step(modes: &[Value], active: &str, source: &str, f: &Facts, skip: &HashSet<String>) -> Auto {
    if !active.is_empty() && source != "auto" {
        return Auto::Stay;
    }
    if !active.is_empty() {
        if modes.iter().any(|m| m["id"] == active && triggered(m, f).is_some()) {
            return Auto::Stay;
        }
    }
    let next = modes.iter().filter(|m| m["id"].as_str().is_some_and(|id| !skip.contains(id))).find(|m| triggered(m, f).is_some());
    match (next.and_then(|m| m["id"].as_str()), active.is_empty()) {
        (Some(id), _) => Auto::On(id.to_string()),
        (None, true) => Auto::Stay,
        (None, false) => Auto::Off,
    }
}

/// "3 notifications arrived during Work" (None when none were held)
pub fn held_text(count: usize, mode: &str) -> Option<String> {
    let mode = if mode.is_empty() { "Focus" } else { mode };
    match count {
        0 => None,
        1 => Some(format!("1 notification arrived during {mode}")),
        n => Some(format!("{n} notifications arrived during {mode}")),
    }
}

fn local_now() -> (i64, i64, i64) {
    let secs = now_ms() / 1000;
    let f = |fmt: &str| strftime(fmt, secs).trim().parse::<i64>().unwrap_or(0);
    (f("%H") * 60 + f("%M"), f("%w"), secs)
}
/// The local time `min` minutes after midnight, `days` days after the day
/// of `secs`, in seconds (mktime: right on the days the clocks change, where
/// "now less the wall-clock hours" is an hour off)
fn local_at(secs: i64, days: i32, min: i64) -> i64 {
    let t = cal::local(secs * 1000);
    cal::make(t.y, t.mo, t.d + days, (min / 60) as i32, (min % 60) as i32, 0) / 1000
}

#[derive(Default)]
pub struct FocusModes {
    modes: Vec<Value>,
    pub active: String,
    /// ms timestamp; 0 = until turned off (or the schedule ends)
    until: i64,
    /// manual | schedule | auto (its triggers)
    source: String,
    /// ms: when Focus came on (kept while one mode follows another; the
    /// held notifications are counted from it)
    since: i64,
    /// why a mode its triggers turned on is on ("On during Game Mode")
    why: String,
    /// modes you turned off while their trigger held: not again until it ends
    auto_skip: HashSet<String>,
    /// the modes whose trigger held at the last look
    auto_now: Vec<String>,
    /// A schedule turned off by hand stays off until its window ends: by
    /// mode id (one number for all modes kept every other mode's schedule
    /// off too; "*" is that old number, read from an older focus.json)
    skip_until: HashMap<String, i64>,
    /// what a mode changed, to put back afterwards
    restore: Value,
    loaded: bool,
    clock24: bool,
    /// the id of the mode Settings last added (RustBridgeNotify's `added`)
    added: String,
}

impl FocusModes {
    fn mode(&self) -> Option<&Value> {
        self.modes.iter().find(|m| m["id"] == self.active.as_str())
    }
    fn on(&self) -> bool {
        self.mode().is_some()
    }
    fn by_id(&self, id: &str) -> Option<Value> {
        self.modes.iter().find(|m| m["id"] == id).cloned()
    }
    fn scheduled_now(m: &Value) -> bool {
        let (min, wd, _) = local_now();
        scheduled_at(m, min, wd)
    }
    fn schedule_end(m: &Value) -> i64 {
        let (_, _, now) = local_now();
        let to = minutes(m["schedule"]["to"].as_str().unwrap_or("0:0"));
        let mut end = local_at(now, 0, to);
        if end <= now {
            end = local_at(now, 1, to);
        }
        end * 1000
    }
    fn until_evening() -> i64 {
        let (_, _, now) = local_now();
        let h: i64 = strftime("%H", now).trim().parse().unwrap_or(0);
        (if h < 19 { local_at(now, 0, 19 * 60) } else { local_at(now, 1, 8 * 60) }) * 1000
    }

    fn fmt_time(&self, ms: i64) -> String {
        strftime(if self.clock24 { "%H:%M" } else { "%-I:%M %p" }, ms / 1000)
    }
    fn fmt_hhmm(&self, hhmm: &str) -> String {
        let (_, _, now) = local_now();
        let t = local_at(now, 0, minutes(hhmm));
        self.fmt_time(t * 1000)
    }
    /// "On until 7:00 PM" style status
    pub fn status(&self) -> String {
        let Some(m) = self.mode() else { return "Off".into() };
        if self.until > 0 {
            format!("On until {}", self.fmt_time(self.until))
        } else if self.source == "auto" {
            if self.why.is_empty() { "On automatically".into() } else { self.why.clone() }
        } else if self.source == "schedule" {
            format!("On until {}", self.fmt_hhmm(m["schedule"]["to"].as_str().unwrap_or("0:0")))
        } else {
            "On".into()
        }
    }

    pub fn publish(&self, h: &mut Host) {
        let m = self.mode().cloned();
        h.set_state("focus.on", json!(m.is_some()));
        h.set_state("focus.icon", json!(m.as_ref().and_then(|m| m["icon"].as_str()).unwrap_or("moon")));
        h.set_state("focus.name", json!(m.as_ref().and_then(|m| m["name"].as_str()).unwrap_or("Focus")));
        h.set_state("focus.status", json!(self.status()));
        // (Control Center's Focus page lists the modes from here; audit #5:
        // nothing published them, so it showed none)
        h.set_state("focus.modes", json!(self.modes));
        h.set_state("focus.active", json!(self.active));
        h.set_state("focus.statusText", json!(self.status()));
    }

    /// Settings → Focus's side (RustBridgeNotify.qml's `focus`)
    pub fn settings_feed(&self) -> Value {
        json!({"on": self.on(), "active": self.active, "statusText": self.status(), "modes": self.modes, "added": self.added})
    }

    // ── effects ──────────────────────────────────────────────────────────────
    /// The mode's look on, and what to put back when it ends. KEEP: the
    /// record from a mode being replaced (your own look, which the config,
    /// with the old mode's writes still queued, no longer says; audit #43)
    fn apply_effects(&mut self, h: &mut Host, m: &Value, keep: Value) {
        let mut r = keep.as_object().cloned().unwrap_or_default();
        if let Some(wp) = m["wallpaper"].as_str().filter(|s| !s.is_empty()) {
            if !r.contains_key("wallpaper") {
                let w = &h.cfg()["wallpaper"];
                r.insert("wallpaper".into(), json!({"path": w["path"], "dynamic": w["dynamic"], "live": w["live"]}));
            }
            h.ask("wallpaper.set", json!([wp]));
        } else if let Some(w) = r.remove("wallpaper") {
            // (the old mode's wallpaper, which this one doesn't set: yours back)
            Self::put_wallpaper(&w);
        }
        if let Some(a) = m["appearance"].as_str().filter(|s| !s.is_empty()) {
            if r.contains_key("appearance") {
                hx::set_cfg("appearance", "mode", json!(a));
            } else {
                let cur = h.cfg()["appearance"]["mode"].clone();
                if cur != a {
                    r.insert("appearance".into(), cur);
                    hx::set_cfg("appearance", "mode", json!(a));
                }
            }
        } else if let Some(a) = r.remove("appearance") {
            hx::set_cfg("appearance", "mode", a);
        }
        self.restore = Value::Object(r);
    }
    fn put_wallpaper(w: &Value) {
        let path = if w.is_string() { w.clone() } else { w["path"].clone() };
        hx::set_cfg("wallpaper", "path", path);
        hx::set_cfg("wallpaper", "dynamic", if w["dynamic"].is_null() { json!("off") } else { w["dynamic"].clone() });
        hx::set_cfg("wallpaper", "live", if w["live"].is_null() { json!("") } else { w["live"].clone() });
    }
    fn undo_effects(&mut self) {
        let r = std::mem::replace(&mut self.restore, json!({}));
        if let Some(w) = r.get("wallpaper") {
            Self::put_wallpaper(w);
        }
        if let Some(a) = r.get("appearance") {
            hx::set_cfg("appearance", "mode", a.clone());
        }
    }

    // ── actions ──────────────────────────────────────────────────────────────
    /// duration_ms: 0 = until turned off; -1 = until this evening (or tomorrow morning)
    pub fn activate(&mut self, h: &mut Host, io: &mut Io, id: &str, duration_ms: i64, from_schedule: bool) {
        self.start(h, io, id, duration_ms, if from_schedule { "schedule" } else { "manual" });
    }
    fn start(&mut self, h: &mut Host, io: &mut Io, id: &str, duration_ms: i64, source: &str) {
        let Some(m) = self.by_id(id) else { return };
        if !self.on() {
            self.since = now_ms();
        }
        let again = self.on() && self.active == id; // same mode, new duration
        // (another mode on: its record of your look is kept, and the new
        // mode's look goes on top; never undone and read back, which read
        // the old mode's look as yours)
        let keep = if self.on() && !again { std::mem::replace(&mut self.restore, json!({})) } else { json!({}) };
        self.active = id.to_string();
        self.source = source.into();
        self.until = if duration_ms > 0 { now_ms() + duration_ms } else if duration_ms == -1 { Self::until_evening() } else { 0 };
        // Re-applying would overwrite what to restore with the mode's own look
        if !again {
            self.apply_effects(h, &m, keep);
        }
        self.changed(h, io);
    }
    /// Off by hand (Quick Settings, the bar, a rule, Settings): a schedule or
    /// a trigger that holds now doesn't turn it straight back on
    pub fn deactivate(&mut self, h: &mut Host, io: &mut Io) {
        if self.on() {
            self.auto_skip.extend(self.auto_now.iter().cloned());
        }
        self.off(h, io);
    }
    fn off(&mut self, h: &mut Host, io: &mut Io) {
        let Some(m) = self.mode().cloned() else { return };
        if self.source == "schedule" || Self::scheduled_now(&m) {
            let id = m["id"].as_str().unwrap_or("").to_string();
            self.skip_until.insert(id, Self::schedule_end(&m));
        }
        self.end(h, io);
    }
    /// Focus is over: the look put back, and what it held said once
    fn end(&mut self, h: &mut Host, io: &mut Io) {
        let name = self.mode().and_then(|m| m["name"].as_str()).unwrap_or("").to_string();
        let since = std::mem::take(&mut self.since);
        self.undo_effects();
        self.active.clear();
        self.until = 0;
        self.source.clear();
        self.why.clear();
        if since > 0 {
            h.ask("notify.focusHeld", json!([name, since]));
        }
        self.changed(h, io);
    }
    pub fn toggle(&mut self, h: &mut Host, io: &mut Io, id: &str) {
        let id = if id.is_empty() { "dnd" } else { id };
        if self.active == id {
            self.deactivate(h, io);
        } else {
            self.activate(h, io, id, 0, false);
        }
    }

    pub fn tick(&mut self, h: &mut Host, io: &mut Io) {
        let now = now_ms();
        if self.on() && self.until > 0 && now >= self.until {
            // (24 Dec: its time ran out, nobody turned it off: a schedule that
            // holds now carries on; it used to be skipped for the whole night)
            if self.mode().is_some_and(Self::scheduled_now) {
                self.until = 0;
                self.source = "schedule".into();
                return self.changed(h, io);
            }
            return self.end(h, io);
        }
        if let Some(m) = self.mode().cloned() {
            if self.source == "schedule" && !Self::scheduled_now(&m) {
                return self.end(h, io);
            }
        } else {
            self.skip_until.retain(|_, until| now < *until);
            let skip = &self.skip_until;
            let skipped = |m: &Value| skip.contains_key("*") || m["id"].as_str().is_some_and(|id| skip.contains_key(id));
            if let Some(id) = self.modes.iter().find(|m| !skipped(m) && Self::scheduled_now(m)).and_then(|m| m["id"].as_str().map(String::from)) {
                self.activate(h, io, &id, 0, true);
            }
        }
        self.publish(h); // (the status text ages)
    }

    /// Any mode with a trigger, or one they turned on (its trigger may have
    /// gone from Settings): the triggers need looking at
    pub fn wants_auto(&self) -> bool {
        self.source == "auto" || !self.auto_skip.is_empty() || self.modes.iter().any(has_triggers)
    }
    /// The triggers, looked at (Wm's shared second, every other one)
    pub fn auto(&mut self, h: &mut Host, io: &mut Io, f: &Facts) {
        self.auto_now = self.modes.iter().filter(|m| triggered(m, f).is_some()).filter_map(|m| m["id"].as_str().map(String::from)).collect();
        let now = &self.auto_now;
        self.auto_skip.retain(|id| now.contains(id));
        match auto_step(&self.modes, &self.active, &self.source, f, &self.auto_skip) {
            Auto::Stay => {}
            Auto::On(id) => {
                self.why = self.by_id(&id).and_then(|m| triggered(&m, f)).unwrap_or_default();
                self.start(h, io, &id, 0, "auto");
            }
            Auto::Off => self.end(h, io),
        }
    }

    /// Edit modes from Settings
    pub fn set_mode(&mut self, h: &mut Host, io: &mut Io, id: &str, patch: &Value) {
        for m in self.modes.iter_mut().filter(|m| m["id"] == id) {
            if let (Some(o), Some(p)) = (m.as_object_mut(), patch.as_object()) {
                for (k, v) in p {
                    o.insert(k.clone(), v.clone());
                }
            }
        }
        self.changed(h, io);
    }
    pub fn add_mode(&mut self, h: &mut Host, io: &mut Io, name: &str) {
        let slug: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let id = format!("{slug}-{}", now_ms());
        self.added = id.clone();
        self.modes.push(json!({"id": id, "name": name, "icon": "circle", "allowApps": [], "wallpaper": "", "appearance": "", "schedule": {"enabled": false, "from": "09:00", "to": "17:00", "days": [1, 2, 3, 4, 5]}}));
        self.changed(h, io);
    }
    /// Undo of remove_mode: the mode comes back as it was (unless one with its id is there)
    pub fn restore_mode(&mut self, h: &mut Host, io: &mut Io, mode: &Value) {
        let Some(id) = mode["id"].as_str() else { return };
        if self.modes.iter().any(|m| m["id"] == id) {
            return;
        }
        self.modes.push(mode.clone());
        self.changed(h, io);
    }
    pub fn remove_mode(&mut self, h: &mut Host, io: &mut Io, id: &str) {
        if self.active == id {
            self.deactivate(h, io);
        }
        self.modes.retain(|m| m["id"] != id);
        self.changed(h, io);
    }

    // ── persistence ──────────────────────────────────────────────────────────
    fn path() -> std::path::PathBuf {
        hx::config_dir().join("focus.json")
    }
    fn changed(&mut self, h: &mut Host, io: &mut Io) {
        self.publish(h);
        if self.loaded {
            io.arm("focus.save", 300);
        }
    }
    pub fn save(&self) {
        let text = serde_json::to_string_pretty(&json!({"modes": self.modes, "active": self.active, "until": self.until, "source": self.source, "since": self.since, "restore": self.restore, "skipScheduleUntil": self.skip_until})).unwrap_or_default();
        let path = Self::path();
        // (on the files lane: in order, waited for on the way out)
        tessera_core::cfgfile::write_later(path, text.into_bytes());
    }
    /// Read the file again (Settings → About restored it)
    pub fn reload(&mut self, h: &mut Host, io: &mut Io) {
        self.modes = defaults();
        let path = Self::path();
        let read = std::fs::read_to_string(&path);
        let missing = matches!(&read, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        let parsed = read.as_ref().ok().map(|s| serde_json::from_str::<Value>(s));
        match parsed {
            Some(Ok(j)) => {
                if let Some(a) = j["modes"].as_array().filter(|a| !a.is_empty()) {
                    self.modes = a.clone();
                }
                self.active = j["active"].as_str().unwrap_or("").into();
                self.until = j["until"].as_f64().unwrap_or(0.0) as i64;
                self.source = j["source"].as_str().unwrap_or("").into();
                self.since = if self.active.is_empty() { 0 } else { j["since"].as_f64().unwrap_or(0.0) as i64 };
                self.restore = if j["restore"].is_object() { j["restore"].clone() } else { json!({}) };
                self.skip_until = skip_of(&j["skipScheduleUntil"]);
                self.loaded = true;
            }
            // Not JSON (half-written, or a slip in a hand edit): kept aside as
            // focus.json.bad and said, not replaced by the defaults in silence
            Some(Err(_)) => {
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                h.ask("island.post", json!([{"kind": "custom", "icon": "moon", "title": "Focus settings couldn't be read", "subtitle": "The defaults are back; the old file is focus.json.bad", "color": tessera_core::theme::accent_hex("orange", h.st.shell.look.dark)}]));
                self.loaded = true;
            }
            // (missing: the defaults, written; unreadable: left as it is and
            // not written over)
            None => {
                self.loaded = missing;
                if missing {
                    self.save();
                }
            }
        }
        self.clock24 = tessera_core::locale::clock24(&h.cfg());
        self.tick(h, io);
    }
    pub fn begin(&mut self, h: &mut Host, io: &mut Io) {
        self.restore = json!({});
        self.reload(h, io);
        io.every("focus.tick", 30000);
    }
    pub fn config_changed(&mut self, h: &mut Host) {
        let c = tessera_core::locale::clock24(&h.cfg());
        if c != self.clock24 {
            self.clock24 = c;
            self.publish(h);
        }
    }

    pub fn ipc(&mut self, h: &mut Host, io: &mut Io, func: &str, args: &[String]) -> Option<String> {
        let id = args.first().map(String::as_str).filter(|s| !s.is_empty()).unwrap_or("dnd").to_string();
        match func {
            "on" => self.activate(h, io, &id, 0, false),
            "off" => self.deactivate(h, io),
            "toggle" => self.toggle(h, io, &id),
            _ => {}
        }
        None
    }
}

/// skipScheduleUntil: {id: ms} (an older file's single number holds for every mode)
fn skip_of(v: &Value) -> HashMap<String, i64> {
    match v {
        Value::Object(o) => o.iter().filter_map(|(k, x)| Some((k.clone(), x.as_f64()? as i64))).collect(),
        Value::Number(n) => n.as_f64().map(|n| n as i64).filter(|n| *n > 0).map(|n| HashMap::from([("*".to_string(), n)])).unwrap_or_default(),
        _ => HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(from: &str, to: &str, days: Value) -> Value {
        json!({"schedule": {"enabled": true, "from": from, "to": to, "days": days}})
    }

    #[test]
    fn a_daytime_window_is_on_between_its_times_on_its_days() {
        let m = mode("09:00", "17:00", json!([1, 2, 3, 4, 5]));
        assert!(scheduled_at(&m, 9 * 60, 1) && scheduled_at(&m, 16 * 60 + 59, 5));
        assert!(!scheduled_at(&m, 17 * 60, 1) && !scheduled_at(&m, 12 * 60, 0));
    }

    #[test]
    fn an_overnight_window_runs_past_midnight() {
        let m = mode("22:00", "07:00", json!([5]));
        assert!(scheduled_at(&m, 23 * 60, 5)); // Friday night
        assert!(scheduled_at(&m, 6 * 60, 6)); // Saturday early morning, started Friday
        assert!(!scheduled_at(&m, 6 * 60, 5)); // Friday early morning: started Thursday
        let off = json!({"schedule": {"enabled": false}});
        assert!(!scheduled_at(&off, 600, 1));
    }

    #[test]
    fn hh_mm_reads_as_minutes() {
        assert_eq!(minutes("22:30"), 1350);
        assert_eq!(minutes("7"), 420);
        // (out of range: kept to a time the clock reaches)
        assert_eq!(minutes("25:99"), 23 * 60 + 59);
        assert_eq!(minutes("-3:-5"), 0);
    }

    #[test]
    fn the_same_start_and_end_is_the_whole_day() {
        let m = mode("00:00", "00:00", json!([2]));
        assert!(scheduled_at(&m, 0, 2) && scheduled_at(&m, 23 * 60 + 59, 2));
        assert!(!scheduled_at(&m, 12 * 60, 3));
    }

    #[test]
    fn skips_are_kept_by_mode() {
        let s = skip_of(&json!({"dnd": 5000, "sleep": 7000}));
        assert_eq!(s.get("dnd"), Some(&5000));
        assert_eq!(s.get("sleep"), Some(&7000));
        // an older file's single number holds for every mode
        assert_eq!(skip_of(&json!(9000)).get("*"), Some(&9000));
        assert!(skip_of(&json!(0)).is_empty() && skip_of(&Value::Null).is_empty());
    }

    #[test]
    fn local_at_is_that_wall_clock_time() {
        let base = cal::make(2026, 2, 29, 12, 0, 0) / 1000; // the day Europe's clocks go forward
        let t = cal::local(local_at(base, 0, 19 * 60) * 1000);
        assert_eq!((t.y, t.mo, t.d), (2026, 2, 29));
        assert_eq!(strftime("%H:%M", local_at(base, 1, 7 * 60)), "07:00");
    }

    fn modes() -> Vec<Value> {
        vec![
            json!({"id": "dnd", "name": "Do Not Disturb"}),
            json!({"id": "game", "name": "Gaming", "triggers": {"gameMode": true, "fullscreen": true}}),
            json!({"id": "office", "name": "Office", "triggers": {"ssid": "Office Net"}}),
        ]
    }
    fn facts(fullscreen: bool, game_mode: bool, ssid: &str) -> Facts {
        Facts { fullscreen, game_mode, ssid: ssid.into() }
    }

    #[test]
    fn triggers_turn_a_mode_on_and_off_again() {
        let (m, none) = (modes(), HashSet::new());
        // nothing on, a trigger holds: on; the first mode in the list wins
        assert_eq!(auto_step(&m, "", "", &facts(true, false, ""), &none), Auto::On("game".into()));
        assert_eq!(auto_step(&m, "", "", &facts(true, false, "Office Net"), &none), Auto::On("game".into()));
        assert_eq!(auto_step(&m, "", "", &facts(false, false, "Office Net"), &none), Auto::On("office".into()));
        assert_eq!(auto_step(&m, "", "", &facts(false, false, "Home"), &none), Auto::Stay);
        // on by itself: stays while it holds, then off (or the next that holds)
        assert_eq!(auto_step(&m, "game", "auto", &facts(false, true, ""), &none), Auto::Stay);
        assert_eq!(auto_step(&m, "game", "auto", &facts(false, false, ""), &none), Auto::Off);
        assert_eq!(auto_step(&m, "game", "auto", &facts(false, false, "Office Net"), &none), Auto::On("office".into()));
        // a mode with no triggers is never turned on by them
        assert_eq!(triggered(&m[0], &facts(true, true, "Office Net")), None);
    }

    #[test]
    fn triggers_never_override_what_you_did() {
        let (m, none) = (modes(), HashSet::new());
        // a mode you (a rule, its schedule) turned on stays, whatever holds
        for src in ["manual", "schedule"] {
            assert_eq!(auto_step(&m, "dnd", src, &facts(true, true, ""), &none), Auto::Stay);
            assert_eq!(auto_step(&m, "game", src, &facts(false, false, ""), &none), Auto::Stay);
        }
        // turned off by hand while its trigger held: not again until it ends
        let skip: HashSet<String> = ["game".to_string()].into();
        assert_eq!(auto_step(&m, "", "", &facts(true, false, ""), &skip), Auto::Stay);
        assert_eq!(auto_step(&m, "", "", &facts(true, false, "Office Net"), &skip), Auto::On("office".into()));
    }

    #[test]
    fn what_holds_and_why() {
        let m = modes();
        assert_eq!(triggered(&m[1], &facts(false, true, "")).as_deref(), Some("On during Game Mode"));
        assert_eq!(triggered(&m[1], &facts(true, false, "")).as_deref(), Some("On while an app is full screen"));
        assert_eq!(triggered(&m[2], &facts(false, false, " Office Net ")).as_deref(), Some("On while on Office Net"));
        // (the name exactly: another network, or none, isn't it)
        assert_eq!(triggered(&m[2], &facts(false, false, "office net")), None);
        assert_eq!(triggered(&m[2], &facts(false, false, "")), None);
        assert!(has_triggers(&m[1]) && has_triggers(&m[2]) && !has_triggers(&m[0]));
        assert!(!has_triggers(&json!({"triggers": {"fullscreen": false, "gameMode": false, "ssid": "  "}})));
    }

    #[test]
    fn full_screen_is_a_shown_window_in_real_full_screen() {
        use tessera_core::services::hypr::{Client, WsRef};
        let win = |ws: i32, fullscreen: u8, hidden: bool| Client { workspace: WsRef { id: ws }, fullscreen, hidden, ..Default::default() };
        let mut s = Snapshot::default();
        s.active.insert("DP-1".into(), 1);
        s.active.insert("HDMI-A-1".into(), 4);
        s.clients = vec![win(1, 1, false)];
        assert!(!fullscreen_now(&s)); // maximized isn't full screen
        s.clients = vec![win(4, 2, false)];
        assert!(fullscreen_now(&s)); // on the other monitor's space: still shown
        s.clients = vec![win(2, 2, false), win(1, 3, true)];
        assert!(!fullscreen_now(&s)); // a space not shown, or hidden in a group
        s.clients = vec![win(1, 3, false)];
        assert!(fullscreen_now(&s));
    }

    #[test]
    fn the_held_count_said_once() {
        assert_eq!(held_text(0, "Work"), None);
        assert_eq!(held_text(1, "Work").as_deref(), Some("1 notification arrived during Work"));
        assert_eq!(held_text(12, "Sleep").as_deref(), Some("12 notifications arrived during Sleep"));
        assert_eq!(held_text(2, "").as_deref(), Some("2 notifications arrived during Focus"));
    }
}
