//! The kernel's power supplies (/sys/class/power_supply), read directly where
//! UPower isn't asked: which are the computer's own batteries (BAT0, BAT1,
//! CMB0…: any name, type Battery, not a mouse's or headset's, which say scope
//! Device), whether it runs on mains (an adapter of any name: AC, ACAD, ADP1,
//! or a USB-C port), and the level over all its batteries. A desktop has
//! none; a UPS (type UPS) isn't the computer's battery either.

use std::path::{Path, PathBuf};

pub const CLASS: &str = "/sys/class/power_supply";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Supply {
    pub name: String,
    pub path: PathBuf,
    /// Battery, Mains, USB, UPS…
    pub kind: String,
    /// a peripheral's (scope Device: a mouse, a headset, a phone)
    pub peripheral: bool,
    /// an adapter's `online`
    pub online: Option<bool>,
    /// a battery's Charging, Discharging, Full, Not charging, Unknown
    pub status: String,
    pub capacity: Option<f64>,
    /// energy (µWh) or charge (µAh) now and when full, whichever it reports
    pub now: Option<f64>,
    pub full: Option<f64>,
    /// an empty battery bay (`present` 0): some drivers keep its folder
    pub absent: bool,
    /// a battery's charge limit, charge_control_end_threshold (percent)
    pub end_threshold: Option<f64>,
}

impl Supply {
    /// One of the computer's own batteries
    pub fn system_battery(&self) -> bool {
        self.kind == "Battery" && !self.peripheral && !self.absent
    }
    /// An adapter that can power the computer (not a UPS: that one feeds it
    /// mains through its own Mains supply, when it says anything)
    pub fn adapter(&self) -> bool {
        !self.peripheral && matches!(self.kind.as_str(), "Mains" | "USB" | "USB_C" | "USB_PD" | "USB_PD_DRP" | "BrickID" | "Wireless")
    }
}

fn text(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
fn num(p: &Path) -> Option<f64> {
    text(p)?.parse().ok()
}

/// Every supply under `root` (CLASS, or a test's folder), sorted by name;
/// none when it can't be read
pub fn read(root: &Path) -> Vec<Supply> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<Supply> = rd
        .flatten()
        .map(|e| {
            let p = e.path();
            Supply {
                name: e.file_name().to_string_lossy().into_owned(),
                kind: text(&p.join("type")).unwrap_or_default(),
                peripheral: text(&p.join("scope")).is_some_and(|s| s == "Device"),
                online: num(&p.join("online")).map(|v| v > 0.0),
                status: text(&p.join("status")).unwrap_or_default(),
                capacity: num(&p.join("capacity")),
                now: num(&p.join("energy_now")).or_else(|| num(&p.join("charge_now"))),
                full: num(&p.join("energy_full")).or_else(|| num(&p.join("charge_full"))),
                absent: num(&p.join("present")) == Some(0.0),
                end_threshold: num(&p.join("charge_control_end_threshold")),
                path: p,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub has_battery: bool,
    /// running on its batteries (no adapter online, one discharging)
    pub on_battery: bool,
    /// 0..100 over all its batteries; -1 without one (or unknown)
    pub percent: i32,
}

pub fn summary(supplies: &[Supply]) -> Summary {
    let bats: Vec<&Supply> = supplies.iter().filter(|s| s.system_battery()).collect();
    if bats.is_empty() {
        return Summary { has_battery: false, on_battery: false, percent: -1 };
    }
    let adapters: Vec<&Supply> = supplies.iter().filter(|s| s.adapter()).collect();
    let discharging = bats.iter().any(|b| b.status == "Discharging");
    // (an adapter that says it's online wins; without any adapter listed,
    // the batteries' own word)
    let on_battery = if adapters.iter().any(|a| a.online.is_some()) { !adapters.iter().any(|a| a.online == Some(true)) && !bats.iter().any(|b| b.status == "Charging") } else { discharging };
    // two batteries (ThinkPads): by what they hold, else their levels' mean
    let percent = if bats.iter().all(|b| b.now.is_some() && b.full.is_some_and(|f| f > 0.0)) {
        let (n, f) = bats.iter().fold((0.0, 0.0), |(n, f), b| (n + b.now.unwrap(), f + b.full.unwrap()));
        Some(100.0 * n / f)
    } else {
        let caps: Vec<f64> = bats.iter().filter_map(|b| b.capacity).collect();
        (!caps.is_empty()).then(|| caps.iter().sum::<f64>() / caps.len() as f64)
    };
    Summary { has_battery: true, on_battery, percent: percent.map_or(-1, |p| p.round().clamp(0.0, 100.0) as i32) }
}

/// UPower's number for what the computer's batteries do: 1 charging, 2
/// discharging, 4 full, 5 plugged in and held, 0 not said
pub fn state(supplies: &[Supply]) -> u32 {
    let bats: Vec<&Supply> = supplies.iter().filter(|s| s.system_battery()).collect();
    let any = |w: &str| bats.iter().any(|b| b.status == w);
    if any("Charging") {
        1
    } else if any("Discharging") {
        2
    } else if !bats.is_empty() && bats.iter().all(|b| b.status == "Full") {
        4
    } else if any("Not charging") || any("Full") {
        5
    } else {
        0
    }
}

/// Whether the computer is on mains, and the charge limit it's set to
/// (#437: "Plugged in, not charging · Held at 80%")
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mains {
    /// any adapter online (None: no adapter says either way)
    pub plugged: Option<bool>,
    /// the charge limit below 100 % (charge_control_end_threshold), the
    /// lowest of its batteries'; None when there's none or it's 100
    pub limit: Option<u8>,
}

pub fn mains(supplies: &[Supply]) -> Mains {
    let adapters: Vec<&Supply> = supplies.iter().filter(|s| s.adapter() && s.online.is_some()).collect();
    let plugged = (!adapters.is_empty()).then(|| adapters.iter().any(|a| a.online == Some(true)));
    let limit = supplies
        .iter()
        .filter(|s| s.system_battery())
        .filter_map(|s| s.end_threshold)
        .filter(|t| *t >= 1.0 && *t < 100.0)
        .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))))
        .map(|t| t.round() as u8);
    Mains { plugged, limit }
}

