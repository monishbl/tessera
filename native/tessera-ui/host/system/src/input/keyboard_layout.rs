//! Active keyboard layout of the main keyboard, and switching between
//! layouts, replacing shell/services/KeyboardLayout.qml. Says the menu bar's
//! `keyboard` state ({multiple, short, name}) and publishes bus
//! "keyboardlayout" {name, layouts, variants, multiple, short} (Live Text
//! reads the variants). Call "keyboardlayout.next" (`hyprctl switchxkblayout
//! all next`).
//!
//! Settings → Keyboard's list (24 Dec): `keyboardlayout.set [["us", "de:nodeadkeys"]]`
//! tries a list out at once, and puts the old one back after 20 s unless
//! `.keep` comes (`.undo`: now). Only a kept one is written
//! (<config dir>/keyboard-layouts.lua, which hyprland.lua loads after the
//! system's), so a layout nobody could type with never outlives the wait. The
//! layout the login screen uses stays in the list: the password is typed
//! with it there, and the lock screen, which has no switch of its own, comes
//! up with it too (then back to the one you were using).

use super::common::*;
use serde_json::{json, Value};
use std::any::Any;
use tessera_core::host::{Host, Service};

/// "English (US)" -> "EN"; else the first layout code, upper case
pub fn short(name: &str, layouts: &[String]) -> String {
    let n = name.to_lowercase();
    let b = n.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_lowercase() && b[1].is_ascii_lowercase() {
        n[..2].to_uppercase()
    } else {
        layouts.first().cloned().unwrap_or_default().to_uppercase()
    }
}

/// With several layouts, the active one's code ("US", "GB", "UA": English (US)
/// and English (UK) both read "EN" by name), with its variant when two share
/// a code; None when the index isn't known (then `short` by the name)
pub fn short_of(index: Option<usize>, layouts: &[String], variants: &[String]) -> Option<String> {
    let i = index?;
    let code = layouts.get(i)?;
    if layouts.len() < 2 || code.is_empty() {
        return None;
    }
    let var = variants.get(i).map(String::as_str).unwrap_or("");
    let shared = layouts.iter().filter(|l| *l == code).count() > 1;
    Some(if shared && !var.is_empty() { format!("{}-{}", code.to_uppercase(), var.chars().take(3).collect::<String>().to_uppercase()) } else { code.to_uppercase() })
}

/// The main keyboard's active_layout_index from `hyprctl -j devices`
pub fn active_index(devices: &Value) -> Option<usize> {
    let kbs = devices["keyboards"].as_array()?;
    let main = kbs.iter().find(|k| k["main"] == true).or_else(|| kbs.first())?;
    main["active_layout_index"].as_u64().map(|i| i as usize)
}

/// Every keyboard as Hyprland has it now: (its name, its address: the same
/// keyboard plugged in again is a new one)
pub fn keyboards(devices: &Value) -> std::collections::HashSet<(String, String)> {
    let s = |k: &Value, f: &str| k[f].as_str().unwrap_or("").to_string();
    devices["keyboards"].as_array().map(|a| a.iter().map(|k| (s(k, "name"), s(k, "address"))).collect()).unwrap_or_default()
}

/// The keyboards plugged in since `before`, whose layout isn't the one in use:
/// Hyprland starts each on the first of the list (29 Dec: a second keyboard
/// typed Russian while the first typed English, on the lock screen too, which
/// shows no layout). Not a program's own (it brings its keymap with it).
pub fn catch_up(before: &std::collections::HashSet<(String, String)>, active: usize, devices: &Value) -> Vec<String> {
    devices["keyboards"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|k| {
            let id = (k["name"].as_str().unwrap_or("").to_string(), k["address"].as_str().unwrap_or("").to_string());
            !before.contains(&id) && !id.0.is_empty() && !id.0.contains("virtual")
        })
        .filter(|k| k["active_layout_index"].as_u64().is_some_and(|i| i as usize != active) && k["layout"].as_str().unwrap_or("").split(',').filter(|l| !l.is_empty()).count() > active)
        .filter_map(|k| k["name"].as_str().map(String::from))
        .collect()
}

