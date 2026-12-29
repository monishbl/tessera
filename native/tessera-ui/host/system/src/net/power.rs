//! Battery & Power (replaces services/Power.qml; the decisions are
//! power_policy.rs, services/PowerPolicy.js): one place that decides the
//! energy mode, and the battery's idle, lid and critical-battery behaviour.
//!
//! Energy mode: everyone who wants a say asks here instead of setting the
//! power daemon themselves, and one answer wins (power_policy::resolve):
//! Cool-down when hot, then the battery saver, then your own choice or Game
//! Mode, whichever came last. A change made outside Tessera (powerprofilesctl)
//! counts as your choice. The dev sandbox never sets the mode. Without
//! power-profiles-daemon there are no modes to set.
//!
//! The battery is core's services::status::Battery (UPower); the daemon's
//! profile is read over D-Bus on a thread (net.hadess.PowerProfiles, or
//! UPower's own name for it) and set with `powerprofilesctl set`.
//!
//! Battery saver (the shell's, not the energy mode): on battery at or below
//! power.saverLevel (Auto), always on battery, or only by hand; plugging in
//! ends it (power_policy::Saver). It sets core's saver flag (saver.rs: 60 Hz,
//! Reduce motion, slower background refreshes) and has every part read the
//! settings again; with power.saverProfile it also asks for Low Power.
//!
//! Calls (prefix "power"): setMode(mode), ask({owner, mode, why, until}),
//! release(owner), saverOn, saverToggle, saverOff, energyUsers(delta),
//! clearEnergy, syncGuard, idleLater. From System (read off the bus under "system"): gameMode,
//! keepAwake. Asks of others: system.power(["sleep"|"lock"]), sound.play
//! (["battery"]), island.post. State on the bus as "power": {hasBattery,
//! percent, onBattery, mode, modeName, why, winner, requests, ppd,
//! hasPerformance, profile, stage, guardActive, guardError, ownHypridle,
//! userHypridle, energyApps, energyMinutes, lidMine, saver {on, mode,
//! level, byHand}}.

use super::common::*;
use super::power_policy as policy;
use super::power_policy::Request;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::BTreeMap;
use std::time::Duration;
use tessera_core::host::{Host, Service};
use tessera_core::services::status::Battery;

const NAME: &str = "Power";

pub fn mode_name(mode: &str) -> String {
    let name = match mode {
        "power-saver" => "Low Power",
        "balanced" => "Balanced",
        "performance" => "Performance",
        m => m,
    };
    name.to_string()
}

/// Config.options.power with the QML's defaults filled in
pub fn cfg_with_defaults(raw: &Value) -> Value {
    let mut c = json!({
        // (batterySaver: the older "Low Power when the battery is low", folded
        // into Battery saver on 27 Nov, #920: off unless a file still says so;
        // common.rs upgrades moves it over)
        "mode": "balanced", "batterySaver": false, "batterySaverAuto": false, "batterySaverLevel": 20, "gamePerformance": true, "critical": true,
        "idleDimAc": 300, "idleLockAc": 600, "idleOffAc": 600, "idleSleepAc": 0,
        "idleDimBattery": 120, "idleLockBattery": 300, "idleOffBattery": 300, "idleSleepBattery": 900,
        "lidAc": "sleep", "lidBattery": "sleep", "lidExternal": "nothing", "lidCaffeine": "lock", "passwordAfterSleep": 0, "appEnergy": true,
        "saver": "auto", "saverLevel": 20, "saverProfile": false,
    });
    if let Some(o) = raw["power"].as_object() {
        for (k, v) in o {
            if !v.is_null() {
                c[k] = v.clone();
            }
        }
    }
    c
}

/// The settings that rewrite the idle listeners
fn idle_key(c: &Value) -> String {
    let keys = ["idleDimAc", "idleLockAc", "idleOffAc", "idleSleepAc", "idleDimBattery", "idleLockBattery", "idleOffBattery", "idleSleepBattery", "passwordAfterSleep"];
    keys.iter().map(|k| c[*k].to_string()).collect::<Vec<_>>().join(",")
}

// ── The power daemon, over D-Bus ───────────────────────────────────────────

enum M {
    /// (profile, has a Performance profile); None: no daemon
    Ppd(Option<(String, bool)>),
    GuardDone(String),
    IdleDone(String),
    IdleWrite,
    LidClosed,
    CanSleep(bool),
    LidOpened,
    /// logind's lid inhibitor and the lid's state, asked for off the UI
    /// thread for the lid watch of that number
    LidHeld(u64, Option<zbus::zvariant::OwnedFd>, Option<bool>),
    /// the lid as logind has it now (after a wake), for that watch
    LidRead(u64, Option<bool>),
    /// the lid as logind has it after a "closed", for that watch
    LidShut(u64, Option<bool>),
    /// the lid watch of that number (gdbus monitor) ended by itself
    LidWatchEnded(u64),
    Report(String),
    /// the notification's Turn off
    SaverOff,
    /// the daemon didn't take this mode; what it has instead (None: unread)
    Refused(String, Option<(String, bool)>),
}

fn ppd_read(conn: &zbus::blocking::Connection, dest: &'static str, path: &'static str) -> zbus::Result<(String, bool)> {
    use zbus::proxy::CacheProperties;
    let p = zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(conn).destination(dest)?.path(path)?.interface(dest)?.cache_properties(CacheProperties::No).build()?;
    let active: String = p.get_property("ActiveProfile")?;
    let profiles: Vec<std::collections::HashMap<String, zbus::zvariant::OwnedValue>> = p.get_property("Profiles").unwrap_or_default();
    let perf = profiles.iter().any(|m| m.get("Profile").and_then(|v| String::try_from(v.clone()).ok()).as_deref() == Some("performance"));
    Ok((active, perf))
}

const PPD_NAMES: [(&str, &str); 2] = [("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"), ("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles")];

/// Set the energy mode over D-Bus, as powerprofilesctl does (TuneD's
/// tuned-ppd and older daemons answer the same names, without always
/// shipping powerprofilesctl); powerprofilesctl only when neither answers.
/// Whether it was taken (blocks: the setter's thread)
fn set_profile(mode: &str) -> bool {
    // (core's one system-bus connection, not a new one per change)
    let set = tessera_core::inhibit::system_bus().is_some_and(|conn| {
        PPD_NAMES.iter().any(|(dest, path)| conn.call_method(Some(*dest), *path, Some("org.freedesktop.DBus.Properties"), "Set", &(*dest, "ActiveProfile", zbus::zvariant::Value::from(mode))).is_ok())
    });
    set || (tessera_core::util::on_path("powerprofilesctl")
        && std::process::Command::new("powerprofilesctl").args(["set", mode]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()))
}

