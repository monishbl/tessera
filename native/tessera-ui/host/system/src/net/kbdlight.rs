//! The keyboard's own light, for the keys that ask for it (XF86KbdBrightnessUp,
//! …Down, XF86KbdLightOnOff: Macs, ASUS and others leave it to the desktop,
//! where ThinkPads and most Dells do it themselves). Nothing was bound to
//! them, so they did nothing (29 Dec).
//!
//! Prefix "kbdlight": step [1 | -1], toggle. Read when a key is pressed, not
//! watched. Written through logind (Session.SetBrightness, subsystem "leds"),
//! which needs no rights of its own. A computer without one says so.

use serde_json::{json, Value};
use std::any::Any;
use std::path::{Path, PathBuf};
use tessera_core::host::{Host, Service};

const NAME: &str = "KbdLight";

fn num(p: PathBuf) -> Option<u32> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// The keyboard light among /sys/class/leds: (its name, level, highest).
/// The kernel names them "<vendor>::kbd_backlight" (Documentation/leds), Apple silicon's plain "kbd_backlight"; a
/// gaming keyboard's colour zones ("…kbd_zoned_backlight-…") aren't one
pub fn find(leds: &Path) -> Option<(String, u32, u32)> {
    let mut names: Vec<String> = std::fs::read_dir(leds).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with("kbd_backlight")).collect();
    names.sort();
    names.into_iter().find_map(|n| {
        let max = num(leds.join(&n).join("max_brightness")).filter(|m| *m > 0)?;
        let now = num(leds.join(&n).join("brightness"))?;
        Some((n, now.min(max), max))
    })
}

/// One press up or down: a level where there are few (0 to 3), else a tenth
pub fn step(now: u32, max: u32, dir: i64) -> u32 {
    let by = (max / 10).max(1);
    if dir < 0 { now.saturating_sub(by) } else { now.saturating_add(by).min(max) }
}

/// Off, or back on as it was (`last`; the brightest when that isn't known)
pub fn toggled(now: u32, max: u32, last: u32) -> u32 {
    match (now, last) {
        (0, 0) => max,
        (0, l) => l.min(max),
        _ => 0,
    }
}

/// What the island says after a press (None: the computer has no such light)
pub fn said(level: Option<(u32, u32)>) -> Value {
    let words = match level {
        None => "This keyboard has no light Tessera can set".to_string(),
        Some((0, _)) => "Off".into(),
        Some((l, max)) => format!("{}%", (100.0 * l as f64 / max.max(1) as f64).round()),
    };
    json!({"kind": "custom", "icon": "keyboard", "title": "Keyboard light", "subtitle": words, "color": "accent", "transient": true})
}

enum Press {
    Step(i64),
    Toggle,
}

struct Done {
    level: Option<(u32, u32)>,
    was: u32,
}

#[derive(Default)]
pub struct KbdLight {
    /// the level before it was turned off
    last: u32,
}

impl KbdLight {
    fn press(&self, h: &Host, p: Press) {
        let (send, last) = (h.sender(NAME), self.last);
        tessera_core::work::spawn(move || {
            let Some((name, now, max)) = find(Path::new("/sys/class/leds")) else {
                return send(Box::new(Done { level: None, was: 0 }));
            };
            let to = match p {
                Press::Step(d) => step(now, max, d),
                Press::Toggle => toggled(now, max, last),
            };
            // (the sandbox's keys must not reach the real keyboard)
            if to != now && !tessera_core::env::sandboxed() {
                if let Some(bus) = tessera_core::inhibit::system_bus() {
                    let r = bus.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1/session/auto", Some("org.freedesktop.login1.Session"), "SetBrightness", &("leds", name.as_str(), to));
                    if let Err(e) = r {
                        eprintln!("tessera-ui: keyboard light: {e}");
                        return send(Box::new(Done { level: Some((now, max)), was: now }));
                    }
                }
            }
            send(Box::new(Done { level: Some((to, max)), was: now }));
        });
    }
}

impl Service for KbdLight {
    fn name(&self) -> &'static str {
        NAME
    }
    fn calls(&self) -> &'static [&'static str] {
        &["kbdlight"]
    }
    fn start(&mut self, _h: &mut Host) {}
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call.rsplit('.').next().unwrap_or("") {
            "step" => self.press(h, Press::Step(args[0].as_i64().unwrap_or(1))),
            "toggle" => self.press(h, Press::Toggle),
            _ => {}
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(d) = msg.downcast::<Done>() else { return };
        if d.was > 0 {
            self.last = d.was;
        }
        let e = said(d.level);
        if d.level.is_none() && !crate::input::common_island::enabled(h) {
            // (no island to say it on; a light that changes shows itself)
            crate::sysinfo::helpers::notify_send(&["-a", "Tessera", "-i", "input-keyboard", "Keyboard light", e["subtitle"].as_str().unwrap_or("")]);
            return;
        }
        crate::input::common_island::post(h, e, 1600);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboards_light() {
        let d = std::env::temp_dir().join(format!("tessera-kbdlight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let led = |n: &str, now: &str, max: &str| {
            std::fs::create_dir_all(d.join(n)).unwrap();
            std::fs::write(d.join(n).join("brightness"), format!("{now}\n")).unwrap();
            std::fs::write(d.join(n).join("max_brightness"), format!("{max}\n")).unwrap();
        };
        assert_eq!(find(&d), None);
        led("input3::capslock", "0", "1");
        led("hid::kbd_zoned_backlight-left", "9", "255");
        led("broken::kbd_backlight", "0", "0");
        assert_eq!(find(&d), None);
        led("vendor::kbd_backlight", "1", "3");
        assert_eq!(find(&d), Some(("vendor::kbd_backlight".into(), 1, 3)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn steps_and_words() {
        assert_eq!([step(0, 3, 1), step(3, 3, 1), step(1, 3, -1), step(0, 3, -1)], [1, 3, 0, 0]);
        assert_eq!([step(100, 255, 1), step(250, 255, 1), step(10, 255, -1)], [125, 255, 0]);
        assert_eq!([toggled(2, 3, 0), toggled(0, 3, 2), toggled(0, 3, 0), toggled(0, 1, 9)], [0, 2, 3, 1]);
        assert_eq!(said(Some((1, 2)))["subtitle"], "50%");
        assert_eq!(said(Some((0, 2)))["subtitle"], "Off");
        assert!(said(None)["subtitle"].as_str().unwrap().contains("no light"));
    }
}