/// The main keyboard's (active keymap, layouts, variants) from `hyprctl -j devices`
pub fn parse(devices: &Value) -> Option<(String, Vec<String>, Vec<String>)> {
    let kbs = devices["keyboards"].as_array()?;
    let main = kbs.iter().find(|k| k["main"] == true).or_else(|| kbs.first())?;
    let name = main["active_keymap"].as_str().unwrap_or("").to_string();
    let names: Vec<&str> = main["layout"].as_str().unwrap_or("").split(',').collect();
    let vars: Vec<&str> = main["variant"].as_str().unwrap_or("").split(',').collect();
    let layouts = names.iter().filter(|x| !x.is_empty()).map(|x| x.to_string()).collect();
    let variants = names.iter().enumerate().filter(|(_, n)| !n.is_empty()).map(|(i, _)| vars.get(i).unwrap_or(&"").to_string()).collect();
    Some((name, layouts, variants))
}

/// How long a list is tried before the old one comes back
const TRY_SECS: i64 = 20;
/// xkb has room for four
const MOST: usize = 4;

/// "de" and "nodeadkeys" → "de:nodeadkeys"
pub fn codes(layouts: &[String], variants: &[String]) -> Vec<String> {
    layouts.iter().enumerate().map(|(i, l)| variants.get(i).filter(|v| !v.is_empty()).map_or_else(|| l.clone(), |v| format!("{l}:{v}"))).collect()
}

/// The Lua that sets a list of layouts
pub fn lua(list: &[String]) -> String {
    let (l, v): (Vec<&str>, Vec<&str>) = list.iter().map(|c| c.split_once(':').unwrap_or((c.as_str(), ""))).unzip();
    let v = if v.iter().all(|x| x.is_empty()) { String::new() } else { v.join(",") };
    format!("hl.config({{ input = {{ kb_layout = {}, kb_variant = {} }} }})", lua_str(&l.join(",")), lua_str(&v))
}

/// The layouts a keyboard.lua sets
pub fn of_lua(text: &str) -> Vec<String> {
    let field = |k: &str| -> Vec<String> {
        text.lines().filter(|l| !l.trim_start().starts_with("--")).find_map(|l| l.split_once(k)?.1.split(['"', '\'']).nth(1)).map(|v| v.split(',').map(String::from).collect()).unwrap_or_default()
    };
    codes(&field("kb_layout"), &field("kb_variant"))
}

/// Why a list can't be used (None: it can). `now`: the layouts in use;
/// `login`: the login screen's; `known`: those this computer has
pub fn refused(now: &[String], next: &[String], login: &[String], known: &[tessera_core::xkblist::Layout]) -> Option<&'static str> {
    if next.is_empty() {
        return Some("Keep at least one layout.");
    }
    if next.len() > MOST {
        return Some("There's room for four layouts. Remove one first.");
    }
    if next.iter().any(|c| !now.contains(c) && !known.iter().any(|k| k.0 == *c)) {
        return Some("This computer doesn't have that layout.");
    }
    if now.iter().any(|c| login.contains(c) && !next.contains(c)) {
        return Some("The login screen uses that layout, so it stays: your password is typed with it there.");
    }
    None
}

/// Which layout the lock screen should have, when it isn't the one in use
pub fn for_lock(list: &[String], login: &[String], active: usize) -> Option<usize> {
    list.iter().position(|c| login.contains(c)).filter(|i| *i != active)
}

/// The login screen's layouts (greeter.lua: none written means "us"), else
/// what the installer took from the system
fn login_layouts() -> Vec<String> {
    let greeter = std::path::Path::new("/usr/share/tessera");
    let file = if greeter.is_dir() { greeter.join("keyboard.lua") } else { tessera_core::util::xdg("XDG_CONFIG_HOME", ".config").join("hypr/tessera/keyboard.lua") };
    let l = std::fs::read_to_string(file).map(|t| of_lua(&t)).unwrap_or_default();
    if l.is_empty() { vec!["us".into()] } else { l }
}

/// custom.lua sets the layout itself: it's loaded last, so it wins
fn custom_sets() -> bool {
    std::fs::read_to_string(tessera_core::util::xdg("XDG_CONFIG_HOME", ".config").join("hypr/custom.lua")).is_ok_and(|t| !of_lua(&t).is_empty())
}

enum M {
    Devices(Value, Vec<String>, bool),
    Countdown(u64),
    AtLock,
    Saved(Result<(), String>),
}