#[cfg(test)]
pub mod fixture {
    use std::path::{Path, PathBuf};

    /// A fake /sys/class/power_supply: each (name, [(file, value)])
    pub fn class(tag: &str, supplies: &[(&str, &[(&str, &str)])]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tessera-ps-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (name, files) in supplies {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in *files {
                std::fs::write(d.join(f), format!("{v}\n")).unwrap();
            }
        }
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    pub fn clean(root: &Path) {
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{class, clean};
    use super::*;

    #[test]
    fn a_desktop_has_no_battery() {
        let r = class("desktop", &[]);
        assert_eq!(summary(&read(&r)), Summary { has_battery: false, on_battery: false, percent: -1 });
        assert!(read(&r.join("missing")).is_empty());
        clean(&r);
        // only a UPS and a wireless mouse's battery: still none of its own
        let r = class("ups", &[("ups0", &[("type", "UPS"), ("status", "Discharging"), ("capacity", "90")]), ("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("status", "Discharging"), ("capacity", "40")])]);
        assert_eq!(summary(&read(&r)), Summary { has_battery: false, on_battery: false, percent: -1 });
        clean(&r);
    }

    #[test]
    fn empty_bays_and_states() {
        let bat = |st: &'static str| -> Vec<(&'static str, &'static str)> { vec![("type", "Battery"), ("status", st), ("capacity", "40"), ("present", "1")] };
        let of = |tag: &str, l: &[(&str, &[(&str, &str)])]| {
            let r = class(tag, l);
            let s = read(&r);
            clean(&r);
            s
        };
        // the second bay is empty: not half of an average
        let s = of("bay", &[("BAT0", &bat("Discharging")), ("BAT1", &[("type", "Battery"), ("present", "0"), ("capacity", "0"), ("status", "Unknown")])]);
        assert_eq!(summary(&s), Summary { has_battery: true, on_battery: true, percent: 40 });
        assert_eq!(state(&s), 2);
        // charge_* (µAh), no rate at all, a name of its own (Apple silicon, ARM laptops)
        let s = of("charge", &[("macsmc-battery", &[("type", "Battery"), ("status", "Charging"), ("charge_now", "3000000"), ("charge_full", "4000000"), ("capacity", "74")])]);
        assert_eq!((summary(&s).percent, state(&s)), (75, 1));
        assert_eq!(state(&of("st4", &[("BAT0", &bat("Full"))])), 4);
        assert_eq!(state(&of("st5", &[("BAT0", &bat("Not charging")), ("BAT1", &bat("Full"))])), 5);
        assert_eq!((state(&of("st0", &[("BAT0", &bat("Unknown"))])), state(&[])), (0, 0));
    }

    #[test]
    fn two_batteries_and_odd_adapter_names() {
        // a ThinkPad: BAT0 + BAT1 by energy, adapter "AC" offline
        let r = class(
            "tp",
            &[
                ("AC", &[("type", "Mains"), ("online", "0")]),
                ("BAT0", &[("type", "Battery"), ("status", "Discharging"), ("energy_now", "10000000"), ("energy_full", "20000000"), ("capacity", "50")]),
                ("BAT1", &[("type", "Battery"), ("status", "Unknown"), ("energy_now", "20000000"), ("energy_full", "20000000"), ("capacity", "100")]),
            ],
        );
        assert_eq!(summary(&read(&r)), Summary { has_battery: true, on_battery: true, percent: 75 });
        clean(&r);
        // "ACAD" plugged in, the battery reports charge, not energy; a mouse's battery is left out
        let r = class(
            "acad",
            &[
                ("ACAD", &[("type", "Mains"), ("online", "1")]),
                ("BAT1", &[("type", "Battery"), ("status", "Not charging"), ("capacity", "80")]),
                ("hid-mouse-battery", &[("type", "Battery"), ("scope", "Device"), ("capacity", "5")]),
            ],
        );
        assert_eq!(summary(&read(&r)), Summary { has_battery: true, on_battery: false, percent: 80 });
        clean(&r);
        // "ADP1" offline, a USB-C port online: on mains
        let r = class("adp", &[("ADP1", &[("type", "Mains"), ("online", "0")]), ("ucsi-source-psy-USBC000:001", &[("type", "USB"), ("online", "1")]), ("CMB0", &[("type", "Battery"), ("status", "Charging"), ("capacity", "33")])]);
        assert_eq!(summary(&read(&r)), Summary { has_battery: true, on_battery: false, percent: 33 });
        clean(&r);
        // no adapter listed at all: the battery's own status
        let r = class("noac", &[("BAT0", &[("type", "Battery"), ("status", "Discharging"), ("capacity", "61")])]);
        assert_eq!(summary(&read(&r)), Summary { has_battery: true, on_battery: true, percent: 61 });
        assert_eq!(mains(&read(&r)), Mains { plugged: None, limit: None });
        clean(&r);
    }

    #[test]
    fn plugged_in_and_the_charge_limit() {
        // held at 80 %: plugged in, the battery not charging
        let r = class(
            "limit",
            &[
                ("AC", &[("type", "Mains"), ("online", "1")]),
                ("BAT0", &[("type", "Battery"), ("status", "Not charging"), ("capacity", "80"), ("charge_control_end_threshold", "80")]),
                // (a mouse's limit is not the computer's)
                ("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("charge_control_end_threshold", "50")]),
            ],
        );
        assert_eq!(mains(&read(&r)), Mains { plugged: Some(true), limit: Some(80) });
        clean(&r);
        // unplugged; a limit of 100 is no limit; a USB-C port counts
        let r = class("nolimit", &[("ADP1", &[("type", "Mains"), ("online", "0")]), ("BAT0", &[("type", "Battery"), ("charge_control_end_threshold", "100")])]);
        assert_eq!(mains(&read(&r)), Mains { plugged: Some(false), limit: None });
        clean(&r);
        let r = class("usbc", &[("ADP1", &[("type", "Mains"), ("online", "0")]), ("ucsi-source-psy-USBC000:001", &[("type", "USB"), ("online", "1")]), ("BAT0", &[("type", "Battery"), ("charge_control_end_threshold", "60")]), ("BAT1", &[("type", "Battery"), ("charge_control_end_threshold", "75")])]);
        assert_eq!(mains(&read(&r)), Mains { plugged: Some(true), limit: Some(60) });
        clean(&r);
    }
}
