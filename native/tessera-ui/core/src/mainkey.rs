//! The main key, when it isn't Super (Settings → Keyboard, 30 Dec):
//! keyboard.mainKey (super | alt | caps) and keyboard.swapAltSuper. Shortcuts
//! are kept as they always were ("$MOD + SHIFT + S"); this turns them into the
//! keys Hyprland binds and into the names on the keys, by the same rules as
//! hypr/tessera/main-key.lua:
//!   alt   the main key is Alt, and Alt's own shortcuts are on Super, but for
//!         the few everyone knows (STAYS)
//!   caps  Caps Lock is another Super
//!   swap  the left Alt and Super keys do each other's work, so the key to
//!         press for Super is the one marked Alt
//! Turning is its own way back: no two shortcuts can come to share keys, and
//! a changed main key needs no change to anyone's shortcuts.

use serde_json::Value;
use std::sync::RwLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Main {
    #[default]
    Super,
    Alt,
    Caps,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MainKey {
    pub main: Main,
    pub swap: bool,
}

/// What stays on Alt with Alt the main key: (Ctrl, Shift, the key)
const STAYS: &[(bool, bool, &str)] = &[(false, false, "TAB"), (false, true, "TAB"), (false, false, "F4"), (true, false, "T"), (true, false, "DELETE"), (false, false, "ALT_L")];

impl Main {
    pub fn id(self) -> &'static str {
        match self {
            Main::Super => "super",
            Main::Alt => "alt",
            Main::Caps => "caps",
        }
    }
    pub fn of(id: &str) -> Main {
        match id {
            "alt" => Main::Alt,
            "caps" => Main::Caps,
            _ => Main::Super,
        }
    }
}

impl MainKey {
    pub fn of(cfg: &Value) -> MainKey {
        MainKey { main: Main::of(cfg["keyboard"]["mainKey"].as_str().unwrap_or("super")), swap: cfg["keyboard"]["swapAltSuper"].as_bool().unwrap_or(false) }
    }

    /// A shortcut's modifiers ("SUPER", "CTRL", "ALT", "SHIFT") as they're kept
    /// ↔ as they're pressed; `key`: the rest of it
    pub fn turn(self, mods: &mut [String], key: &str) {
        let has = |m: &str| mods.iter().any(|x| x == m);
        if self.main != Main::Alt || has("SUPER") == has("ALT") {
            return;
        }
        let (ctrl, shift, up) = (has("CTRL"), has("SHIFT"), key.to_uppercase());
        if STAYS.iter().any(|(c, s, k)| (*c, *s, *k) == (ctrl, shift, up.as_str())) {
            return;
        }
        for m in mods.iter_mut() {
            match m.as_str() {
                "SUPER" => *m = "ALT".into(),
                "ALT" => *m = "SUPER".into(),
                _ => {}
            }
        }
    }

    /// The key to press for a modifier: SUPER, ALT or CAPS (others as given)
    pub fn marked(self, m: &str) -> &str {
        match (m, self.main, self.swap) {
            ("SUPER", Main::Caps, _) => "CAPS",
            ("SUPER", _, true) => "ALT",
            ("ALT", _, true) => "SUPER",
            _ => m,
        }
    }

    /// The modifier a key does, from what's marked on it
    pub fn does(self, marked: &str) -> &str {
        match marked {
            "CAPS" => "SUPER",
            "SUPER" if self.swap => "ALT",
            "ALT" if self.swap => "SUPER",
            m => m,
        }
    }

    /// The main key's own name, in sentences ("Tap Super")
    pub fn name(self) -> &'static str {
        match self.marked(if self.main == Main::Alt { "ALT" } else { "SUPER" }) {
            "CAPS" => "Caps Lock",
            "ALT" => "Alt",
            _ => "Super",
        }
    }
}

/// (the config's, the one in its place: main_key.rs in host-system)
static NOW: RwLock<(MainKey, Option<MainKey>)> = RwLock::new((MainKey { main: Main::Super, swap: false }, None));

thread_local! {
    static HERE: std::cell::Cell<Option<MainKey>> = const { std::cell::Cell::new(None) };
}

/// `f` with another main key on this thread only (tests)
pub fn with<T>(k: MainKey, f: impl FnOnce() -> T) -> T {
    let before = HERE.replace(Some(k));
    let out = f();
    HERE.set(before);
    out
}

/// The one in use
pub fn now() -> MainKey {
    if let Some(k) = HERE.get() {
        return k;
    }
    let n = NOW.read().unwrap_or_else(|e| e.into_inner());
    n.1.unwrap_or(n.0)
}

/// The nested sandbox has Alt for Super whatever is chosen (its hyprland.lua)
pub fn fixed() -> bool {
    crate::env::sandboxed() && std::env::var("TESSERA_TTY").as_deref() != Ok("1")
}

/// The config was read (at start, and each time it changes)
pub fn set_config(cfg: &Value) {
    if !fixed() {
        NOW.write().unwrap_or_else(|e| e.into_inner()).0 = MainKey::of(cfg);
    }
}

/// Another in its place: one being tried, or what's left of the config's when
/// the person's own keyboard options move the same keys (None: the config's)
pub fn set_instead(k: Option<MainKey>) {
    if !fixed() {
        NOW.write().unwrap_or_else(|e| e.into_inner()).1 = k;
    }
}

/// "Tap Super (Overview…)" with the main key's name
pub fn worded(text: &str) -> String {
    match now().name() {
        "Super" => text.to_string(),
        n => text.replace("Super", n),
    }
}

