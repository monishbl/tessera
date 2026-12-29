//! Drawing tablets without a screen (Settings → Mouse & Trackpad → Drawing
//! tablet, 30 Dec): which display one draws on, how much of it is used, the
//! left hand, and moving the pointer as a mouse does. Hyprland's per-device
//! options (hl.device: output, active_area_*, left_handed, relative_input;
//! InputManager::setTabletConfigs, 0.56 and 0.57). The area is in millimetres
//! and `output` "" is every display, "current" the focused one.
//!
//! Kept per tablet by name (tablet.devices in config.json); one never touched
//! in Settings is left to Hyprland. Pens built into a screen are touch.rs's,
//! and pen displays (libwacom's IntegratedIn) and tablets your custom.lua
//! sets are left alone. An area once given can't be taken back in Hyprland
//! (a size of 0 is skipped), so the whole tablet is its full size.
//! Pen buttons: Hyprland has no setting for them (only the eraser button's).
//! Part of the Mouse service, which reads the devices.

use super::common::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// What the system knows of a tablet, by Hyprland's name for it
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub label: String,
    /// its surface in millimetres (0: not known)
    pub size: (f64, f64),
    /// libinput can turn it for the left hand (libwacom's Reversible)
    pub turns: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tablets(pub BTreeMap<String, Info>);

/// How a kernel's input device is told apart
#[derive(Clone, Debug, Default)]
pub struct Id {
    pub name: String,
    pub bus: String,
    pub vendor: String,
    pub product: String,
    pub uniq: String,
}

/// libwacom's word on a device: (on a screen, turns for the left hand). The
/// same ids are many tablets (Huion), so a match by name or firmware goes
/// before one by ids alone; None: not in it
pub fn known(db: &[String], id: &Id) -> Option<(bool, bool)> {
    let bus = match id.bus.trim_start_matches('0') {
        "3" => "usb",
        "5" => "bluetooth",
        "18" => "i2c",
        _ => "serial",
    };
    let hex = |s: &str| u32::from_str_radix(s.trim(), 16).ok();
    let mut best: Option<(i32, &String)> = None;
    for t in db {
        let line = t.lines().find_map(|l| l.strip_prefix("DeviceMatch=")).unwrap_or("");
        for m in line.split(';').filter(|m| !m.is_empty()) {
            // (older files have usb:056a:0315)
            let f: Vec<&str> = if m.contains('|') { m.split('|').collect() } else { m.splitn(4, ':').collect() };
            if f.len() < 3 || f[0] != bus || hex(f[1]) != hex(&id.vendor) || hex(f[2]) != hex(&id.product) {
                continue;
            }
            let (name, fw) = (f.get(3).copied().unwrap_or(""), f.get(4).copied().unwrap_or(""));
            if !name.is_empty() && name != id.name || !fw.is_empty() && !id.uniq.starts_with(fw) {
                continue;
            }
            let score = 2 * !fw.is_empty() as i32 + !name.is_empty() as i32;
            if best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((score, t));
            }
        }
    }
    let t = best?.1;
    let has = |k: &str, v: &str| t.lines().any(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')).is_some_and(|r| r.split(';').any(|x| x.trim().eq_ignore_ascii_case(v))));
    Some((has("IntegratedIn", "Display"), has("Reversible", "true")))
}

/// "Wacom Intuos Pro M Pen" → "Wacom Intuos Pro M"
fn label(name: &str) -> String {
    let n = name.trim();
    n.strip_suffix(" Pen").or_else(|| n.strip_suffix(" Stylus")).unwrap_or(n).to_string()
}

