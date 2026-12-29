//! The built-in screen turning by itself, on tablets and 2-in-1s (30 Dec).
//!
//! Which way the computer is held comes from iio-sensor-proxy (an optional
//! package), through its own `monitor-sensor --accel`: it claims the sensor,
//! says how it's held now and at each change, and waits for the service when
//! that starts again. It runs only while the answer is used, so the sensor
//! sleeps otherwise. This decides how far to turn; displays.rs turns
//! ("displays.turn", never written to the settings or monitors.lua), and
//! touch.rs follows the display.
//!
//! A computer with a tablet switch (the kernel's SW_TABLET_MODE) turns its
//! screen only while it's folded into a tablet, and stands upright otherwise,
//! unless Settings says to turn always; hypr/tessera/displays.lua hears the
//! switch and says so as a Hyprland event. Without one it always turns. The
//! lock screen turns as the desktop does; the login screen never does.
//!
//! Settings: displays.autoRotate, .rotationLock (stay as it is now),
//! .rotateUnfolded. State "rotation". Calls (prefix "rotation"): set [bool],
//! lock [bool] (none: the other way), install, updatesFinished; the same
//! set, lock and status as ipc target "rotation".

use super::common::*;
use crate::accounts::common::updates_running;
use crate::net::common::Watch;
use serde_json::{json, Value};
use std::any::Any;
use std::path::Path;
use tessera_core::host::{Host, Service};

/// Held this long before the screen turns: carrying it, or laying it down,
/// passes through the others
const HELD_MS: u64 = 500;

/// Quarter turns for one of iio-sensor-proxy's orientations, as GNOME maps
/// them to the same wl_output transforms (mutter, meta-orientation-manager.c:
/// left-up 90, bottom-up 180, right-up 270). None: lying flat, or unknown
pub fn turn_for(orientation: &str) -> Option<i64> {
    match orientation {
        "normal" => Some(0),
        "left-up" => Some(1),
        "bottom-up" => Some(2),
        "right-up" => Some(3),
        _ => None,
    }
}

/// The orientation in a line of `monitor-sensor`'s ("=== Has accelerometer
/// (orientation: normal, tilt: vertical)", "Accelerometer orientation
/// changed: left-up")
pub fn orientation_in(line: &str) -> Option<&str> {
    let rest = line.split_once("orientation: ").or_else(|| line.split_once("orientation changed: "))?.1;
    rest.split([',', ')']).next().map(str::trim)
}

/// Is there an accelerometer in the screen? (iio's; one in the keyboard half
/// says so in its location or label, as iio-sensor-proxy reads them. The
/// motion sensors of game controllers and disk protection aren't iio's)
pub fn has_accelerometer(root: &Path) -> bool {
    let Ok(dir) = std::fs::read_dir(root.join("sys/bus/iio/devices")) else { return false };
    dir.flatten().any(|d| {
        let d = d.path();
        let there = d.join("in_accel_x_raw").exists() || d.join("scan_elements/in_accel_x_en").exists();
        let base = ["location", "label"].iter().any(|f| std::fs::read_to_string(d.join(f)).is_ok_and(|t| t.contains("base")));
        there && !base
    })
}