/// A shortcut of Tessera's as written in the code ("SUPER CTRL F"), as it's
/// pressed: only one with Super (an app's own Ctrl+S or Alt+F4 stays)
pub fn pressed(spec: &str) -> Vec<String> {
    let all: Vec<&str> = spec.split_whitespace().collect();
    let is_mod = |k: &str| ["SUPER", "CTRL", "ALT", "SHIFT"].contains(&k.to_uppercase().as_str());
    let mut mods: Vec<String> = all.iter().filter(|k| is_mod(k)).map(|k| k.to_uppercase()).collect();
    let rest: Vec<String> = all.iter().filter(|k| !is_mod(k)).map(|k| k.to_string()).collect();
    if mods.iter().any(|m| m == "SUPER") {
        now().turn(&mut mods, &rest.join(" + "));
    }
    mods.extend(rest);
    mods
}

/// A shortcut in a sentence: "SUPER SHIFT R" → "Super+Shift+R"
pub fn said(spec: &str) -> String {
    crate::keynames::combo("linux", spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn turned(k: MainKey, mods: &str, key: &str) -> String {
        let mut m: Vec<String> = mods.split_whitespace().map(String::from).collect();
        k.turn(&mut m, key);
        m.join(" ")
    }

    #[test]
    fn alt_as_the_main_key() {
        let k = MainKey::of(&json!({"keyboard": {"mainKey": "alt"}}));
        assert_eq!(turned(k, "SUPER SHIFT", "S"), "ALT SHIFT");
        assert_eq!(turned(k, "ALT", "D"), "SUPER");
        assert_eq!(turned(k, "SUPER ALT", "C"), "SUPER ALT");
        assert_eq!(turned(k, "SUPER", "$MODKEY"), "ALT");
        // (window switching, closing, a terminal and power stay where they are)
        for (m, key) in [("ALT", "Tab"), ("ALT SHIFT", "Tab"), ("ALT", "F4"), ("CTRL ALT", "T"), ("CTRL ALT", "Delete"), ("ALT", "Alt_L"), ("SUPER", "Tab"), ("CTRL", "S")] {
            assert_eq!(turned(k, m, key), m);
        }
        assert_eq!(k.name(), "Alt");
    }

    /// (so no two shortcuts can come to share keys, and what the recorder
    /// catches is kept as it would be with Super)
    #[test]
    fn turning_is_its_own_way_back() {
        for main in [Main::Super, Main::Alt, Main::Caps] {
            let k = MainKey { main, swap: false };
            for bits in 0..16 {
                let mods: Vec<&str> = ["SUPER", "CTRL", "ALT", "SHIFT"].into_iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, m)| m).collect();
                for key in ["Tab", "T", "Delete", "F4", "Q", "$MODKEY"] {
                    let there = turned(k, &mods.join(" "), key);
                    let mut back: Vec<String> = turned(k, &there, key).split_whitespace().map(String::from).collect();
                    back.sort_by_key(|m| ["SUPER", "CTRL", "ALT", "SHIFT"].iter().position(|x| x == m));
                    assert_eq!(back, mods);
                }
            }
        }
    }

    #[test]
    fn hints_and_caps_say_what_to_press() {
        let k = |main, swap| MainKey { main, swap };
        let combo = crate::keynames::combo;
        let caps = |s: &str| crate::tour::caps_of(s).join(" ");
        with(k(Main::Alt, false), || {
            assert_eq!((combo("linux", "SUPER CTRL F"), combo("mac", "SUPER Space")), ("Ctrl+Alt+F".into(), "⌥Space".into()));
            assert_eq!((combo("linux", "SUPER Tab"), combo("linux", "CTRL S"), combo("linux", "ALT Return")), ("Super+Tab".into(), "Ctrl+S".into(), "Alt+Enter".into()));
            assert_eq!((caps("$MOD + Space"), caps("$MOD + ALT + C"), caps("$MOD + Tab")), ("Alt Space".into(), "Super Alt C".into(), "Super Tab".into()));
            assert_eq!(worded("Tap Super (Overview)"), "Tap Alt (Overview)");
        });
        with(k(Main::Caps, false), || assert_eq!((combo("linux", "SUPER L"), combo("mac", "SUPER L"), caps("$MOD + n")), ("Caps Lock+L".into(), "⇪L".into(), "Caps Lock N".into())));
        // (a Mac keyboard: the key marked ⌥ does Super)
        with(k(Main::Super, true), || assert_eq!((combo("mac", "SUPER L"), caps("$MOD + ALT + C")), ("⌥L".into(), "Alt Super C".into())));
        with(MainKey::default(), || assert_eq!(said("SUPER SHIFT R"), "Super+Shift+R"));
    }

    #[test]
    fn names_are_whats_on_the_keys() {
        let k = |main: &str, swap: bool| MainKey::of(&json!({"keyboard": {"mainKey": main, "swapAltSuper": swap}}));
        assert_eq!((k("super", false).name(), k("super", true).name(), k("alt", true).name(), k("caps", true).name()), ("Super", "Alt", "Super", "Caps Lock"));
        assert_eq!((k("caps", false).marked("SUPER"), k("caps", true).marked("ALT"), k("super", true).marked("CTRL")), ("CAPS", "SUPER", "CTRL"));
        for m in ["SUPER", "ALT", "SHIFT"] {
            for x in [k("super", false), k("super", true), k("alt", true), k("caps", false), k("caps", true)] {
                assert_eq!(x.does(x.marked(m)), m);
            }
        }
        // (anything unknown is Super)
        assert_eq!((k("ctrl", false), MainKey::of(&Value::Null)), (MainKey::default(), MainKey::default()));
    }
}