impl Tablets {
    /// One input device and its udev record; `db` is libwacom's, read only
    /// when there's a tablet
    pub fn add(&mut self, id: &Id, record: &str, db: &mut dyn FnMut() -> Vec<String>) {
        let get = |k: &str| record.lines().find_map(|l| l.trim().strip_prefix("E:")?.strip_prefix(k)?.strip_prefix('=').map(String::from));
        let is = |k: &str| get(k).as_deref() == Some("1");
        if !is("ID_INPUT_TABLET") || is("ID_INPUT_TABLET_PAD") {
            return;
        }
        // (a pen built into this computer's screen is touch.rs's)
        let mut in_a_screen = super::touch::Kinds::default();
        in_a_screen.add("x", record, &id.bus);
        let (screen, turns) = known(&db(), id).unwrap_or_default();
        if !in_a_screen.0.is_empty() || screen {
            return;
        }
        let mm = |k: &str| get(k).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0).unwrap_or(0.0);
        let size = (mm("ID_INPUT_WIDTH_MM"), mm("ID_INPUT_HEIGHT_MM"));
        let size = if size.0 > 0.0 && size.1 > 0.0 { size } else { (0.0, 0.0) };
        self.0.insert(super::mouse::hypr_name(&id.name), Info { label: label(&id.name), size, turns });
    }

    pub fn of(&self, name: &str) -> Option<&Info> {
        self.0.get(name).or_else(|| self.0.get(super::touch::unnumbered(name)?))
    }
}

/// libwacom's tablets (a small folder; nothing when it isn't there)
pub fn database(dir: &Path) -> Vec<String> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "tablet"));
    files.filter_map(|p| std::fs::read_to_string(p).ok()).collect()
}

/// One tablet's settings
#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    /// "all", "focused", or a display's description
    pub display: String,
    /// how much of the tablet is used, in percent of its width and height
    pub area: f64,
    pub keep: bool,
    pub left: bool,
    pub relative: bool,
}

impl Set {
    pub fn of(v: &Value) -> Set {
        Set {
            display: v["display"].as_str().filter(|s| !s.is_empty()).unwrap_or("all").into(),
            area: v["area"].as_f64().unwrap_or(100.0).clamp(20.0, 100.0),
            keep: v["keepProportions"].as_bool().unwrap_or(false),
            left: v["leftHanded"].as_bool().unwrap_or(false),
            relative: v["relative"].as_bool().unwrap_or(false),
        }
    }
}

/// The part of a tablet that's used, in the middle: (x, y, w, h) in mm.
/// `shape`: the drawn-on part's width by height, to keep its proportions
pub fn area(size: (f64, f64), percent: f64, shape: Option<f64>) -> (f64, f64, f64, f64) {
    let (mut w, mut h) = size;
    if let Some(a) = shape.filter(|a| a.is_finite() && *a > 0.0) {
        if w / h > a {
            w = h * a;
        } else {
            h = w / a;
        }
    }
    let (w, h) = (w * percent / 100.0, h * percent / 100.0);
    ((size.0 - w) / 2.0, (size.1 - h) / 2.0, w, h)
}

/// The display a tablet draws on: its name for Hyprland, and its shape. A
/// display that isn't here now is every display, until it's back
fn target(set: &Set, monitors: &Value, focused: &str) -> (String, Option<f64>) {
    let on: Vec<&Value> = monitors.as_array().into_iter().flatten().filter(|m| m["enabled"] == true && m["mirror"].as_str().unwrap_or("").is_empty()).collect();
    let n = |m: &Value, k: &str| m[k].as_f64().unwrap_or(0.0);
    let shape = |m: &Value| (n(m, "lw") > 0.0 && n(m, "lh") > 0.0).then(|| n(m, "lw") / n(m, "lh"));
    let everywhere = || {
        let edge = |f: &dyn Fn(&Value) -> f64, max: bool| on.iter().map(|m| f(m)).fold(None, |a: Option<f64>, v| Some(a.map_or(v, |a| if max { a.max(v) } else { a.min(v) }))).unwrap_or(0.0);
        let w = edge(&|m| n(m, "x") + n(m, "lw"), true) - edge(&|m| n(m, "x"), false);
        let h = edge(&|m| n(m, "y") + n(m, "lh"), true) - edge(&|m| n(m, "y"), false);
        (String::new(), (w > 0.0 && h > 0.0).then(|| w / h))
    };
    match set.display.as_str() {
        "all" => everywhere(),
        "focused" => ("current".into(), on.iter().find(|m| m["name"] == focused).or_else(|| on.first()).and_then(|m| shape(m))),
        d => on.iter().find(|m| m["description"] == d).map_or_else(everywhere, |m| (m["name"].as_str().unwrap_or("").into(), shape(m))),
    }
}