/// The thread that sets the energy mode, one at a time: a mode the daemon
/// refuses (polkit, a daemon that went away) is said, and its real mode read
/// back for the menus (they showed the new mode while the computer stayed in
/// the old one; #607)
fn spawn_setter(send: impl Fn(Box<dyn Any + Send>) + Send + 'static) -> std::sync::mpsc::Sender<String> {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for mode in rx {
            if set_profile(&mode) {
                continue;
            }
            eprintln!("Power: couldn't set the energy mode to {mode}");
            tessera_core::util::notify("Battery & Power", "dialog-error", "", "Couldn't change the energy mode", &format!("The power daemon didn't take “{}”. Try again, or check that power-profiles-daemon is running.", mode_name(&mode)));
            let now = tessera_core::inhibit::system_bus().and_then(|conn| PPD_NAMES.iter().find_map(|(d, p)| ppd_read(&conn, *d, *p).ok()));
            send(Box::new(M::Refused(mode, now)));
        }
    });
    tx
}

fn spawn_ppd(send: impl Fn(Box<dyn Any + Send>) + Send + Clone + 'static) {
    // (tries in a row that found no daemon: TLP, auto-cpufreq or none at all
    // is asked less and less often, 30 s up to 8 min, and said once)
    let mut misses = 0u32;
    std::thread::spawn(move || loop {
        let run = || -> zbus::Result<()> {
            let conn = zbus::blocking::Connection::system()?;
            let names = [("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"), ("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles")];
            let (dest, path, _) = names
                .iter()
                .find_map(|(d, p)| ppd_read(&conn, *d, *p).ok().map(|r| (*d, *p, r)))
                .ok_or_else(|| zbus::Error::Failure("no power-profiles-daemon".into()))?;
            // Its owner coming and going (stopped or removed while the shell
            // runs: no more PropertiesChanged would ever say so, and the
            // menus offered modes that could no longer be set). The rule
            // first, then the reading, so a stop in between isn't missed
            let owner_rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .sender("org.freedesktop.DBus")?
                .interface("org.freedesktop.DBus")?
                .member("NameOwnerChanged")?
                .arg(0, dest)?
                .build();
            let mut owners = zbus::blocking::MessageIterator::for_match_rule(owner_rule, &conn, Some(8))?;
            let first = ppd_read(&conn, dest, path)?;
            send(Box::new(M::Ppd(Some(first.clone()))));
            // its changes, on a thread of their own (the rule follows the
            // name to a daemon started again under it)
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (d2, s2, c2) = (done.clone(), send.clone(), conn.clone());
            std::thread::spawn(move || {
                let watch = || -> zbus::Result<()> {
                    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(dest)?.interface("org.freedesktop.DBus.Properties")?.member("PropertiesChanged")?.build();
                    let mut signals = zbus::blocking::MessageIterator::for_match_rule(rule, &c2, Some(16))?;
                    let mut last = first;
                    // (a change between the first reading and the rule)
                    let mut look = true;
                    loop {
                        if d2.load(std::sync::atomic::Ordering::SeqCst) {
                            return Ok(());
                        }
                        if look {
                            if let Ok(now) = ppd_read(&c2, dest, path) {
                                if now != last {
                                    s2(Box::new(M::Ppd(Some(now.clone()))));
                                    last = now;
                                }
                            }
                        }
                        look = signals.next().is_some();
                        if !look {
                            return Ok(());
                        }
                    }
                };
                let _ = watch();
            });
            let gone = |done: &std::sync::atomic::AtomicBool| done.store(true, std::sync::atomic::Ordering::SeqCst);
            while let Some(m) = owners.next() {
                let m = match m {
                    Ok(m) => m,
                    Err(e) => {
                        gone(&done);
                        return Err(e);
                    }
                };
                let body = m.body();
                let Ok((_, _, new)) = body.deserialize::<(String, String, String)>() else { continue };
                if new.is_empty() {
                    // (gone: no modes to offer until it is back)
                    send(Box::new(M::Ppd(None)));
                } else if let Ok(now) = ppd_read(&conn, dest, path) {
                    // (back under the same name)
                    send(Box::new(M::Ppd(Some(now))));
                }
            }
            gone(&done);
            Ok(())
        };
        if run().is_err() {
            if misses == 0 {
                send(Box::new(M::Ppd(None)));
            }
            misses = misses.saturating_add(1);
        } else {
            misses = 0;
        }
        std::thread::sleep(ppd_wait(misses));
    });
}

/// The bar's energy button's next mode after `profile`
fn cycle_next(profile: &str, has_perf: bool) -> &'static str {
    match profile {
        "power-saver" => "balanced",
        "balanced" if has_perf => "performance",
        _ => "power-saver",
    }
}

/// UPower's battery state as 'on battery': 2 discharging, 3 empty; 1, 4, 5
/// charging, full, not charging; 0 unknown and 6 pending discharge (a moment's
/// reading of some firmware) change nothing, so they never look like a charger
pub fn on_battery_state(state: u32, before: bool) -> bool {
    match state {
        2 | 3 => true,
        0 | 6 => before,
        _ => false,
    }
}

/// The wait before power-profiles-daemon is looked for again after `misses` failed looks
pub fn ppd_wait(misses: u32) -> Duration {
    Duration::from_secs(30u64 << misses.saturating_sub(1).min(4))
}

/// (no battery reading yet)
const NO_STATE: u32 = u32::MAX;

pub struct Power {
    cfg: Value,
    requests: BTreeMap<String, Request>,
    manual_since: f64,
    /// power-profiles-daemon answered (true until it is known not to)
    ppd: bool,
    profile: String,
    has_perf: bool,
    applied: String,
    applied_at: f64,
    last_mode: String,
    battery: Battery,
    prev_low: bool,
    prev_on_battery: bool,
    prev_state: u32,
    prev_percent: f64,
    saver_dismissed: bool,
    warned: u8,
    /// the battery's alerts, once per mark per discharge
    marks: policy::BatteryAlerts,
    /// a battery alert went out as a notification (taken back when plugged in)
    notified: bool,
    guard_active: bool,
    guard_error: String,
    guard_synced: bool,
    own_hypridle: bool,
    idle_key: String,
    idle_timer: slint::Timer,
    /// logind can put it to sleep (CanSuspend; true until it has said)
    can_sleep: bool,
    /// it has a lid (its settings aren't shown without one)
    has_lid: bool,
    lid: Vec<Watch>,
    /// logind's lid inhibitor, held by this process (closes with it)
    lid_fd: Option<zbus::zvariant::OwnedFd>,
    /// the lid's state while Tessera handles it, and the closed-lid guard
    lid_is_closed: bool,
    /// asks to sleep since the lid closed, and when (policy::LidGuard)
    lid_guard: policy::LidGuard,
    /// which lid watch this is (answers for an older one are dropped), when
    /// it started, its quick ends in a row, and no new one before this time
    lid_run: u64,
    lid_started: f64,
    lid_quick: u32,
    lid_rest_until: f64,
    hot_since: f64,
    energy_users: i32,
    energy_apps: Value,
    energy_minutes: i64,
    /// the last 24 hours' and the last 7 days' top apps (app-energy.py
    /// report's "day" and "week"), and how much each covers
    energy_day: Value,
    energy_week: Value,
    energy_span: (i64, i64),
    ticks: u64,
    reporting: bool,
    last: Value,
    /// the shell's battery saver
    saver: policy::Saver,
    /// its Low Power let go by the bar's energy button, until it turns off
    saver_released: bool,
    /// the setter's thread (spawn_setter)
    setter: Option<std::sync::mpsc::Sender<String>>,
}

