//! Touch screens and pens used on a screen: they belong to one display and
//! turn with it. Hyprland leaves both to the config: a touch with no display
//! named goes to the one in focus (its own detection isn't written yet:
//! InputManager::setTouchDeviceConfigs, 0.56 and 0.57), and a turned display
//! doesn't turn its touch (`transform` of the device). So with a monitor
//! plugged in, touching the laptop's screen pressed something on the monitor,
//! and in tablet or tent mode every touch landed elsewhere (29 Dec).
//!
//! Built in (udev's ID_INTEGRATION, else the i2c bus): the one built-in
//! display. Another one, on a computer without a built-in display (a desktop
//! with a touch monitor): its one display. Anything else (two built-in
//! displays, two monitors, a USB one on a laptop: udev calls a laptop's own
//! USB panel external when its port doesn't say, 65-integration.rules, a drawing tablet without a screen) can't be told
//! and is left as it is, as is one your custom.lua sets.
//! Part of the Mouse service, which reads the devices.

use super::common::*;
use serde_json::Value;
use std::collections::BTreeMap;

/// Whether each touch screen or on-screen pen is built in, by Hyprland's name
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kinds(pub BTreeMap<String, bool>);

impl Kinds {
    /// One input device: its udev record and its bus (sysfs id/bustype)
    pub fn add(&mut self, name: &str, record: &str, bus: &str) {
        let has = |k: &str| record.lines().any(|l| l.trim() == format!("E:{k}"));
        let inside = has("ID_INTEGRATION=internal") || !has("ID_INTEGRATION=external") && bus.trim_start_matches('0') == "18";
        if has("ID_INPUT_TOUCHSCREEN=1") || has("ID_INPUT_TABLET=1") && inside && !has("ID_INPUT_TABLET_PAD=1") {
            self.0.insert(name.into(), inside);
        }
    }
}

/// "name-1" → "name" (Hyprland numbers devices of one name)
pub fn unnumbered(name: &str) -> Option<&str> {
    name.rsplit_once('-').filter(|(b, n)| !b.is_empty() && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())).map(|(b, _)| b)
}

/// The Lua lines for the touch screens and pens in `devices` (hyprctl's).
/// `monitors`: the displays service's; `custom`: your custom.lua
pub fn lua(devices: &Value, kinds: &Kinds, monitors: &Value, custom: &str) -> String {
    let laptop = monitors.as_array().into_iter().flatten().any(|m| m["builtIn"] == true);
    let one = |inside: bool| {
        if laptop && !inside {
            return None;
        }
        let mut m = monitors.as_array().into_iter().flatten().filter(|m| m["enabled"] == true && (m["builtIn"] == true) == inside);
        m.next().filter(|_| m.next().is_none())
    };
    let code: String = custom.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
    let mut out = String::new();
    for (list, yours) in [("touch", "touchdevice"), ("tablets", "tablet")] {
        if code.contains(yours) {
            continue;
        }
        for name in devices[list].as_array().into_iter().flatten().filter_map(|d| d["name"].as_str()) {
            let Some(inside) = kinds.0.get(name).or_else(|| kinds.0.get(unnumbered(name)?)) else { continue };
            let Some(m) = one(*inside).filter(|_| !code.contains(name)) else { continue };
            let Some(display) = m["name"].as_str() else { continue };
            out += &format!("hl.device({{ name = \"{}\", output = {}, transform = {} }})\n", super::mouse::lua_str(name), lua_str(display), m["transform"].as_i64().unwrap_or(0).clamp(0, 7));
        }
    }
    out
}

#[derive(Default)]
pub struct Touch {
    devices: Value,
    kinds: Kinds,
    displays: u64,
    sent: String,
}

impl Touch {
    pub fn devices(&mut self, d: &Value, kinds: Kinds) {
        (self.devices, self.kinds) = (d.clone(), kinds);
        self.apply(false);
    }

    pub fn displays_changed(&mut self) {
        let g = crate::bus::generation_of("displays");
        if g != self.displays {
            self.displays = g;
            self.apply(false);
        }
    }