/// The Lua for one tablet
pub fn lua(name: &str, info: &Info, set: &Set, monitors: &Value, focused: &str) -> String {
    let (output, shape) = target(set, monitors, focused);
    let mut l = format!("hl.device({{ name = \"{}\", output = \"{}\", relative_input = {}, left_handed = {}", super::mouse::lua_str(name), super::mouse::lua_str(&output), set.relative, set.left && info.turns);
    if info.size.0 > 0.0 {
        let (x, y, w, h) = area(info.size, set.area, shape.filter(|_| set.keep));
        l += &format!(", active_area_position = {{ {x:.1}, {y:.1} }}, active_area_size = {{ {w:.1}, {h:.1} }}");
    }
    l + " })\n"
}

/// custom.lua has a word on this tablet, or on tablets
pub fn yours(custom: &str, name: &str) -> bool {
    custom.lines().filter(|l| !l.trim_start().starts_with("--")).any(|l| l.contains("tablet") || l.contains(name))
}

#[derive(Default)]
pub struct Tablet {
    /// the ones connected: Hyprland's names, and what's known of them
    here: Vec<(String, Info)>,
    settings: Value,
    focused: String,
    displays: u64,
    sent: BTreeMap<String, String>,
}

impl Tablet {
    pub fn devices(&mut self, d: &Value, known: &Tablets) {
        let names = d["tablets"].as_array().into_iter().flatten().filter(|t| t["type"].is_null()).filter_map(|t| t["name"].as_str());
        let here: Vec<(String, Info)> = names.filter_map(|n| known.of(n).map(|i| (n.to_string(), i.clone()))).collect();
        // (the display in use, until its event says otherwise)
        if self.focused.is_empty() {
            self.focused = d["focused"].as_str().unwrap_or("").into();
        }
        if here != self.here {
            // (one plugged in again is new to Hyprland)
            self.sent.retain(|n, _| here.iter().any(|h| h.0 == *n) && self.here.iter().any(|h| h.0 == *n));
            self.here = here;
            self.apply(false);
        }
    }

    pub fn settings(&mut self, cfg: &Value) {
        if cfg["tablet"]["devices"] != self.settings {
            self.settings = cfg["tablet"]["devices"].clone();
            self.apply(false);
        }
    }

    pub fn focus(&mut self, monitor: &str) {
        if monitor != self.focused {
            self.focused = monitor.into();
            self.apply(false);
        }
    }

    pub fn displays_changed(&mut self) {
        let g = crate::bus::generation_of("displays");
        if g != self.displays {
            self.displays = g;
            self.apply(false);
        }
    }