impl Default for Power {
    fn default() -> Self {
        Self {
            cfg: cfg_with_defaults(&Value::Null),
            requests: BTreeMap::new(),
            manual_since: 0.0,
            ppd: true,
            profile: String::new(),
            has_perf: false,
            applied: String::new(),
            applied_at: 0.0,
            last_mode: String::new(),
            battery: Battery::default(),
            prev_low: false,
            prev_on_battery: false,
            prev_state: NO_STATE,
            prev_percent: -1.0,
            saver_dismissed: false,
            warned: 0,
            marks: policy::BatteryAlerts::default(),
            notified: false,
            guard_active: false,
            guard_error: String::new(),
            guard_synced: false,
            own_hypridle: false,
            idle_key: String::new(),
            idle_timer: Default::default(),
            can_sleep: true,
            has_lid: tessera_core::inhibit::has_lid(std::path::Path::new("/")),
            lid: vec![],
            lid_fd: None,
            lid_is_closed: false,
            lid_guard: policy::LidGuard::default(),
            lid_run: 0,
            lid_started: 0.0,
            lid_quick: 0,
            lid_rest_until: 0.0,
            hot_since: 0.0,
            energy_users: 0,
            energy_apps: json!([]),
            energy_minutes: 0,
            energy_day: json!([]),
            energy_week: json!([]),
            energy_span: (0, 0),
            ticks: 0,
            reporting: false,
            saver_released: false,
            setter: None,
            last: Value::Null,
            saver: policy::Saver::default(),
        }
    }
}

impl Power {
    fn has_battery(&self) -> bool {
        self.battery.present
    }
    fn percent(&self) -> f64 {
        if !self.has_battery() {
            -1.0
        } else {
            // (UPower's Percentage is 0..100: 1% is 1, not a fraction)
            self.battery.percent
        }
    }
    fn on_battery(&self) -> bool {
        self.has_battery() && on_battery_state(self.battery.state, self.prev_on_battery)
    }
    fn caffeine() -> bool {
        crate::bus::field("system", "keepAwake") == true
    }
    fn game_mode() -> bool {
        crate::bus::field("system", "gameMode") == true
    }

    fn winner(&self) -> Request {
        let mut all: Vec<Request> = self.requests.values().cloned().collect();
        all.push(Request { owner: "manual".into(), mode: self.cfg["mode"].as_str().unwrap_or("balanced").into(), priority: 20, since: self.manual_since, until: 0.0, why: String::new() });
        policy::resolve(&all, now_ms())
    }
    fn mode(&self) -> String {
        policy::fit(&self.winner().mode, self.has_perf)
    }

    /// Power.ask(owner, mode, why, until)
    fn ask_mode(&mut self, owner: &str, mode: &str, why: &str, until: f64) {
        let since = match self.requests.get(owner) {
            Some(r) if r.mode == mode => r.since,
            _ => now_ms(),
        };
        self.requests.insert(owner.into(), Request { owner: owner.into(), mode: mode.into(), priority: policy::priority(owner), since, until, why: why.into() });
    }
    fn release(&mut self, owner: &str) {
        self.requests.remove(owner);
    }

    /// Your choice: saved, and newer than Game Mode. It also ends the battery
    /// saver until you plug in again.
    fn set_mode(&mut self, mode: &str) {
        self.manual_since = now_ms();
        self.cfg["mode"] = json!(mode);
        crate::util::config_set("power.mode", json!(mode));
        self.release("battery");
    }

    fn saver_on(&mut self) {
        let why = format!("battery at {}%", self.percent().round());
        self.ask_mode("battery", "power-saver", &why, 0.0);
    }

    /// Low Power at its level (power.batterySaverLevel): on by itself
    /// (batterySaverAuto) or offered. True when it posted an alert; `quiet`:
    /// another alert speaks for this moment (the saver's notice), so Low
    /// Power comes on without one of its own and nothing is offered.
    fn offer_saver(&mut self, h: &mut Host, quiet: bool) -> bool {
        if !self.low() || !self.cfg["batterySaver"].as_bool().unwrap_or(false) || self.saver_dismissed || self.requests.contains_key("battery") || self.mode() == "power-saver" || !self.ppd {
            return false;
        }
        let auto = self.cfg["batterySaverAuto"].as_bool().unwrap_or(false);
        // One alert at the low mark, not two: while the shell's own battery
        // saver comes on by itself (its notice says so, and its "Also use Low
        // Power" setting covers the profile), this offer stays quiet
        if policy::SaverMode::from_cfg(&self.cfg) != policy::SaverMode::Off && !auto {
            return false;
        }
        self.saver_dismissed = true;
        if auto {
            self.saver_on();
        }
        if quiet {
            return false;
        }
        let p = format!("{}% left", self.percent().round());
        let color = if self.percent() <= 10.0 { accent::DANGER } else { accent::YELLOW };
        let value = (self.percent() / 100.0).clamp(0.0, 1.0);
        if auto {
            island_post(h, json!({"kind": "battery", "key": "battery", "icon": "leaf", "title": "Low Power is on", "subtitle": format!("{p} · until you plug in"), "value": value, "color": color, "severity": 0, "action": "Undo", "actionCall": "power.release", "actionArgs": ["battery"]}), 8000);
        } else {
            island_post(h, json!({"kind": "battery", "key": "battery", "icon": "leaf", "title": "Low battery", "subtitle": format!("{p} · turn on Low Power?"), "value": value, "color": color, "severity": 0, "action": "Turn on", "actionCall": "power.saverOn", "actionArgs": []}), 15000);
        }
        true
    }