#[derive(Default)]
pub struct KeyboardLayout {
    name: String,
    layouts: Vec<String>,
    variants: Vec<String>,
    active: Option<usize>,
    login: Vec<String>,
    custom: bool,
    /// a list being tried: what was there before, and the seconds left
    trying: Option<(Vec<String>, i64)>,
    try_gen: u64,
    locked: bool,
    /// the keyboards at the last look
    boards: std::collections::HashSet<(String, String)>,
    /// the layout in use before the lock took the login screen's
    before_lock: Option<usize>,
    error: String,
}

impl KeyboardLayout {
    fn refresh(&self, h: &Host) {
        let send = h.sender("KeyboardLayout");
        std::thread::spawn(move || send(Box::new(M::Devices(hyprctl_json(&["devices"]), login_layouts(), custom_sets()))));
    }
    fn publish(&self, h: &mut Host) {
        let multiple = self.layouts.len() > 1;
        let short = short_of(self.active, &self.layouts, &self.variants).unwrap_or_else(|| short(&self.name, &self.layouts));
        h.set_state("keyboard", json!({"multiple": multiple, "short": short, "name": self.name}));
        crate::bus::put("keyboardlayout", json!({"name": self.name, "layouts": self.layouts, "variants": self.variants, "multiple": multiple, "short": short,
            "list": codes(&self.layouts, &self.variants), "login": self.login, "custom": self.custom, "left": self.trying.as_ref().map_or(0, |t| t.1), "error": self.error}));
    }

    /// Try a list: in use at once, the old one back unless it's kept
    fn try_out(&mut self, h: &mut Host, next: Vec<String>) {
        let now = codes(&self.layouts, &self.variants);
        // (the devices not read yet: nothing to go back to)
        if now.is_empty() || next == now {
            return;
        }
        self.error = refused(&now, &next, &self.login, tessera_core::xkblist::all()).unwrap_or_default().into();
        if self.error.is_empty() {
            let before = self.trying.take().map_or(now, |t| t.0);
            self.try_gen += 1;
            self.show(h, &next);
            if next != before {
                self.trying = Some((before, TRY_SECS));
                after(h.sender("KeyboardLayout"), 1000, M::Countdown(self.try_gen));
            }
        }
        self.publish(h);
    }

    /// In use now (and in the list at once: Hyprland's answer follows)
    fn show(&mut self, h: &Host, list: &[String]) {
        hyprctl_eval(&lua(list));
        (self.layouts, self.variants) = list.iter().map(|c| c.split_once(':').unwrap_or((c.as_str(), ""))).map(|(l, v)| (l.to_string(), v.to_string())).unzip();
        self.active = Some(0);
        // (then as Hyprland has them: their names, or the old ones if it refused)
        after(h.sender("KeyboardLayout"), 600, Raw { name: String::new(), data: String::new() });
    }

    fn undo(&mut self, h: &mut Host) {
        if let Some((before, _)) = self.trying.take() {
            self.show(h, &before);
            self.publish(h);
        }
    }

    /// The screen locked: the password is typed as at login. Only with
    /// layouts chosen in Settings: another setup is left as it is
    fn at_lock(&mut self) {
        let ours = tessera_core::theme::config_path().with_file_name("keyboard-layouts.lua").exists();
        let active = self.active.unwrap_or(0);
        if let Some(i) = for_lock(&codes(&self.layouts, &self.variants), &self.login, active).filter(|_| ours) {
            self.before_lock = Some(active);
            hyprctl(&["switchxkblayout", "all", &i.to_string()]);
        }
    }