    /// The settings are kept under the name without Hyprland's number
    fn key<'a>(&self, name: &'a str) -> &'a str {
        super::touch::unnumbered(name).filter(|b| self.settings.get(*b).is_some()).unwrap_or(name)
    }

    fn custom() -> String {
        std::fs::read_to_string(tessera_core::util::xdg("XDG_CONFIG_HOME", ".config").join("hypr/custom.lua")).unwrap_or_default()
    }

    /// again: even when nothing changed (a config reload dropped it)
    pub fn apply(&mut self, again: bool) {
        if self.here.is_empty() {
            return;
        }
        let (custom, monitors) = (Self::custom(), crate::bus::field("displays", "monitors"));
        let mut out = String::new();
        for (name, info) in &self.here {
            let set = &self.settings[self.key(name)];
            // (never set here, nor put back to nothing just now: Hyprland's)
            if yours(&custom, name) || !set.is_object() && !self.sent.contains_key(name) {
                continue;
            }
            let l = lua(name, info, &Set::of(set), &monitors, &self.focused);
            if again || self.sent.get(name) != Some(&l) {
                out += &l;
                self.sent.insert(name.clone(), l);
            }
        }
        if !out.is_empty() {
            hyprctl_eval(&out);
        }
    }

    /// For Settings
    pub fn list(&self) -> Value {
        if self.here.is_empty() {
            return json!([]);
        }
        let custom = Self::custom();
        self.here.iter().map(|(n, i)| json!({"name": self.key(n), "label": i.label, "sized": i.size.0 > 0.0, "turns": i.turns, "yours": yours(&custom, n)})).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTUOS: &str = "[Device]\nName=Wacom Intuos Pro M\nDeviceMatch=usb|056a|0315;\nIntegratedIn=\n[Features]\nReversible=true\n";
    const CINTIQ: &str = "[Device]\nDeviceMatch=usb:056a:0304;\nIntegratedIn=Display\n[Features]\nReversible=false\n";
    const HUION: &str = "[Device]\nDeviceMatch=usb|256c|006e|HUION 420 Pen;\nIntegratedIn=\n[Features]\nReversible=true\n";
    const KAMVAS: &str = "[Device]\nDeviceMatch=usb|256c|006e||HUION_T166;\nIntegratedIn=Display;\n";

    fn id(bus: &str, vendor: &str, product: &str, name: &str, uniq: &str) -> Id {
        Id { name: name.into(), bus: bus.into(), vendor: vendor.into(), product: product.into(), uniq: uniq.into() }
    }
    fn db() -> Vec<String> {
        [INTUOS, CINTIQ, HUION, KAMVAS].map(String::from).to_vec()
    }
    const PEN: &str = "E:ID_INPUT=1\nE:ID_INPUT_TABLET=1\nE:ID_INPUT_WIDTH_MM=224\nE:ID_INPUT_HEIGHT_MM=140\nE:ID_INTEGRATION=external\n";

    fn found() -> Tablets {
        let mut t = Tablets::default();
        let intuos = id("0003", "056a", "0315", "Wacom Intuos Pro M Pen", "");
        t.add(&intuos, PEN, &mut db);
        t.add(&id("0003", "056a", "0315", "Wacom Intuos Pro M Pad", ""), "E:ID_INPUT_TABLET=1\nE:ID_INPUT_TABLET_PAD=1\n", &mut db);
        t.add(&id("0003", "056a", "0304", "Wacom Cintiq Pen", ""), PEN, &mut db);
        t.add(&id("0018", "2d1f", "0001", "Built-in Pen", ""), "E:ID_INPUT_TABLET=1\n", &mut db);
        t.add(&id("0003", "28bd", "0909", "XP-Pen Deco", ""), "E:ID_INPUT_TABLET=1\n", &mut db);
        t.add(&id("0003", "046d", "c077", "Mouse", ""), "E:ID_INPUT_MOUSE=1\n", &mut || panic!("libwacom read for a mouse"));
        t
    }

    #[test]
    fn only_tablets_without_a_screen() {
        let t = found();
        assert_eq!(t.0.keys().collect::<Vec<_>>(), ["wacom-intuos-pro-m-pen", "xp-pen-deco"]);
        assert_eq!(t.of("wacom-intuos-pro-m-pen-1"), Some(&Info { label: "Wacom Intuos Pro M".into(), size: (224.0, 140.0), turns: true }));
        // (not in libwacom, no size: still a tablet)
        assert_eq!(t.of("xp-pen-deco"), Some(&Info { label: "XP-Pen Deco".into(), ..Default::default() }));
    }

    #[test]
    fn one_id_for_many_tablets() {
        let k = |name: &str, uniq: &str| known(&db(), &id("0003", "256c", "006e", name, uniq));
        assert_eq!(k("HUION 420 Pen", ""), Some((false, true)));
        assert_eq!(k("Tablet Monitor Pen", "HUION_T166_200101"), Some((true, false)));
        assert_eq!(k("Another", ""), None);
        assert_eq!(known(&[], &id("0003", "056a", "0315", "x", "")), None);
    }

    fn mons() -> Value {
        json!([{"name": "DP-1", "description": "Maker One", "enabled": true, "mirror": "", "x": 0, "y": 0, "lw": 1920, "lh": 1080},
               {"name": "DP-2", "description": "Maker Two", "enabled": true, "mirror": "", "x": 1920, "y": 0, "lw": 1080, "lh": 1920},
               {"name": "DP-3", "description": "Maker Off", "enabled": false, "x": 0, "y": 5000, "lw": 100, "lh": 100}])
    }

    #[test]
    fn the_lua() {
        let t = found();
        let i = t.of("wacom-intuos-pro-m-pen").unwrap();
        let l = |v: Value| lua("wacom-intuos-pro-m-pen", i, &Set::of(&v), &mons(), "DP-2");
        // the whole tablet is its full size: 0 would keep the area before
        assert_eq!(l(json!({})), "hl.device({ name = \"wacom-intuos-pro-m-pen\", output = \"\", relative_input = false, left_handed = false, active_area_position = { 0.0, 0.0 }, active_area_size = { 224.0, 140.0 } })\n");
        let one = l(json!({"display": "Maker One", "keepProportions": true, "leftHanded": true, "area": 50}));
        assert!(one.contains("output = \"DP-1\"") && one.contains("left_handed = true"), "{one}");
        assert!(one.contains("active_area_position = { 56.0, 38.5 }, active_area_size = { 112.0, 63.0 }"), "{one}");
        // the focused one, upright
        let f = l(json!({"display": "focused", "keepProportions": true}));
        assert!(f.contains("output = \"current\"") && f.contains("active_area_size = { 78.8, 140.0 }"), "{f}");
        // one that isn't connected, or is off: every display
        for d in ["Gone", "Maker Off"] {
            assert!(l(json!({"display": d})).contains("output = \"\""));
        }
        // no size known: no area; can't turn: not turned
        let x = lua("xp", t.of("xp-pen-deco").unwrap(), &Set::of(&json!({"leftHanded": true, "area": 50, "relative": true})), &Value::Null, "");
        assert_eq!(x, "hl.device({ name = \"xp\", output = \"\", relative_input = true, left_handed = false })\n");
        assert_eq!(Set::of(&json!({"area": 1, "display": ""})), Set { display: "all".into(), area: 20.0, keep: false, left: false, relative: false });
    }

    #[test]
    fn plugged_in_again_and_yours() {
        let d = json!({"tablets": [{"address": "0x1", "type": "tabletPad", "belongsTo": {}}, {"name": "wacom-intuos-pro-m-pen"}, {"type": "tabletTool", "address": "0x2"}, {"name": "built-in-pen"}]});
        let mut t = Tablet::default();
        t.devices(&d, &found());
        assert_eq!(t.here.len(), 1);
        assert!(t.sent.is_empty()); // (never set: left to Hyprland)
        t.settings = json!({"wacom-intuos-pro-m-pen": {"relative": true}});
        assert_eq!((t.key("wacom-intuos-pro-m-pen-1"), t.key("other-1")), ("wacom-intuos-pro-m-pen", "other-1"));
        t.sent.insert("wacom-intuos-pro-m-pen".into(), "x".into());
        t.devices(&json!({"tablets": []}), &found());
        assert!(t.here.is_empty() && t.sent.is_empty());
        assert!(yours("hl.device({ name = \"wacom-intuos-pro-m-pen\" })", "wacom-intuos-pro-m-pen") && yours("input = { tablet = { left_handed = true } }", "x"));
        assert!(!yours("-- tablet\nhl.bind()", "x"));
    }
}