    /// Applied when the answer changes; what we set is remembered, so a
    /// different profile showing up means someone else changed it
    fn apply(&mut self) {
        let mode = self.mode();
        if tessera_core::env::sandboxed() || !self.ppd {
            return;
        }
        // (each change starts the grace in which a report of the old profile
        // is the daemon catching up, not someone else's change: it was only
        // at the first, so a report arriving just after a click undid the
        // click and Low Power / Balanced took several clicks; 19 Nov)
        if self.applied != mode {
            self.applied_at = now_ms();
        }
        self.applied = mode.clone();
        if self.profile != mode {
            if let Some(tx) = &self.setter {
                let _ = tx.send(mode);
            }
        }
    }

    /// The daemon refused `mode`: the menus show what it has (`now`), and
    /// that counts as applied, so its reports aren't taken for a lag to undo
    /// (a new choice tries again)
    fn refused(&mut self, mode: &str, now: Option<(String, bool)>) {
        if self.applied != mode {
            return; // (an older choice's answer)
        }
        if let Some((profile, perf)) = now {
            self.profile = profile.clone();
            self.has_perf = perf;
            self.applied = profile;
        }
    }

    /// A battery mark reached: its one alert (power_policy::battery_alert), as
    /// an island card (kind battery, key "battery": the next mark's takes its
    /// place, and plugging in clears it) when the island shows battery
    /// alerts, else a notification; never both. Empty also sleeps.
    fn battery_alerts(&mut self, h: &mut Host, percent: f64, on_battery: bool) {
        let level = policy::saver_level(&self.cfg);
        let critical = self.cfg["critical"].as_bool().unwrap_or(true);
        let mark = policy::battery_mark(percent, on_battery, level, critical);
        let Some(mark) = self.marks.step(mark, percent, on_battery, level) else {
            self.warned = self.marks.shown().stage();
            return;
        };
        self.warned = mark.stage();
        let saver = mark == policy::BatteryMark::Saver && self.saver.came_on_by_itself(policy::SaverMode::from_cfg(&self.cfg));
        if mark == policy::BatteryMark::Saver {
            // (the Low Power offer at the same level would be a second alert:
            // it's this mark's alert when the shell's saver didn't come on)
            if self.offer_saver(h, saver) {
                return;
            }
            self.saver_dismissed = true;
        }
        let guard_sleeps = mark == policy::BatteryMark::Empty && self.guard_active && !tessera_core::env::sandboxed();
        if !guard_sleeps {
            if let Some(a) = policy::battery_alert(mark, percent, saver) {
                self.show_battery_alert(h, &a, percent);
            }
        }
        if mark == policy::BatteryMark::Empty && !self.guard_active && !tessera_core::env::sandboxed() {
            h.ask("system.power", json!(["sleep"])); // the guard does it when it's running
        }
    }

    fn show_battery_alert(&mut self, h: &mut Host, a: &policy::BatteryAlert, percent: f64) {
        if a.urgent {
            h.ask("sound.play", json!(["battery"]));
        }
        let cfg = h.cfg();
        if island_enabled(cfg) && island_wants(cfg, "battery") {
            let mut ev = json!({"kind": "battery", "key": "battery", "icon": a.icon, "title": a.title, "subtitle": a.subtitle,
                "value": (percent / 100.0).clamp(0.0, 1.0), "color": if a.urgent { accent::DANGER } else { accent::YELLOW }, "severity": a.severity});
            if let Some((label, call)) = a.action {
                ev["action"] = json!(label);
                ev["actionCall"] = json!(call);
                ev["actionArgs"] = if call == "system.power" { json!(["sleep"]) } else { json!([]) };
            }
            // (red ones stay until it's plugged in; the saver's notice goes)
            island_post(h, ev, if a.urgent { 86_400_000 } else { 8000 });
        } else if let Some(("Turn off", _)) = a.action {
            // (a notification with its Turn off: notify-send waits for the answer)
            let send = h.sender(NAME);
            self.notified = true;
            let (title, text, sev) = (a.title.to_string(), a.subtitle.clone(), format!("int:x-tessera-severity:{}", a.severity));
            std::thread::spawn(move || {
                let out = std::process::Command::new("notify-send").args(["-a", "Tessera", "-i", "battery-caution", "-h", "string:x-tessera-key:battery", "-h", &sev, "-A", "off=Turn off", "--wait", &title, &text]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
                if out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "off") {
                    send(Box::new(M::SaverOff));
                }
            });
        } else {
            // (one live entry, the battery guard's "Battery empty" too: core notify/live.rs)
            self.notified = true;
            tessera_core::util::notify_live("Tessera", "battery-caution", if a.urgent { "critical" } else { "normal" }, &tessera_core::util::Live::key("battery", a.severity), a.title, &a.subtitle);
        }
    }

    fn sync_guard(&mut self, h: &mut Host) {
        if tessera_core::env::sandboxed() || !self.has_battery() {
            return;
        }
        let send = h.sender(NAME);
        let enable = if self.cfg["critical"].as_bool().unwrap_or(true) { "enable" } else { "disable" };
        capture_then(vec!["bash".into(), crate::util::script("battery-guard-install.sh"), enable.into()], None, move |_, t| send(Box::new(M::GuardDone(t))));
    }

    fn write_idle(&mut self, h: &mut Host) {
        let lines: Vec<String> = policy::idle_listeners(&self.cfg, self.can_sleep).into_iter().map(|(s, a, t)| format!("{s} {a} {t}")).collect();
        // (no "grace" line: the lock always comes before sleep, audit #97)
        let idle_file = tessera_core::theme::config_path().parent().map(|p| p.join("idle-listeners")).unwrap_or_default();
        let user_hypridle = tessera_core::util::xdg("XDG_CONFIG_HOME", ".config").join("hypr/hypridle.conf");
        let own = crate::util::script("own-hypridle.sh");
        let script = "printf '%s\\n' \"$2\" > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; for n in tessera; do d=\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/$n-idle-$HYPRLAND_INSTANCE_SIGNATURE\"; p=$(cat \"$d/hypridle.pid\" 2>/dev/null); [ -n \"$p\" ] && [ \"$(cat /proc/$p/comm 2>/dev/null)\" = hypridle ] && kill \"$p\"; done; \"$4\" \"$3\" && echo own || echo ok";
        let send = h.sender(NAME);
        let args = [idle_file.to_string_lossy().into_owned(), lines.join("\n"), user_hypridle.to_string_lossy().into_owned(), own];
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        capture_then(sh_cmd(script, &a), None, move |_, t| send(Box::new(M::IdleDone(t))));
    }