    fn keep(&mut self, h: &mut Host) {
        if self.trying.is_none() {
            return;
        }
        // (no going back while it's written)
        self.try_gen += 1;
        // (a full disk puts the old ones back)
        let text = format!("-- Written by Tessera: your keyboard layouts from Settings → Keyboard, the first one used at login.\n-- Changes here are overwritten; kb_layout in ~/.config/hypr/custom.lua wins over this.\n{}\n", lua(&codes(&self.layouts, &self.variants)));
        let file = tessera_core::theme::config_path().with_file_name("keyboard-layouts.lua");
        let send = h.sender("KeyboardLayout");
        std::thread::spawn(move || {
            let r = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| tessera_core::util::write_atomic(&file, text.as_bytes()));
            if r.is_ok() {
                // (the shortcuts are bound again: by key position where the first layout needs it, keybinds.lua)
                let _ = std::process::Command::new("hyprctl").args(["reload", "config-only"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
            }
            send(Box::new(M::Saved(r.map_err(|e| e.to_string()))));
        });
    }
}

impl Service for KeyboardLayout {
    fn name(&self) -> &'static str {
        "KeyboardLayout"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["keyboardlayout"]
    }
    fn start(&mut self, h: &mut Host) {
        spawn_hypr_events(&["activelayout", "configreloaded"], h.sender("KeyboardLayout"));
        self.publish(h);
        self.refresh(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call.rsplit('.').next().unwrap_or("") {
            "next" => hyprctl(&["switchxkblayout", "all", "next"]),
            "set" => {
                let next = args[0].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                self.try_out(h, next);
            }
            "keep" => self.keep(h),
            "undo" => self.undo(h),
            _ => {}
        }
    }
    fn settled(&mut self, h: &mut Host) {
        let locked = h.state("locked").as_bool().unwrap_or(false);
        if locked == self.locked {
            return;
        }
        self.locked = locked;
        if !locked {
            if let Some(i) = self.before_lock.take() {
                hyprctl(&["switchxkblayout", "all", &i.to_string()]);
            }
        } else if self.trying.is_some() {
            // (a list still being tried goes first: nobody can answer now)
            self.undo(h);
            after(h.sender("KeyboardLayout"), 700, M::AtLock);
        } else {
            self.at_lock();
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Raw>() {
            Ok(_) => {
                // (activelayout is for whichever keyboard changed, a virtual one
                // too: the main keyboard's is read again rather than taken from it)
                self.refresh(h);
                return;
            }
            Err(m) => m,
        };
        if let Ok(m) = msg.downcast::<M>() {
            let (d, login, custom) = match *m {
                M::Devices(d, l, c) => (d, l, c),
                M::Countdown(g) => {
                    let Some(t) = self.trying.as_mut().filter(|_| g == self.try_gen) else { return };
                    t.1 -= 1;
                    if t.1 <= 0 {
                        self.undo(h);
                    } else {
                        after(h.sender("KeyboardLayout"), 1000, M::Countdown(g));
                        self.publish(h);
                    }
                    return;
                }
                M::AtLock => {
                    if self.locked {
                        self.at_lock();
                    }
                    return;
                }
                M::Saved(r) => {
                    match r {
                        Ok(()) => self.trying = None,
                        Err(e) => {
                            self.undo(h);
                            self.error = format!("Couldn't save your layouts ({}). The old ones are back.", e.split(" (os").next().unwrap_or(""));
                        }
                    }
                    self.publish(h);
                    return;
                }
            };
            (self.login, self.custom) = (login, custom);
            if let Some((name, layouts, variants)) = parse(&d) {
                // (one just plugged in may be the main one by now: the layout
                // in use is the one read before it came)
                let late = self.active.filter(|_| !self.boards.is_empty()).map(|a| (a, catch_up(&self.boards, a, &d))).filter(|(_, l)| !l.is_empty());
                self.boards = keyboards(&d);
                if let Some((active, names)) = late {
                    for n in names {
                        hyprctl(&["switchxkblayout", &n, &active.to_string()]);
                    }
                    // (each switch says so: read again then)
                } else {
                    self.active = active_index(&d);
                }
                self.name = name;
                self.layouts = layouts;
                self.variants = variants;
                self.publish(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn the_lock_has_the_login_screens_layout() {
        assert_eq!(for_lock(&v(&["ru", "us"]), &v(&["us"]), 0), Some(1));
        assert_eq!(for_lock(&v(&["ru", "us"]), &v(&["us"]), 1), None);
        assert_eq!(for_lock(&v(&["us"]), &v(&["us"]), 0), None);
        assert_eq!(for_lock(&v(&["de"]), &v(&["us"]), 0), None);
    }

    #[test]
    fn a_keyboard_plugged_in_gets_the_layout_in_use() {
        let kb = |n: &str, a: &str, l: &str, i: u64| json!({"name": n, "address": a, "layout": l, "active_layout_index": i, "main": false});
        let before = json!({"keyboards": [kb("laptop", "0x1", "ru,us", 1), kb("power-button", "0x2", "ru,us", 1)]});
        let seen = keyboards(&before);
        assert!(catch_up(&seen, 1, &before).is_empty());
        // one that shows as three devices, as gaming and split ones do
        let now = json!({"keyboards": [kb("laptop", "0x1", "ru,us", 1), kb("split", "0x3", "ru,us", 0), kb("split-system-control", "0x4", "ru,us", 0), kb("split-1", "0x5", "ru,us", 0),
            kb("hl-virtual-keyboard", "0x6", "us", 0)]});
        assert_eq!(catch_up(&seen, 1, &now), ["split", "split-system-control", "split-1"]);
        // the same one again, unplugged and back; and nothing twice
        assert_eq!(catch_up(&keyboards(&now), 1, &json!({"keyboards": [kb("split", "0x9", "ru,us", 0)]})), ["split"]);
        assert!(catch_up(&keyboards(&now), 1, &now).is_empty());
        // (one with a layout of its own in custom.lua has no second one to take)
        assert!(catch_up(&seen, 1, &json!({"keyboards": [kb("mine", "0x7", "de", 0)]})).is_empty());
        assert!(catch_up(&seen, 0, &json!({"keyboards": [kb("split", "0x3", "ru,us", 0)]})).is_empty());
    }

    #[test]
    fn a_list_as_lua_and_back() {
        let l = v(&["us", "de:nodeadkeys"]);
        assert_eq!(lua(&l), "hl.config({ input = { kb_layout = \"us,de\", kb_variant = \",nodeadkeys\" } })");
        assert_eq!(of_lua(&lua(&l)), l);
        // (a variant set before goes)
        assert_eq!(lua(&v(&["us"])), "hl.config({ input = { kb_layout = \"us\", kb_variant = \"\" } })");
        assert_eq!(of_lua(&lua(&v(&["us"]))), v(&["us"]));
        assert_eq!(of_lua("-- set kb_layout = \"fr\" here\nhl.config({ input = { kb_layout = \"gb\" } })"), v(&["gb"]));
        assert_eq!(of_lua("  kb_layout = 'fr',"), v(&["fr"]));
        assert!(of_lua("").is_empty());
    }

    /// Nobody is left without the layout their password is typed with
    #[test]
    fn a_layout_to_log_in_with_always_stays() {
        let known: Vec<(String, String)> = ["us", "de", "ru", "fr", "es"].iter().map(|c| (c.to_string(), c.to_string())).collect();
        let no = |now: &[&str], next: &[&str]| refused(&v(now), &v(next), &v(&["us"]), &known).is_some();
        assert!(!no(&["us"], &["us", "ru"]) && !no(&["us", "ru"], &["ru", "us"]) && !no(&["us", "ru"], &["us"]));
        assert!(no(&["us", "ru"], &["ru"]));
        assert!(no(&["us"], &[]));
        assert!(no(&["us"], &["us", "nonsense"]));
        assert!(no(&["us", "de", "ru", "fr"], &["us", "de", "ru", "fr", "es"]));
        // (custom.lua's own layout, not the login screen's: it can be changed)
        assert!(!no(&["de"], &["fr"]));
    }

    #[test]
    fn layouts() {
        let d = json!({"keyboards": [{"main": false, "layout": "fr"}, {"main": true, "active_keymap": "English (US)", "layout": "us,de,", "variant": ",nodeadkeys"}]});
        let (n, l, v) = parse(&d).unwrap();
        assert_eq!((n.as_str(), l.len()), ("English (US)", 2));
        assert_eq!(v, vec!["".to_string(), "nodeadkeys".to_string()]);
        assert_eq!(short(&n, &l), "EN");
        assert_eq!(short("", &l), "US");
        assert_eq!(short("(none)", &["de".to_string()]), "DE");
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(short_of(Some(1), &s(&["us", "gb"]), &s(&["", ""])).as_deref(), Some("GB"));
        assert_eq!(short_of(Some(0), &s(&["ua", "us"]), &s(&["", ""])).as_deref(), Some("UA"));
        assert_eq!(short_of(Some(1), &s(&["us", "us"]), &s(&["", "intl"])).as_deref(), Some("US-INT"));
        assert_eq!(short_of(Some(0), &s(&["us"]), &s(&[""])), None);
        assert_eq!(short_of(None, &s(&["us", "de"]), &s(&["", ""])), None);
        assert_eq!(active_index(&json!({"keyboards": [{"main": true, "active_layout_index": 1}]})), Some(1));
    }
}