/// Has it a tablet switch? (/proc/bus/input/devices: bit 1 of a device's
/// switches; hypr/tessera/displays.lua reads the same)
pub fn has_tablet_switch(devices: &str) -> bool {
    devices.lines().filter_map(|l| l.strip_prefix("B: SW=")).any(|l| l.trim().chars().last().and_then(|c| c.to_digit(16)).is_some_and(|d| d & 2 != 0))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts {
    /// an accelerometer is there
    pub sensor: bool,
    /// iio-sensor-proxy is installed
    pub ready: bool,
    pub switch: bool,
    // The settings
    pub on: bool,
    pub locked: bool,
    pub unfolded_too: bool,
    /// folded into a tablet (only known with a switch)
    pub folded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    /// upright, the sensor asleep
    Upright,
    /// as it is now
    Stay,
    /// as the computer is held
    Follow,
}

pub fn wants(f: &Facts) -> Want {
    if !f.sensor || !f.ready || !f.on {
        Want::Upright
    } else if f.locked {
        Want::Stay
    } else if f.switch && !f.folded && !f.unfolded_too {
        Want::Upright
    } else {
        Want::Follow
    }
}

enum M {
    Line(u64, String),
    Ended(u64),
    Held(u64),
    Retry,
    Look,
}

#[derive(Default)]
pub struct Rotation {
    facts: Facts,
    turn: i64,
    watch: Option<Watch>,
    /// which watch a line is from
    watch_gen: u64,
    held: Option<i64>,
    held_gen: u64,
    /// it ended this many times in a row without a word
    failed: u32,
    install_asked: bool,
    install_error: String,
}

fn note() -> std::path::PathBuf {
    tessera_core::util::xdg("XDG_RUNTIME_DIR", ".cache").join("tessera-rotation.json")
}

fn session() -> String {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default()
}

impl Rotation {
    /// What the computer has (the sensor's driver may load after the desktop)
    fn look(&mut self) {
        let root = tessera_core::env::var("SYSTEM_ROOT").filter(|r| !r.is_empty()).unwrap_or_else(|| "/".into());
        let root = Path::new(&root);
        self.facts.sensor = has_accelerometer(root);
        self.facts.ready = self.facts.sensor && tessera_core::util::on_path("monitor-sensor");
        self.facts.switch = self.facts.sensor && has_tablet_switch(&std::fs::read_to_string(root.join("proc/bus/input/devices")).unwrap_or_default());
    }

    fn settings(&mut self, h: &Host) {
        let d = &h.cfg()["displays"];
        self.facts.on = d["autoRotate"].as_bool().unwrap_or(false);
        self.facts.locked = d["rotationLock"].as_bool().unwrap_or(false);
        self.facts.unfolded_too = d["rotateUnfolded"].as_bool().unwrap_or(false);
    }

    /// A shell started again mid-session: folded or not, and turned how far
    fn load(&mut self) {
        let v: Value = std::fs::read_to_string(note()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        if v["session"].as_str() == Some(&session()) {
            self.facts.folded = v["folded"].as_bool().unwrap_or(false);
            self.turn = v["turn"].as_i64().unwrap_or(0).clamp(0, 3);
        }
    }

    fn save(&self) {
        let (file, text) = (note(), json!({"session": session(), "folded": self.facts.folded, "turn": self.turn}).to_string());
        tessera_core::cfgfile::FILES.run(move || {
            let _ = std::fs::write(file, text);
        });
    }

    fn follow(&mut self, h: &mut Host) {
        match wants(&self.facts) {
            Want::Follow => {
                if self.watch.is_none() {
                    self.watch_gen += 1;
                    let (g, line, end) = (self.watch_gen, h.sender("Rotation"), h.sender("Rotation"));
                    self.watch = Some(Watch::start(
                        &["monitor-sensor", "--accel"],
                        None,
                        move |l| {
                            if orientation_in(&l).is_some() {
                                line(Box::new(M::Line(g, l)));
                            }
                        },
                        move |_, stopped| {
                            if !stopped {
                                end(Box::new(M::Ended(g)));
                            }
                        },
                    ));
                }
            }
            w => {
                self.asleep();
                if w == Want::Upright {
                    self.turn_to(h, 0);
                }
            }
        }
        self.publish(h);
    }

    /// Nobody asks the sensor
    fn asleep(&mut self) {
        if let Some(w) = self.watch.take() {
            w.stop();
        }
        self.watch_gen += 1;
        self.held_gen += 1;
        self.held = None;
    }

    fn turn_to(&mut self, h: &mut Host, turn: i64) {
        if turn != self.turn {
            self.turn = turn;
            self.save();
            h.ask("displays.turn", json!([turn]));
        }
    }

    fn publish(&self, h: &mut Host) {
        let f = &self.facts;
        h.set_state(
            "rotation",
            json!({"sensor": f.sensor, "ready": f.ready, "switch": f.switch, "on": f.on, "locked": f.locked, "folded": f.folded, "turn": self.turn,
                   "installing": updates_running() && self.install_asked, "installError": self.install_error}),
        );
    }

    fn set(&mut self, h: &mut Host, key: &'static str, to: Option<bool>, now: bool) {
        if self.facts.sensor {
            crate::util::config_set(key, json!(to.unwrap_or(!now)));
        }
        self.publish(h);
    }
}

impl Service for Rotation {
    fn name(&self) -> &'static str {
        "Rotation"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["rotation"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["rotation"]
    }
    fn start(&mut self, h: &mut Host) {
        self.look();
        self.settings(h);
        self.load();
        spawn_hypr_events(&["custom"], h.sender("Rotation"));
        if self.turn != 0 {
            h.ask("displays.turn", json!([self.turn]));
        }
        self.follow(h);
        after(h.sender("Rotation"), 20_000, M::Look);
    }
    fn config_changed(&mut self, h: &mut Host) {
        let before = self.facts;
        self.settings(h);
        if self.facts != before {
            self.follow(h);
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call.split_once('.').map(|x| x.1).unwrap_or("") {
            "set" => self.set(h, "displays.autoRotate", args[0].as_bool(), self.facts.on),
            "lock" => self.set(h, "displays.rotationLock", args[0].as_bool(), self.facts.locked),
            // (through Software Update's job, as every package Settings adds)
            "install" => {
                if updates_running() || !self.facts.sensor {
                    return;
                }
                self.install_asked = true;
                self.install_error.clear();
                h.ask("updates.update", json!([["--install", "iio-sensor-proxy"]]));
                self.publish(h);
            }
            "updatesFinished" => {
                self.look();
                if std::mem::take(&mut self.install_asked) {
                    let j = &args[0];
                    if self.facts.ready {
                        self.install_error.clear();
                        crate::util::config_set("displays.autoRotate", json!(true)); // (what it was installed for)
                    } else {
                        self.install_error = [&j["error"], &j["text"]].iter().filter_map(|v| v.as_str()).find(|s| !s.is_empty()).unwrap_or("The install didn't finish.").to_string();
                    }
                }
                self.follow(h);
            }
            other => eprintln!("tessera-ui: rotation: no call {other}"),
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        let to = args.first().and_then(|a| match a.as_str() {
            "on" | "true" => Some(true),
            "off" | "false" => Some(false),
            _ => None,
        });
        match func {
            "status" => return Some(h.state("rotation").to_string()),
            "set" | "toggle" => self.set(h, "displays.autoRotate", to, self.facts.on),
            "lock" => self.set(h, "displays.rotationLock", to, self.facts.locked),
            _ => return Some(format!("rotation: no function {func} (status, set [on|off], lock [on|off])")),
        }
        (!self.facts.sensor).then(|| "This computer has no sensor that tells which way it's held.".to_string())
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Raw>() {
            Ok(e) => {
                // (hl.dsp.event in displays.lua)
                let folded = match e.data.as_str() {
                    "tessera-tablet,1" => true,
                    "tessera-tablet,0" => false,
                    _ => return,
                };
                if folded != self.facts.folded {
                    self.facts.folded = folded;
                    self.save();
                    self.follow(h);
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Line(g, l) => {
                if g != self.watch_gen {
                    return;
                }
                self.failed = 0;
                // (flat on a table: as it was)
                self.held = orientation_in(&l).and_then(turn_for);
                self.held_gen += 1;
                if self.held.is_some_and(|t| t != self.turn) {
                    after(h.sender("Rotation"), HELD_MS, M::Held(self.held_gen));
                }
            }
            M::Held(g) => {
                if g == self.held_gen {
                    if let Some(t) = self.held {
                        self.turn_to(h, t);
                        self.publish(h);
                    }
                }
            }
            M::Ended(g) => {
                if g == self.watch_gen {
                    self.watch = None;
                    self.failed += 1;
                    if self.failed <= 3 {
                        after(h.sender("Rotation"), 10_000, M::Retry);
                    } else {
                        eprintln!("tessera-ui: rotation: monitor-sensor keeps ending; the screen stays as it is until the setting changes");
                    }
                }
            }
            M::Retry => self.follow(h),
            M::Look => {
                let before = self.facts;
                self.look();
                if self.facts != before {
                    self.follow(h);
                }
            }
        }
    }
    fn quit(&mut self, _h: &mut Host) {
        self.asleep();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_monitor_sensor_says() {
        let turn = |l: &str| orientation_in(l).and_then(turn_for);
        assert_eq!(turn("=== Has accelerometer (orientation: normal, tilt: vertical)"), Some(0));
        assert_eq!(turn("=== Has accelerometer (orientation: right-up)"), Some(3), "before 3.7 it said no tilt");
        assert_eq!(turn("    Accelerometer orientation changed: left-up"), Some(1));
        assert_eq!(turn("    Accelerometer orientation changed: bottom-up"), Some(2));
        assert_eq!(turn("    Accelerometer orientation changed: undefined"), None);
        for l in ["    Waiting for iio-sensor-proxy to appear", "+++ iio-sensor-proxy appeared", "=== No accelerometer", "    Tilt changed: face-up"] {
            assert_eq!(orientation_in(l), None, "{l}");
        }
    }

    #[test]
    fn the_sensor_in_the_screen() {
        let root = std::env::temp_dir().join(format!("tessera-rotation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(!has_accelerometer(&root), "no iio at all");
        let dev = |n: &str, files: &[(&str, &str)]| {
            let d = root.join("sys/bus/iio/devices").join(n);
            std::fs::create_dir_all(d.join("scan_elements")).unwrap();
            for (f, t) in files {
                std::fs::write(d.join(f), t).unwrap();
            }
        };
        dev("iio:device0", &[("name", "als\n"), ("in_illuminance_raw", "12\n")]);
        assert!(!has_accelerometer(&root), "a light sensor");
        dev("iio:device1", &[("in_accel_x_raw", "3\n"), ("label", "accel-base\n")]);
        dev("iio:device2", &[("in_accel_x_raw", "3\n"), ("location", "base\n")]);
        assert!(!has_accelerometer(&root), "in the keyboard half");
        dev("iio:device3", &[("scan_elements/in_accel_x_en", "0\n")]);
        assert!(has_accelerometer(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_tablet_switch() {
        assert!(has_tablet_switch("N: Name=\"Intel HID switches\"\nB: EV=21\nB: SW=2\n"));
        assert!(has_tablet_switch("B: SW=3\n"), "with the lid's");
        assert!(!has_tablet_switch("N: Name=\"Lid Switch\"\nB: SW=1\n"));
        assert!(!has_tablet_switch("B: KEY=2\n") && !has_tablet_switch(""));
    }

    #[test]
    fn when_the_screen_turns() {
        let f = Facts { sensor: true, ready: true, on: true, ..Facts::default() };
        assert_eq!(wants(&f), Want::Follow, "a tablet, or a 2-in-1 whose kernel doesn't tell");
        assert_eq!(wants(&Facts { switch: true, ..f }), Want::Upright, "a laptop on a lap");
        assert_eq!(wants(&Facts { switch: true, folded: true, ..f }), Want::Follow);
        assert_eq!(wants(&Facts { switch: true, unfolded_too: true, ..f }), Want::Follow);
        // locked: as it is, folded or not; switched off: back to normal, locked or not
        assert_eq!(wants(&Facts { locked: true, switch: true, ..f }), Want::Stay);
        assert_eq!(wants(&Facts { on: false, locked: true, folded: true, ..f }), Want::Upright);
        assert_eq!(wants(&Facts { sensor: false, ..f }), Want::Upright);
        assert_eq!(wants(&Facts { ready: false, ..f }), Want::Upright);
    }
}