    fn idle_later(&mut self, h: &Host) {
        let send = h.sender(NAME);
        self.idle_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(800), move || send(Box::new(M::IdleWrite))); // after a slider settles
    }

    /// Hold (or let go of) logind's lid switch, and hear the lid
    fn lid_watch(&mut self, h: &Host) {
        let mine = !tessera_core::env::sandboxed() && self.has_lid && self.has_battery() && policy::lid_needs_inhibit(&self.cfg, Self::caffeine());
        if mine && self.lid.is_empty() && now_ms() >= self.lid_rest_until {
            let send = h.sender(NAME);
            self.lid_run += 1;
            self.lid_started = now_ms();
            let run = self.lid_run;
            // (held by this process: it can't outlive the shell, so logind
            // handles the lid again the moment Tessera isn't there to. Asked
            // on the work pool over core's one system-bus connection:
            // logind's answer never holds up the frame loop, 1 s ticks,
            // Caffeine toggles)
            let held = send.clone();
            tessera_core::inhibit::hold_then("handle-lid-switch", "Lid settings (Battery & Power)", move |fd| {
                held(Box::new(M::LidHeld(run, fd, tessera_core::inhibit::lid_closed())));
            });
            let ended = send.clone();
            self.lid.push(Watch::start(
                &["gdbus", "monitor", "--system", "--dest", "org.freedesktop.login1", "--object-path", "/org/freedesktop/login1"],
                None,
                move |l| {
                    if l.contains("'LidClosed': <true>") {
                        send(Box::new(M::LidClosed));
                    } else if l.contains("'LidClosed': <false>") {
                        send(Box::new(M::LidOpened));
                    }
                },
                // (gdbus gone, killed, or the bus restarted: the lid would
                // go unheard while logind's lid switch stayed held, and a
                // closed lid did nothing)
                move |_, stopped| {
                    if !stopped {
                        ended(Box::new(M::LidWatchEnded(run)));
                    }
                },
            ));
        } else if !mine && !self.lid.is_empty() {
            self.lid_stop(h);
        }
    }

    /// Stop hearing the lid and let logind have it again
    fn lid_stop(&mut self, h: &Host) {
        // (nobody hears it open from here on: 24 Dec, Caffeine ended with the
        // lid shut and the panel stayed dark once it was opened)
        if self.lid_is_closed {
            Self::built_in_screens(h, true);
        }
        self.lid_run += 1; // (an answer still on its way is for the old watch)
        self.lid.drain(..).for_each(|w| w.stop());
        self.lid_fd = None;
        self.lid_is_closed = false;
    }

    fn built_in_screens(h: &Host, on: bool) {
        for (_, name) in h.st.outputs_now() {
            if is_built_in(&name) {
                tessera_core::services::hypr::dispatch(format!("hl.dsp.dpms({{ action = \"{}\", monitor = \"{}\" }})", if on { "enable" } else { "disable" }, name));
            }
        }
    }

    fn lid_closed(&mut self, h: &mut Host) {
        self.lid_is_closed = true;
        let external = h.st.outputs_now().iter().filter(|(_, n)| !is_built_in(n)).count();
        // (no sleep on this computer: locked and dark is what's left)
        let act = policy::lid_action(!self.on_battery(), external, &self.cfg, Self::caffeine());
        let act = match act.as_str() {
            "sleep" if !self.can_sleep => "lock",
            a => a,
        };
        if act == "sleep" {
            self.lid_guard.closed(tessera_core::util::now_ms() as f64);
            h.ask("system.power", json!(["sleep"]));
            return;
        }
        if Self::caffeine() && !self.on_battery() {
            eprintln!("tessera-ui: lid closed on the charger with Caffeine on: {act}");
        }
        if act == "lock" {
            h.ask("system.power", json!(["lock"]));
        }
        Self::built_in_screens(h, false);
    }

    /// The lid is shut and Tessera holds it from logind, yet it's awake: on
    /// battery it sleeps (an unplug after closing, a resume with the lid
    /// shut, Caffeine, a missed event: none keep it awake in a bag), on the
    /// charger when it runs hot for a minute and isn't docked. At most once a
    /// minute.
    fn closed_lid_guard(&mut self, h: &mut Host, on_battery: bool) {
        let now = tessera_core::util::now_ms() as f64;
        let held = self.lid_is_closed && self.lid_fd.is_some();
        let should = held && self.can_sleep && {
            let hot = cpu_temp_c().is_some_and(|t| t >= 90.0);
            if hot && self.hot_since == 0.0 {
                self.hot_since = now;
            } else if !hot {
                self.hot_since = 0.0;
            }
            let hot_for = if self.hot_since > 0.0 { (now - self.hot_since) / 1000.0 } else { 0.0 };
            let external = h.st.outputs_now().iter().filter(|(_, n)| !is_built_in(n)).count();
            policy::lid_should_sleep_now(!on_battery, external, hot_for)
        };
        if !held {
            self.hot_since = 0.0;
        }
        match self.lid_guard.step(now, held, should) {
            policy::LidStep::Nothing => {}
            policy::LidStep::Woke => {
                // (the lid as logind has it now, not as last heard: a lid-open
                // wake's event can come after this tick)
                // (read on the work pool: logind can be slow just after a resume)
                if self.lid_fd.is_some() {
                    let (send, run) = (h.sender(NAME), self.lid_run);
                    tessera_core::inhibit::lid_closed_then(move |closed| send(Box::new(M::LidRead(run, closed))));
                } else {
                    eprintln!("tessera-ui: awake (the lid is {}): no sleep for a minute", if self.lid_is_closed { "closed" } else { "open" });
                }
            }
            policy::LidStep::Sleep => {
                eprintln!("tessera-ui: the lid is closed and it's still awake ({}): sleeping", if on_battery { "on battery" } else { "running hot" });
                // (locks first, sleeps once the lock is confirmed)
                h.ask("system.power", json!(["sleep"]));
            }
            policy::LidStep::SleepNow => {
                // Still awake a minute after asking twice: the lock never
                // confirmed. The lid is shut, so nobody sees the desktop, and
                // the lock was asked for: sleep now rather than run the battery
                // down in a bag (17 Nov: 2 hours, 99% → 20%, hot)
                eprintln!("tessera-ui: the lid is closed, asked to sleep twice and still awake: sleeping without waiting for the lock");
                h.ask("system.power", json!(["lock"]));
                crate::sysinfo::system::run_power(&["systemctl", "suspend"], "sleep");
            }
        }
    }

    /// The shell's battery saver, for the battery as it is now: on or off,
    /// core's flag with it (every part reads the settings again: Reduce
    /// motion), Low Power with it if asked, and a notice when it came on by
    /// itself
    fn saver_step(&mut self, h: &mut Host) {
        let mode = policy::SaverMode::from_cfg(&self.cfg);
        let level = policy::saver_level(&self.cfg);
        let changed = self.saver.step(mode, level, self.percent(), self.on_battery());
        // (Low Power with it: only when asked for, and only while it's on;
        // let go by the bar's energy button until it turns off)
        if !self.saver.on {
            self.saver_released = false;
        }
        let profile = self.saver.on && self.cfg["saverProfile"].as_bool().unwrap_or(false) && self.ppd && !self.saver_released;
        if profile && !self.requests.contains_key("saver") {
            self.ask_mode("saver", "power-saver", "battery saver", 0.0);
        } else if !profile {
            self.release("saver");
        }
        if tessera_core::saver::set(self.saver.on) {
            eprintln!("tessera-ui: battery saver {} (battery at {:.0}%, {})", if self.saver.on { "on" } else { "off" }, self.percent(), if self.on_battery() { "on battery" } else { "plugged in" });
            let _ = h.st.shell.tx.send(tessera_core::Msg::ConfigChanged);
        }
        // (its notice, when it came on by itself, is the saver mark's alert: battery_alerts)
        let _ = changed;
    }

    /// A pass of the one-second tick: the battery, what depends on it
    fn tick(&mut self, h: &mut Host) {
        self.ticks += 1;
        if let Some(b) = h.st.shell.get::<Battery>() {
            self.battery = b.clone();
        }
        self.saver_step(h);
        if self.has_battery() && !self.guard_synced {
            self.guard_synced = true;
            self.sync_guard(h);
        }
        let (on_battery, percent, low) = (self.on_battery(), self.percent(), self.low());
        // The battery's alerts: one per mark (saver level, 10%, 5%, 3%), and
        // the empty one sleeps (the guard does both when it runs). After the
        // first seconds, so the island is listening.
        if self.ticks >= 5 {
            self.battery_alerts(h, percent, on_battery);
        }
        // (the Low Power offer at its own level, when that isn't the saver mark's)
        if low && !self.prev_low && self.ticks >= 5 {
            self.offer_saver(h, false);
        }
        self.prev_low = low;
        if self.prev_on_battery && !on_battery {
            self.saver_dismissed = false;
            self.release("battery");
            // plugged in: the low battery entry is over (the island resolves
            // its own; a notification is taken back here)
            if std::mem::take(&mut self.notified) {
                tessera_core::util::notify_live("Tessera", "", "low", &tessera_core::util::Live::resolved("battery", "remove"), "Battery", "Charging");
            }
        }
        // (Cool-down's "on battery" rule hears it: nothing told it, so that
        // setting did nothing; audit #50)
        if self.prev_on_battery != on_battery {
            h.ask("cooldown.battery", json!([on_battery]));
        }
        self.prev_on_battery = on_battery;
        self.closed_lid_guard(h, on_battery);
        if percent != self.prev_percent {
            self.prev_percent = percent;
            if self.requests.contains_key("battery") {
                self.saver_on(); // (the reason shows the level)
            }
        }
        // Game Mode asks for Performance
        let game_wanted = Self::game_mode() && self.cfg["gamePerformance"].as_bool().unwrap_or(true) && self.has_perf && self.ppd;
        if game_wanted && !self.requests.contains_key("game") {
            self.ask_mode("game", "performance", "Game Mode until you turn it off", 0.0);
        } else if !game_wanted {
            self.release("game");
        }
        // A note when it's full (the charger can come out): when the state
        // changes to full (Power.qml's onStateChanged), not on the first
        // reading, which posted it at every start while full
        if self.has_battery() {
            if self.battery.state == 4 && self.prev_state != 4 && self.prev_state != NO_STATE {
                tessera_core::util::notify_live("Battery", "battery-full-charged", "", &tessera_core::util::Live::key("battery-full", 0), "Fully charged", "You can unplug your computer.");
            }
            self.prev_state = self.battery.state;
        }
        self.lid_watch(h);
        // the energy mode, as it is now
        let mode = self.mode();
        if mode != self.last_mode {
            self.last_mode = mode;
            self.apply();
        }
        // Apps using significant energy: a look every 5 minutes, the report only while Settings shows it
        if self.cfg["appEnergy"].as_bool().unwrap_or(true) {
            if self.ticks % 300 == 1 {
                crate::util::run_async(&["python3", "-I", &crate::util::script("app-energy.py"), "sample"]);
            }
            if self.energy_users > 0 && self.ticks % 10 == 1 && !self.reporting {
                self.reporting = true;
                let send = h.sender(NAME);
                capture_then_within(script_cmd("app-energy.py", &["report"]), None, Some(Duration::from_secs(30)), move |_, t| send(Box::new(M::Report(t))));
            }
        }
        self.publish(h);
    }

    fn low(&self) -> bool {
        self.on_battery() && self.percent() >= 0.0 && self.percent() <= self.cfg["batterySaverLevel"].as_f64().unwrap_or(20.0)
    }

    fn publish(&mut self, h: &Host) {
        let w = self.winner();
        let mode = self.mode();
        let why = if w.owner == "manual" || w.owner == "default" { String::new() } else { w.why.clone() };
        let reqs: Vec<Value> = self.requests.values().map(|r| json!({"owner": r.owner, "mode": r.mode, "priority": r.priority, "since": r.since, "until": r.until, "why": r.why})).collect();
        let v = json!({
            "hasBattery": self.has_battery(), "hasLid": self.has_lid, "canSleep": self.can_sleep, "percent": self.percent(), "onBattery": self.on_battery(), "mode": mode, "modeName": mode_name(&mode), "why": why,
            "winner": w.owner, "requests": reqs, "ppd": self.ppd, "hasPerformance": self.has_perf, "profile": self.profile, "stage": self.warned,
            "guardActive": self.guard_active, "guardError": self.guard_error, "ownHypridle": self.own_hypridle,
            "userHypridle": tessera_core::util::xdg("XDG_CONFIG_HOME", ".config").join("hypr/hypridle.conf").to_string_lossy(),
            "energyApps": self.energy_apps, "energyMinutes": self.energy_minutes,
            "energyDay": self.energy_day, "energyWeek": self.energy_week, "energyDayHours": self.energy_span.0, "energyWeekDays": self.energy_span.1, "lidMine": !self.lid.is_empty(), "sandboxed": tessera_core::env::sandboxed(),
            "saver": {"on": self.saver.on, "mode": self.cfg["saver"], "level": policy::saver_level(&self.cfg), "byHand": self.saver.forced.is_some()},
            "names": {"power-saver": "Low Power", "balanced": "Balanced", "performance": "Performance"},
        });
        if v != self.last {
            crate::bus::put(NAME, v.clone());
            self.last = v;
        }
        let _ = h;
    }
}