    /// again: even when nothing changed (a config reload dropped it)
    pub fn apply(&mut self, again: bool) {
        if self.kinds.0.is_empty() {
            return;
        }
        let custom = std::fs::read_to_string(tessera_core::util::xdg("XDG_CONFIG_HOME", ".config").join("hypr/custom.lua")).unwrap_or_default();
        let l = lua(&self.devices, &self.kinds, &crate::bus::field("displays", "monitors"), &custom);
        // (no display to give it to for now, the lid shut: what it had stays)
        if !l.is_empty() && (again || l != self.sent) {
            hyprctl_eval(&l);
            self.sent = l;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mon(name: &str, inside: bool, transform: i64, on: bool) -> Value {
        json!({"name": name, "builtIn": inside, "transform": transform, "enabled": on})
    }

    fn two_in_one() -> (Value, Kinds) {
        let mut k = Kinds::default();
        k.add("goodix-touch", "E:ID_INPUT=1\nE:ID_INPUT_TOUCHSCREEN=1\nE:ID_INTEGRATION=internal\n", "0018");
        k.add("goodix-touch-stylus", "E:ID_INPUT=1\nE:ID_INPUT_TABLET=1\nE:ID_BUS=i2c\n", "0018");
        // a drawing tablet, its buttons, a trackpad and a mouse: none of these
        k.add("drawing-tablet-pen", "E:ID_INPUT_TABLET=1\nE:ID_INTEGRATION=external\n", "0003");
        k.add("drawing-tablet-pad", "E:ID_INPUT_TABLET=1\nE:ID_INPUT_TABLET_PAD=1\n", "0018");
        k.add("trackpad", "E:ID_INPUT_TOUCHPAD=1\nE:ID_INTEGRATION=internal\n", "0018");
        let d = json!({"touch": [{"address": "0x1", "name": "goodix-touch"}],
            "tablets": [{"address": "0x2", "name": "goodix-touch-stylus"}, {"address": "0x3", "name": "drawing-tablet-pen"}, {"address": "0x4", "type": "tabletTool"}]});
        (d, k)
    }

    #[test]
    fn the_built_in_ones_go_to_the_built_in_display() {
        let (d, k) = two_in_one();
        assert_eq!(k.0.len(), 2);
        let l = lua(&d, &k, &json!([mon("eDP-1", true, 0, true), mon("DP-3", false, 1, true)]), "");
        assert_eq!(
            l,
            "hl.device({ name = \"goodix-touch\", output = \"eDP-1\", transform = 0 })\nhl.device({ name = \"goodix-touch-stylus\", output = \"eDP-1\", transform = 0 })\n"
        );
        // turned: the touch and the pen turn with it
        let l = lua(&d, &k, &json!([mon("eDP-1", true, 3, true)]), "");
        assert_eq!(l.matches("transform = 3").count(), 2);
    }

    #[test]
    fn a_desktops_touch_monitor() {
        let mut k = Kinds::default();
        k.add("usb-touch", "E:ID_INPUT_TOUCHSCREEN=1\nE:ID_BUS=usb\n", "0003");
        let d = json!({"touch": [{"name": "usb-touch"}, {"name": "usb-touch-1"}], "tablets": []});
        // on a laptop it may be the laptop's own panel, on or off: left alone
        for on in [true, false] {
            assert!(lua(&d, &k, &json!([mon("eDP-1", true, 0, on), mon("DP-3", false, 2, true)]), "").is_empty());
        }
        let l = lua(&d, &k, &json!([mon("DP-3", false, 2, true)]), "");
        assert!(l.contains("name = \"usb-touch\", output = \"DP-3\", transform = 2") && l.contains("\"usb-touch-1\""));
        // which of two: not known
        assert!(lua(&d, &k, &json!([mon("DP-1", false, 0, true), mon("DP-3", false, 0, true)]), "").is_empty());
        assert!(!lua(&d, &k, &json!([mon("DP-1", false, 0, false), mon("DP-3", false, 0, true)]), "").is_empty());
    }

    #[test]
    fn left_alone_when_it_cant_be_told_or_is_yours() {
        let (d, k) = two_in_one();
        let one = json!([mon("eDP-1", true, 0, true)]);
        assert!(lua(&d, &k, &json!([mon("eDP-1", true, 0, true), mon("eDP-2", true, 0, true)]), "").is_empty());
        assert!(lua(&d, &k, &json!([mon("eDP-1", true, 0, false), mon("DP-3", false, 0, true)]), "").is_empty());
        assert!(lua(&d, &k, &Value::Null, "").is_empty() && lua(&Value::Null, &k, &one, "").is_empty());
        assert!(lua(&d, &Kinds::default(), &one, "").is_empty());
        let l = lua(&d, &k, &one, "hl.config({ input = { touchdevice = { output = \"DP-3\" } } })");
        assert!(!l.contains("\"goodix-touch\"") && l.contains("stylus"));
        assert_eq!(lua(&d, &k, &one, "-- touchdevice, tablet\n").lines().count(), 2);
    }

    #[test]
    fn numbered_names() {
        assert_eq!(unnumbered("a-b-1"), Some("a-b"));
        assert_eq!(unnumbered("a-b"), None);
        assert_eq!(unnumbered("-1"), None);
    }
}