fn is_built_in(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p))
}

impl Service for Power {
    fn name(&self) -> &'static str {
        NAME
    }
    fn calls(&self) -> &'static [&'static str] {
        &["power"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("status");
        self.cfg = cfg_with_defaults(h.cfg());
        self.idle_key = idle_key(&self.cfg);
        spawn_ppd(h.sender(NAME));
        self.setter = Some(spawn_setter(h.sender(NAME)));
        self.idle_later(h);
        let send = h.sender(NAME);
        tessera_core::inhibit::can_sleep_then(move |can| send(Box::new(M::CanSleep(can))));
        self.last_mode = self.mode();
    }
    fn every_second(&mut self, h: &mut Host, _n: u64) {
        self.tick(h);
        self.publish(h);
    }
    fn config_changed(&mut self, h: &mut Host) {
        let old = std::mem::replace(&mut self.cfg, cfg_with_defaults(h.cfg()));
        if old["critical"] != self.cfg["critical"] {
            self.sync_guard(h);
        }
        let k = idle_key(&self.cfg);
        if k != self.idle_key {
            self.idle_key = k;
            self.idle_later(h);
        }
        // (a new battery saver setting applies now; not before the first
        // battery reading, as the tick does)
        if self.ticks > 0 {
            self.saver_step(h);
        }
        self.publish(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let a = args_list(args);
        // (a choice made by hand: tried again even when it's the answer
        // already, after the daemon refused it)
        let mut chosen = false;
        match call.strip_prefix("power.").unwrap_or("") {
            "setMode" => {
                let m = str_arg(&a, 0);
                if ["power-saver", "balanced", "performance"].contains(&m.as_str()) {
                    self.set_mode(&m);
                    chosen = true;
                }
            }
            // the menu bar's energy button: Low Power -> Balanced -> Performance (if there is one) -> Low Power.
            // It does what it says: the battery saver's Low Power lets go too (until the saver turns off;
            // it only ever changed power.mode while that held, and nothing visible happened)
            "cycleProfile" => {
                let next = cycle_next(&self.profile, self.has_perf);
                if self.requests.contains_key("saver") {
                    self.saver_released = true;
                    self.release("saver");
                }
                self.set_mode(next);
                chosen = true;
            }
            "ask" => {
                // ({owner, mode, why, until}, or the same as a list: the island's
                // and Cool-down's callers sent [owner, mode, why] and were
                // dropped; audit #54)
                let r = match a.first() {
                    Some(o) if o.is_object() => o.clone(),
                    _ => json!({"owner": str_arg(&a, 0), "mode": str_arg(&a, 1), "why": str_arg(&a, 2),
                                "until": a.get(3).and_then(Value::as_f64).unwrap_or(0.0)}),
                };
                if let (Some(o), Some(m)) = (r["owner"].as_str().filter(|o| !o.is_empty()), r["mode"].as_str().filter(|m| !m.is_empty())) {
                    self.ask_mode(o, m, r["why"].as_str().unwrap_or(""), r["until"].as_f64().unwrap_or(0.0));
                }
            }
            "release" => self.release(&str_arg(&a, 0)),
            "saverOn" => self.saver_on(),
            "energyUsers" => self.energy_users = (self.energy_users + a.first().and_then(Value::as_i64).unwrap_or(0) as i32).max(0),
            "clearEnergy" => {
                self.energy_apps = json!([]);
                self.energy_day = json!([]);
                self.energy_week = json!([]);
                self.energy_span = (0, 0);
                crate::util::run_async(&["python3", "-I", &crate::util::script("app-energy.py"), "clear"]);
            }
            "syncGuard" => self.sync_guard(h),
            "idleLater" => self.idle_later(h),
            "saverToggle" => {
                if self.saver.toggle(self.on_battery()) {
                    self.saver_step(h);
                }
            }
            "saverOff" => {
                self.saver.turn_off();
                self.saver_step(h);
            }
            _ => {}
        }
        // (a choice applies now, not on the next second's tick; the menus show
        // the daemon's profile, so it shows the new one straight away: it was
        // a beat late and looked like the click hadn't taken)
        let mode = self.mode();
        if mode != self.last_mode || (chosen && self.profile != mode) {
            self.last_mode = mode.clone();
            if chosen {
                self.applied.clear(); // (tried again: a refusal before set applied to the daemon's)
            }
            self.apply();
            if self.ppd && !tessera_core::env::sandboxed() {
                self.profile = mode;
            }
        }
        self.publish(h);
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Ppd(None) => {
                self.ppd = false;
            }
            M::Ppd(Some((profile, perf))) => {
                self.ppd = true;
                self.has_perf = perf;
                self.profile = profile.clone();
                if self.applied.is_empty() {
                    self.apply(); // (Tessera's own answer is put back: the daemon's first report is left from before)
                } else if !tessera_core::env::sandboxed() && profile != self.applied {
                    if now_ms() - self.applied_at < 10000.0 {
                        self.apply(); // (left from before this start)
                    } else {
                        // Changed outside Tessera: your choice now
                        self.applied = profile.clone();
                        self.set_mode(&profile);
                    }
                }
            }
            M::GuardDone(t) => {
                self.guard_active = t.trim() == "active";
                self.guard_error = if self.cfg["critical"].as_bool().unwrap_or(true) && !self.guard_active {
                    "The battery guard isn't running. Check that systemd's user session is working (systemctl --user status tessera-battery-guard).".into()
                } else {
                    String::new()
                };
            }
            M::IdleWrite => self.write_idle(h),
            M::IdleDone(t) => self.own_hypridle = t.trim() == "own",
            // (only while logind's lid switch is ours: else logind handles the
            // lid itself, and acting too would sleep twice)
            M::CanSleep(can) => {
                if can != self.can_sleep {
                    self.can_sleep = can;
                    self.idle_later(h);
                    self.publish(h);
                }
            }
            M::LidClosed => {
                if self.lid_fd.is_some() {
                    // (asked again before it acts: a "closed" that comes with
                    // a wake can be over already: LidGuard::settle_ms)
                    let now = tessera_core::util::now_ms() as f64;
                    let wait = self.lid_guard.settle_ms(now);
                    self.lid_is_closed = true;
                    self.lid_guard.closed(now);
                    let (send, run) = (h.sender(NAME), self.lid_run);
                    let look = move || tessera_core::inhibit::lid_closed_then(move |closed| send(Box::new(M::LidShut(run, closed))));
                    if wait == 0 {
                        look();
                    } else {
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(wait));
                            look();
                        });
                    }
                }
            }
            // (an "opened" that came meanwhile has cleared lid_is_closed; no
            // answer from logind: the "closed" it sent stands)
            M::LidShut(run, closed) => {
                if run == self.lid_run && self.lid_fd.is_some() && self.lid_is_closed {
                    if closed == Some(false) {
                        eprintln!("tessera-ui: the lid is open after all: nothing done");
                        self.lid_is_closed = false;
                    } else {
                        self.lid_closed(h);
                    }
                }
            }
            M::LidHeld(run, fd, closed) => {
                // (for the watch running now only; an older one's fd closes here)
                if run == self.lid_run && !self.lid.is_empty() {
                    if fd.is_none() {
                        // refused (or the call failed): logind keeps the lid, and
                        // it's asked again after a rest, as after a watch that ended
                        eprintln!("tessera-ui: logind didn't give the lid switch: it handles the lid until asked again");
                        let (quick, wait) = lid_rest(self.lid_started, now_ms(), self.lid_quick);
                        self.lid_quick = quick;
                        self.lid_rest_until = now_ms() + wait as f64;
                        self.lid_stop(h);
                    } else {
                        self.lid_fd = fd;
                        self.lid_is_closed = closed.unwrap_or(false);
                        // (docked with the lid shut, and the watch started
                        // again: lid_stop had lit the panel under it)
                        if self.lid_is_closed && h.st.outputs_now().iter().any(|(_, n)| !is_built_in(n)) {
                            Self::built_in_screens(h, false);
                        }
                    }
                }
            }
            M::LidRead(run, closed) => {
                if run == self.lid_run && self.lid_fd.is_some() {
                    self.lid_is_closed = closed.unwrap_or(false);
                    eprintln!("tessera-ui: awake (the lid is {}): no sleep for a minute", if self.lid_is_closed { "closed" } else { "open" });
                }
            }
            M::LidWatchEnded(run) => {
                if run == self.lid_run && !self.lid.is_empty() {
                    eprintln!("tessera-ui: the lid watch ended: logind handles the lid until it starts again");
                    let (quick, wait) = lid_rest(self.lid_started, now_ms(), self.lid_quick);
                    self.lid_quick = quick;
                    self.lid_rest_until = now_ms() + wait as f64;
                    self.lid_stop(h);
                }
            }
            M::LidOpened => {
                self.lid_is_closed = false;
                self.lid_guard.opened();
                self.hot_since = 0.0;
                Self::built_in_screens(h, true)
            }
            M::SaverOff => {
                self.saver.turn_off();
                self.saver_step(h);
            }
            M::Refused(mode, now) => self.refused(&mode, now),
            M::Report(t) => {
                self.reporting = false;
                if let Ok(r) = serde_json::from_str::<Value>(&t) {
                    self.energy_apps = r["apps"].clone().as_array().map(|_| r["apps"].clone()).unwrap_or(json!([]));
                    self.energy_minutes = r["minutes"].as_i64().unwrap_or(0);
                    let list = |k: &str| if r[k].is_array() { r[k].clone() } else { json!([]) };
                    self.energy_day = list("day");
                    self.energy_week = list("week");
                    self.energy_span = (r["dayHours"].as_i64().unwrap_or(0), r["weekDays"].as_i64().unwrap_or(0));
                }
            }
        }
        self.publish(h);
    }
    fn quit(&mut self, _h: &mut Host) {
        self.lid.drain(..).for_each(|w| w.stop());
    }
}

/// After the lid watch that started at `started` ended at `now`, having
/// ended quickly `quick` times in a row before: (the quick ends now, the
/// rest in ms before it starts again: 5 s, doubling, at most 5 min)
pub fn lid_rest(started: f64, now: f64, quick: u32) -> (u32, u64) {
    let quick = if now - started < 60_000.0 { quick + 1 } else { 0 };
    (quick, super::pulse_events::rest_ms(5000, quick.saturating_sub(1), 300_000))
}

/// The hottest CPU sensor, °C (x86_pkg_temp, k10temp/coretemp-like zones, or
/// any thermal zone when those aren't named)
fn cpu_temp_c() -> Option<f64> {
    let mut best: Option<f64> = None;
    for e in std::fs::read_dir("/sys/class/thermal").ok()?.flatten() {
        let d = e.path();
        let kind = std::fs::read_to_string(d.join("type")).unwrap_or_default();
        let kind = kind.trim();
        if !(kind.contains("pkg") || kind.contains("cpu") || kind.contains("x86") || kind.contains("k10") || kind.starts_with("acpitz")) {
            continue;
        }
        if let Some(t) = std::fs::read_to_string(d.join("temp")).ok().and_then(|t| t.trim().parse::<f64>().ok()) {
            let c = t / 1000.0;
            if c > 0.0 && c < 150.0 {
                best = Some(best.map_or(c, |b: f64| b.max(c)));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_energy_button_cycles_and_a_refusal_shows_the_real_mode() {
        assert_eq!(cycle_next("power-saver", true), "balanced");
        assert_eq!(cycle_next("balanced", true), "performance");
        assert_eq!(cycle_next("balanced", false), "power-saver");
        assert_eq!(cycle_next("performance", true), "power-saver");
        let mut p = Power::default();
        p.applied = "performance".into();
        p.profile = "performance".into();
        // (an older choice's answer changes nothing)
        p.refused("balanced", Some(("power-saver".into(), true)));
        assert_eq!(p.profile, "performance");
        p.refused("performance", Some(("balanced".into(), true)));
        assert_eq!((p.profile.as_str(), p.applied.as_str()), ("balanced", "balanced"));
    }

    #[test]
    fn unknown_battery_states_change_nothing() {
        assert!(on_battery_state(2, false) && on_battery_state(3, false));
        assert!(!on_battery_state(1, true) && !on_battery_state(4, true) && !on_battery_state(5, true));
        assert!(on_battery_state(0, true) && !on_battery_state(0, false));
        assert!(on_battery_state(6, true) && !on_battery_state(6, false));
        assert_eq!(ppd_wait(0), Duration::from_secs(30));
        assert_eq!(ppd_wait(1), Duration::from_secs(30));
        assert_eq!(ppd_wait(2), Duration::from_secs(60));
        assert_eq!(ppd_wait(99), Duration::from_secs(480));
    }

    #[test]
    fn a_lid_watch_that_ends_starts_again_after_a_growing_rest() {
        assert_eq!(lid_rest(0.0, 600_000.0, 3), (0, 5000));
        assert_eq!(lid_rest(1000.0, 1500.0, 0), (1, 5000));
        assert_eq!(lid_rest(1000.0, 1500.0, 2), (3, 20_000));
        assert_eq!(lid_rest(1000.0, 1500.0, 50), (51, 300_000));
    }
}
