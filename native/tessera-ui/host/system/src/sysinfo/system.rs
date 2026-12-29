//! shell/services/System.qml: the small system switches of Control Center
//! (Caffeine, night light, game mode, anti-flashbang, EasyEffects, WARP),
//! power actions (sleep waits for the lock), the lock mark file, and what
//! the shell tells Hyprland from Settings → Appearance (corners, gaps,
//! window transparency, pointer theme, window tabs reload).
//!
//! One Service answers the prefix "system": System.qml's functions
//! (`system.setKeepAwake [on, minutes]`, `system.power [action]`,
//! `system.repairShell`, `system.toggleDarkMode`, `system.setEasyEffects
//! [on]`, `system.setWarp [on]`, `system.set [prop, value]` for nightLight,
//! nightLightTemp, gameMode, antiFlashbang, `system.run [cmd…]`,
//! `system.hyprEval [lua]`, `system.identifySong`, `system.locked [bool]`,
//! `system.lockSecure [bool]`, `system.cursorTheme [name]`), and
//! everything Settings' System page asks (bridge_system.rs: `system.fpEnroll`
//! …, `system.live [bool]`, `system.page [id]`). IPC target `caffeine`
//! (toggle | on <minutes> | off). State is on the bus as "system" and in the
//! shell's state as caffeine.{on,status}.
//!
//! Night Light's schedule (config `nightLight`: schedule off | sunset |
//! custom, from, to, temp; Settings → Displays): every 15 s the schedule's
//! wish is worked out, and Night Light is switched only when it changes (a
//! boundary passed), so turning it on or off by hand holds until the next
//! boundary. `temp` from the config sets the temperature when it changes.

use super::bridge_system::SystemBridge;
use super::helpers::{self, Tick, Ticker, Tx};
use crate::util;
use serde_json::{json, Value};
use std::any::Any;
use std::process::{Child, Command, Stdio};
use tessera_core::host::{Host, Service};

const ORANGE: &str = "#FF9F0A";

/// What the shell last told Hyprland from Settings (so only changes apply)
#[derive(Default, PartialEq, Clone, Debug)]
struct Applied {
    radius: i64,
    material: bool,
    gaps: String,
    opacity: String,
    custom: (u64, u64), // f64 bits would do; ×1000 rounded is enough for a slider
    cursor: String,
    cursor_size: i64,
    tabs: String,
}

/// The pointer's size (Settings → Accessibility): 24 unless changed, up to
/// 96, the largest the theme is drawn in
pub fn cursor_size(cfg: &Value) -> i64 {
    cfg["appearance"]["cursorSize"].as_f64().unwrap_or(24.0).round().clamp(24.0, 96.0) as i64
}

pub struct System {
    tx: Option<Tx>,
    keep_awake: bool,
    keep_until: f64,
    keep_minutes: i64,
    night_light: bool,
    night_temp: i64,
    game_mode: bool,
    anti_flash: bool,
    easy_effects: bool,
    warp: bool,
    locked: bool,
    lock_secure: bool,
    sleep_pending: bool,
    /// when Sleep was asked for, ms (the wall clock: sleep_stale)
    sleep_asked: f64,
    /// logind's idle inhibitor while Caffeine is on, held by this process
    inhibit: Option<zbus::zvariant::OwnedFd>,
    /// it is being asked for (off the UI thread), as ask number `inhibit_run`
    inhibit_asking: bool,
    inhibit_run: u64,
    sunset: Option<Child>,
    /// what Night Light's schedule wanted at the last look (None: no
    /// schedule, or not looked yet)
    night_wish: Option<bool>,
    /// the config's temperature as last applied
    night_cfg_temp: Option<i64>,
    /// the schedule's window as published (minutes of the day)
    night_window: Option<(i32, i32)>,
    t_until: Ticker,
    t_sleep: Ticker,
    t_tabs: Ticker,
    t_opacity: Ticker,
    applied: Option<Applied>,
    bridge: SystemBridge,
}

impl Default for System {
    fn default() -> Self {
        Self {
            tx: None,
            keep_awake: false,
            keep_until: 0.0,
            keep_minutes: 0,
            night_light: false,
            night_temp: 4500,
            game_mode: false,
            anti_flash: false,
            easy_effects: true,
            warp: false,
            locked: false,
            lock_secure: false,
            sleep_pending: false,
            sleep_asked: 0.0,
            inhibit: None,
            inhibit_asking: false,
            inhibit_run: 0,
            sunset: None,
            night_wish: None,
            night_cfg_temp: None,
            night_window: None,
            t_until: Ticker::new("keepUntil"),
            t_sleep: Ticker::new("sleepGuard"),
            t_tabs: Ticker::new("gestureReload"),
            t_opacity: Ticker::new("opacityTimer"),
            applied: None,
            bridge: SystemBridge::default(),
        }
    }
}

/// A Sleep still waiting for the lock this long after it was asked for: the
/// computer slept meanwhile (the lid, logind, the battery guard; the wait
/// itself ends after 3 s awake). Doing it now would put it back to sleep as
/// you open it (23 Dec)
pub fn sleep_stale(asked: f64, now: f64) -> bool {
    now - asked > 8_000.0
}

/// Night Light's scheduled window (minutes of the day, from → to; it may
/// cross midnight) for config.json's `nightLight` section and today's
/// sunrise and sunset (`sun`: sunrise, sunset); None when it isn't scheduled
pub fn night_window(nl: &Value, sun: (i32, i32)) -> Option<(i32, i32)> {
    let at = |k: &str, d: u16| nl[k].as_str().and_then(tessera_core::screentime::parse_hm).unwrap_or(d) as i32;
    match nl["schedule"].as_str().unwrap_or("off") {
        "sunset" => Some((sun.1, sun.0)),
        "custom" => Some((at("from", 21 * 60), at("to", 7 * 60))),
        _ => None,
    }
}

/// Is `minute` inside the window? (from == to: never)
pub fn in_night_window(minute: i32, (from, to): (i32, i32)) -> bool {
    if from == to {
        false
    } else if from < to {
        minute >= from && minute < to
    } else {
        minute >= from || minute < to
    }
}

/// What the schedule does now: Some(on) to switch Night Light, None to
/// leave it. Only a change of wish switches it (a boundary passed), so a
/// switch by hand in between holds until the next boundary. The first
/// look (a start, the schedule just turned on) turns it on inside the
/// window, never off outside it (a light turned on by hand stays).
pub fn night_step(prev: Option<bool>, wish: bool) -> Option<bool> {
    match prev {
        None => wish.then_some(true),
        Some(p) if p != wish => Some(wish),
        _ => None,
    }
}

/// Night Light as state.json keeps it: on or off, and what its schedule
/// wanted (None: no schedule); null when there's nothing to keep
fn night_saved(on: bool, temp: i64, wish: Option<bool>, boot: &str) -> Value {
    if on || wish.is_some() {
        json!({"on": on, "temp": temp, "wish": wish, "boot": boot})
    } else {
        Value::Null
    }
}

/// What the schedule wanted as the last shell of this boot saved it
/// (`night_step`'s prev, so a switch by hand holds across a restart)
fn night_wished(saved: &Value, boot: &str) -> Option<bool> {
    saved["wish"].as_bool().filter(|_| !boot.is_empty() && saved["boot"] == boot)
}

/// "Staying awake for 90 min" / "…2 hours" / "…until you turn it off"
pub fn awake_subtitle(minutes: i64) -> String {
    if minutes > 0 {
        let m = if minutes >= 60 {
            let h = minutes as f64 / 60.0;
            format!("{} {}", h, if minutes == 60 { "hour" } else { "hours" })
        } else {
            format!("{minutes} min")
        };
        format!("Staying awake for {m}")
    } else {
        "Staying awake until you turn it off".into()
    }
}

fn sandboxed() -> bool {
    helpers::env_is("SANDBOX")
}

fn tty() -> bool {
    helpers::env_is("TTY")
}

/// The mark a locked session leaves (host-shell's Bridges writes and removes
/// it, as the lock comes and goes; System only reads it as it starts)
fn lock_mark() -> String {
    lock_mark_for(std::env::var("XDG_RUNTIME_DIR").ok(), std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok(), unsafe { libc::getuid() })
}

/// $XDG_RUNTIME_DIR (else /run/user/<uid>, never a /tmp others share)/tessera-locked-<instance>
/// (the same path as bridges.rs's locked_mark)
pub fn lock_mark_for(run: Option<String>, sig: Option<String>, uid: u32) -> String {
    let run = run.filter(|s| !s.is_empty()).unwrap_or_else(|| format!("/run/user/{uid}"));
    let sig = sig.filter(|s| !s.is_empty()).unwrap_or_else(|| "none".into());
    format!("{run}/tessera-locked-{sig}")
}

/// A child of ours that has ended and isn't reaped yet (its /proc stat
/// says Z); false while it runs, and once it's gone
fn exited(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| stat_zombie(&s))
}

/// /proc/<pid>/stat's state (after the name in brackets, which may hold
/// spaces and brackets of its own) is Z
fn stat_zombie(stat: &str) -> bool {
    stat.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
}

fn gap_levels(name: &str) -> (i64, i64) {
    match name {
        "none" => (0, 0),
        "comfortable" => (5, 10),
        _ => (3, 4), // compact, and what's unknown
    }
}

fn opacity_levels(name: &str) -> Option<(f64, f64)> {
    match name {
        "off" => Some((1.0, 1.0)),
        "subtle" => Some((0.97, 0.93)),
        "more" => Some((0.92, 0.86)),
        _ => None,
    }
}

impl System {
    fn tx(&self) -> &Tx {
        self.tx.as_ref().unwrap()
    }

    fn clock24(h: &Host) -> bool {
        tessera_core::locale::clock24(&h.cfg())
    }

    fn status(&self, h: &Host) -> String {
        if !self.keep_awake {
            String::new()
        } else if self.keep_until > 0.0 {
            format!("Until {}", helpers::fmt_hm((self.keep_until / 1000.0) as i64, Self::clock24(h)))
        } else {
            // (one phrase wherever it shows: the popover's choice, the bar's
            // tip, Quick Settings and Battery & Power)
            "Until turned off".into()
        }
    }

    fn publish(&mut self, h: &mut Host) {
        let status = self.status(h);
        crate::bus::put(
            "system",
            json!({
                "keepAwake": self.keep_awake, "keepAwakeUntil": self.keep_until, "keepAwakeMinutes": self.keep_minutes, "keepAwakeStatus": status,
                "nightLight": self.night_light, "nightLightTemp": self.night_temp,
                "nightLightWindow": self.night_window.map(|w| json!([w.0, w.1])).unwrap_or(Value::Null), "gameMode": self.game_mode, "antiFlashbang": self.anti_flash,
                "easyEffects": self.easy_effects, "warp": self.warp, "locked": self.locked, "lockSecure": self.lock_secure, "sandboxed": sandboxed(),
            }),
        );
        h.set_state("caffeine.on", json!(self.keep_awake));
        h.set_state("caffeine.status", json!(status));
        self.bridge.system_changed(h);
    }

    fn hypr_eval(lua: &str) {
        // (its "error: …" in the log: a refused hl.config looked applied)
        let lua = lua.to_string();
        std::thread::spawn(move || tessera_core::services::hypr::eval_logged(&lua));
    }

    fn reload_config() {
        tessera_core::services::bridge::run(&["sh", "-c", "hyprctl reload config-only >/dev/null"]);
    }

    pub fn set_keep_awake(&mut self, h: &mut Host, on: bool, minutes: i64) {
        self.keep_until = if on && minutes > 0 { helpers::now_ms() + minutes as f64 * 60000.0 } else { 0.0 };
        self.keep_minutes = if on { minutes.max(0) } else { 0 };
        // (UiState.data.caffeine: it survives shell restarts)
        h.ask("uistate.set", json!(["caffeine", if on { json!({"until": self.keep_until, "minutes": self.keep_minutes}) } else { Value::Null }]));
        if self.keep_awake == on && !on {
            return;
        }
        self.keep_awake = on;
        helpers::island_post(
            h,
            json!({
                "kind": "custom", "icon": "coffee",
                "title": if on { "Caffeine on" } else { "Caffeine off" },
                "subtitle": if on { awake_subtitle(minutes) } else { "Sleeps when idle again".to_string() },
                "color": ORANGE,
            }),
            3000,
        );
        self.after_keep_awake();
        self.publish(h);
    }

    /// The expiry timer, and the idle inhibitor while it's held
    fn after_keep_awake(&mut self) {
        if self.keep_awake && self.keep_until > 0.0 {
            self.t_until.once(self.tx(), ((self.keep_until - helpers::now_ms()).max(1000.0)) as u64);
        } else {
            self.t_until.stop();
        }
        // A logind "idle" inhibitor while Caffeine is on (held by a child that
        // dies with the shell, and so does the sleep it holds it for). (The
        // in-use monitor of the tty session isn't ported: notes)
        let hold = self.keep_awake && !(sandboxed() && !tty());
        // (the fd logind hands back: it closes with this process, so a crash
        // can't leave the computer unable to idle; systemd-inhibit helpers
        // outlived crashed shells)
        // (asked on the work pool over core's one system-bus connection:
        // logind's answer, slow just after a resume, never holds up the
        // frame loop)
        if hold && self.inhibit.is_none() && !self.inhibit_asking {
            self.inhibit_asking = true;
            let (t, run) = (self.tx().clone(), self.inhibit_run);
            tessera_core::inhibit::hold_then("idle", "Caffeine is on", move |fd| t(Box::new(Inhibited(run, fd))));
        } else if !hold {
            self.inhibit = None;
            // (an answer still on its way is for a Caffeine that's over)
            self.inhibit_run += 1;
            self.inhibit_asking = false;
        }
    }

    /// Game Mode and Anti-flashbang live in this Hyprland: a shell started
    /// again in it takes them up (24 Dec: they stayed on with their switches
    /// off). Known by its instance, so a new login starts without them
    fn remember_hypr_modes(&self, h: &mut Host) {
        let v = if self.game_mode || self.anti_flash { json!({"game": self.game_mode, "antiFlash": self.anti_flash, "hypr": hypr_instance()}) } else { Value::Null };
        h.ask("uistate.set", json!(["hyprModes", v]));
    }

    /// (UiState.data.nightLight: a shell restart in this boot keeps it, an
    /// update's restart at the lock, a crash; a new boot starts with it off)
    fn remember_night_light(&self, h: &mut Host) {
        h.ask("uistate.set", json!(["nightLight", night_saved(self.night_light, self.night_temp, self.night_wish, &boot_id())]));
    }

    fn sunset_update(&mut self) {
        if let Some(mut c) = self.sunset.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if self.night_light {
            // (Night Light showed on with nothing warming the screen when
            // hyprsunset was missing or quit at once, as it does when another
            // one runs or Hyprland won't hand it the colours: now said)
            if !tessera_core::util::on_path("hyprsunset") {
                helpers::notify_send(&["-a", "Night Light", "-i", "dialog-error", "Night Light needs hyprsunset", &format!("Install it ({}), then turn Night Light on again.", tessera_core::util::install_hint("hyprsunset", "hyprsunset", "hyprsunset"))]);
                return;
            }
            self.sunset = Command::new("setpriv").args(["--pdeathsig", "TERM", "--", "hyprsunset", "-t", &self.night_temp.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
            if let Some(pid) = self.sunset.as_ref().map(|c| c.id()) {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    if exited(pid) {
                        helpers::notify_send(&["-a", "Night Light", "-i", "dialog-error", "Night Light didn't start", "hyprsunset stopped at once. If another copy of it runs (started by your Hyprland config), take that one out, then turn Night Light on again."]);
                    }
                });
            }
        }
    }

    /// Night Light's schedule and the config's temperature (every 15 s and
    /// on a config change)
    fn night_schedule(&mut self, h: &mut Host) {
        let nl = h.cfg()["nightLight"].clone();
        let mut changed = false;
        if let Some(t) = nl["temp"].as_i64().map(|t| t.clamp(1000, 6500)) {
            if self.night_cfg_temp != Some(t) {
                self.night_cfg_temp = Some(t);
                if t != self.night_temp {
                    self.set_prop(h, "nightLightTemp", &json!(t));
                    changed = true;
                }
            }
        }
        let (sunrise, sunset) = tessera_core::wallpaper::sun();
        let window = night_window(&nl, (sunrise, sunset));
        if window != self.night_window {
            self.night_window = window;
            changed = true;
        }
        match window {
            None => self.night_wish = None,
            Some(w) => {
                let wish = in_night_window(tessera_core::wallpaper::Day::now(sunrise, sunset).minute, w);
                let prev = self.night_wish.replace(wish);
                if prev != Some(wish) {
                    self.remember_night_light(h);
                }
                if let Some(on) = night_step(prev, wish) {
                    if on != self.night_light {
                        self.set_prop(h, "nightLight", &json!(on));
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.publish(h);
        }
    }

    fn set_locked(&mut self, h: &mut Host, on: bool) {
        if self.locked == on {
            return;
        }
        self.locked = on;
        if !on {
            self.sleep_pending = false;
            self.t_sleep.stop();
        }
        // (the mark that has a shell restarted while locked lock again is
        // Bridges' alone: it writes it in order as the lock comes and goes; a
        // second writer here ran touch / rm on threads of their own, which
        // could land out of order)
        // (the lock screen follows System.locked)
        h.ask("lock.set", json!([on]));
        self.publish(h);
    }

    fn finish_sleep(&mut self) {
        if !self.sleep_pending || !self.lock_secure || !self.locked {
            return;
        }
        self.sleep_pending = false;
        self.t_sleep.stop();
        if sleep_stale(self.sleep_asked, helpers::now_ms()) {
            eprintln!("tessera-ui: system: it slept before the lock was confirmed: not sleeping again");
            return;
        }
        run_power(&["systemctl", "suspend"], "sleep"); // (refused: it says so)
    }

    /// `anyway`: Shut Down Anyway (#305), past what holds it up. Without it,
    /// Shut Down, Restart and Log Out first ask logind what holds them up
    /// (the power menu asked already; Search, scripts and the menu bar
    /// didn't): when something does, the power menu opens on that action
    /// and lists it, instead of the action failing with no word
    pub fn power(&mut self, h: &mut Host, action: &str, anyway: bool) {
        if power_asks(action) && !anyway && !sandboxed() {
            let (t, a) = (self.tx().clone(), action.to_string());
            tessera_core::work::spawn(move || {
                let held = tessera_core::inhibit::held_up();
                t(Box::new(Checked(a, held)));
            });
            return;
        }
        self.power_now(h, action, anyway);
    }

    fn power_now(&mut self, h: &mut Host, action: &str, anyway: bool) {
        if action == "logout" {
            tessera_core::services::bridge::run(logout_command(&compositor_cgroup()));
            return;
        }
        if action == "lock" {
            self.set_locked(h, true);
            return;
        }
        let cmd: &[&str] = match (action, anyway) {
            ("sleep", _) => &["systemctl", "suspend"],
            // (-i: past block inhibitors; logind still asks polkit whether
            // this user may, so nothing more privileged than they're allowed)
            ("restart", true) => &["systemctl", "reboot", "-i"],
            ("restart", false) => &["systemctl", "reboot"],
            ("shutdown", true) => &["systemctl", "poweroff", "-i"],
            ("shutdown", false) => &["systemctl", "poweroff"],
            _ => return,
        };
        if sandboxed() {
            // (systemctl would reach the real machine through the shared bus)
            helpers::notify_send(&["-a", "Tessera sandbox", &format!("Skipped {action}"), &cmd.join(" ")]);
        } else if action == "sleep" && crate::bus::field("Power", "canSleep") == false {
            // (from the menus, a key, the lid: locked is the most it can do;
            // it used to be refused in logind's own words; 29 Dec)
            self.set_locked(h, true);
            helpers::notify_send(&["-a", "Tessera", "-i", "system-shutdown", "This computer can't sleep", "It's locked instead. Shut it down to save power."]);
        } else if action == "sleep" {
            self.sleep_pending = true;
            self.sleep_asked = helpers::now_ms();
            self.set_locked(h, true);
            if self.lock_secure {
                self.finish_sleep();
            } else {
                self.t_sleep.once(self.tx(), 3000);
            }
        } else {
            run_power(cmd, action);
        }
    }

    /// Settings → Appearance, as Hyprland should have it (only what changed)
    fn apply_config(&mut self, h: &mut Host) {
        let a = &h.cfg()["appearance"];
        if !a.is_object() {
            return; // (Config isn't ready)
        }
        let now = Applied {
            radius: a["windowRadius"].as_i64().unwrap_or(20),
            material: a["look"].as_str() == Some("material"),
            gaps: a["gaps"].as_str().unwrap_or("compact").to_string(),
            opacity: a["windowOpacity"].as_str().unwrap_or("subtle").to_string(),
            custom: (
                (a["windowOpacityActive"].as_f64().unwrap_or(0.97) * 1000.0).round() as u64,
                (a["windowOpacityInactive"].as_f64().unwrap_or(0.93) * 1000.0).round() as u64,
            ),
            cursor: if (a["look"].as_str() == Some("material") && a["materialCursor"].as_bool().unwrap_or(false)) || a["cursor"].as_str().unwrap_or("bibata") == "bibata" { "Bibata-Modern-Classic".into() } else { "macOS".into() },
            cursor_size: cursor_size(h.cfg()),
            tabs: a["windowTabs"].as_str().unwrap_or("hyprland").to_string(),
        };
        let was = self.applied.clone();
        if was.as_ref() == Some(&now) {
            return;
        }
        let first = was.is_none();
        let w = was.unwrap_or_default();
        if first || now.radius != w.radius || now.material != w.material {
            self.apply_radius(&now);
        }
        if first || now.gaps != w.gaps {
            self.apply_gaps(&now.gaps);
        }
        if first || now.opacity != w.opacity {
            self.apply_opacity(&now);
        } else if now.opacity == "custom" && now.custom != w.custom {
            self.t_opacity.once(self.tx(), 80); // while a slider moves
        }
        if first || now.cursor != w.cursor || now.cursor_size != w.cursor_size {
            Self::apply_cursor(&now.cursor, now.cursor_size);
        }
        // The window tab style is read by the Hyprland config (tabs.lua):
        // reload it once the change is saved
        if !first && now.tabs != w.tabs {
            self.t_tabs.once(self.tx(), 800);
        }
        self.applied = Some(now);
    }

    fn apply_radius(&self, a: &Applied) {
        if a.radius >= 0 && !self.game_mode {
            // (Glass: continuous corners; Material: round ones)
            Self::hypr_eval(&format!("hl.config({{ decoration = {{ rounding = {}, rounding_power = {} }} }})", a.radius, if a.material { "2.0" } else { "4.0" }));
        }
    }
    fn apply_gaps(&self, level: &str) {
        if !self.game_mode {
            let g = gap_levels(level);
            Self::hypr_eval(&format!("hl.config({{ general = {{ gaps_in = {}, gaps_out = {} }} }})", g.0, g.1));
        }
    }
    fn apply_opacity(&self, a: &Applied) {
        let c = |v: u64| (v as f64 / 1000.0).clamp(0.3, 1.0);
        let o = if a.opacity == "custom" { Some((c(a.custom.0), c(a.custom.1))) } else { opacity_levels(&a.opacity) };
        let Some(o) = o else { return };
        if self.game_mode {
            return;
        }
        Self::hypr_eval(&format!("hl.config({{ decoration = {{ active_opacity = {}, inactive_opacity = {}, fullscreen_opacity = 1.0 }} }})", o.0, o.1));
    }
    fn apply_cursor(theme: &str, size: i64) {
        if theme.is_empty() {
            return;
        }
        // (Hyprland draws macOS-hypr, the sharper hyprcursor build, when it's installed)
        tessera_core::services::bridge::run(&["sh", "-c", "h=$1; [ \"$1\" = macOS ] && [ -d /usr/share/icons/macOS-hypr ] && h=macOS-hypr; hyprctl setcursor \"$h\" \"$2\" >/dev/null; gsettings set org.gnome.desktop.interface cursor-theme \"$1\" 2>/dev/null; gsettings set org.gnome.desktop.interface cursor-size \"$2\" 2>/dev/null", "sh", theme, &size.to_string()]);
        // (apps started from now on, those that read neither)
        Self::hypr_eval(&format!("hl.env(\"XCURSOR_SIZE\", \"{size}\"); hl.env(\"HYPRCURSOR_SIZE\", \"{size}\")"));
    }
    fn apply_shader(&self) {
        let path = if self.anti_flash { util::root().join("shell/assets/hypr/antiflashbang.glsl").to_string_lossy().into_owned() } else { String::new() };
        Self::hypr_eval(&format!("hl.config({{ decoration = {{ screen_shader = \"{path}\" }} }})"));
    }

    fn set_prop(&mut self, h: &mut Host, prop: &str, v: &Value) {
        match prop {
            "nightLight" => {
                let on = v.as_bool().unwrap_or(false);
                if on != self.night_light {
                    self.night_light = on;
                    self.sunset_update();
                    self.remember_night_light(h);
                }
            }
            "nightLightTemp" => {
                let t = v.as_i64().unwrap_or(4500);
                if t != self.night_temp {
                    self.night_temp = t;
                    if self.night_light {
                        self.sunset_update();
                    }
                    self.remember_night_light(h);
                }
            }
            "gameMode" => {
                let on = v.as_bool().unwrap_or(false);
                if on != self.game_mode {
                    self.game_mode = on;
                    self.remember_hypr_modes(h);
                    if on {
                        Self::hypr_eval(GAME_MODE);
                    } else {
                        Self::reload_config(); // (configreloaded then re-applies corners and the shader)
                    }
                }
            }
            "antiFlashbang" => {
                let on = v.as_bool().unwrap_or(false);
                if on != self.anti_flash {
                    self.anti_flash = on;
                    self.remember_hypr_modes(h);
                    self.apply_shader();
                }
            }
            "easyEffects" => self.easy_effects = v.as_bool().unwrap_or(true),
            "warp" => self.warp = v.as_bool().unwrap_or(false),
            _ => {}
        }
        self.publish(h);
    }
}

fn arg_bool(a: &Value, i: usize, key: &str) -> bool {
    a.get(i).and_then(Value::as_bool).or_else(|| a.get(key).and_then(Value::as_bool)).unwrap_or(false)
}
fn arg_i(a: &Value, i: usize, key: &str) -> i64 {
    a.get(i).and_then(Value::as_i64).or_else(|| a.get(key).and_then(Value::as_i64)).unwrap_or(0)
}

/// Game Mode, as Hyprland has it
const GAME_MODE: &str = "hl.config({ animations = { enabled = false }, decoration = { blur = { enabled = false }, shadow = { enabled = false }, rounding = 0, active_opacity = 1.0, inactive_opacity = 1.0 }, general = { gaps_in = 0, gaps_out = 0 } })";

/// The running Hyprland ("" outside one)
fn hypr_instance() -> String {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default()
}

/// Game Mode and Anti-flashbang as remembered for the Hyprland `now`
fn hypr_modes(saved: &Value, now: &str) -> (bool, bool) {
    if now.is_empty() || saved["hypr"] != now {
        return (false, false);
    }
    (saved["game"] == true, saved["antiFlash"] == true)
}

/// This boot's id (/proc/sys/kernel/random/boot_id)
fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map(|s| s.trim().to_string()).unwrap_or_default()
}

impl Service for System {
    fn name(&self) -> &'static str {
        "System"
    }
    /// Caffeine 'for an hour' by the wall clock: its timer stops while the
    /// computer sleeps, so a wake past the end ends it here
    fn every_second(&mut self, h: &mut Host, n: u64) {
        if self.keep_awake && self.keep_until > 0.0 && helpers::now_ms() >= self.keep_until {
            self.set_keep_awake(h, false, 0);
        }
        if n % 15 == 0 {
            self.night_schedule(h);
        }
    }
    fn calls(&self) -> &'static [&'static str] {
        &["system"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["caffeine"]
    }

    fn start(&mut self, h: &mut Host) {
        let tx = helpers::tx(h, "System");
        self.tx = Some(tx.clone());
        self.bridge.start(h, tx.clone());
        // Caffeine stays on across shell restarts and reloads, unless it ran out
        let state = util::read_json(&util::state_dir().join("tessera/state.json"));
        let c = &state["caffeine"];
        if c.is_object() {
            let until = c["until"].as_f64().unwrap_or(0.0);
            if until > 0.0 && until <= helpers::now_ms() {
                h.ask("uistate.set", json!(["caffeine", Value::Null]));
            } else {
                self.keep_until = until;
                self.keep_minutes = c["minutes"].as_i64().unwrap_or(0);
                self.keep_awake = true;
                self.after_keep_awake();
            }
        }
        // Night Light too, within the same boot
        // (and what its schedule wanted then: turned off by hand in the
        // evening, a shell restart turned it on again, 24 Dec)
        let nl = &state["nightLight"];
        self.night_wish = night_wished(nl, &boot_id());
        if nl["on"] == true && nl["boot"].as_str().is_some_and(|b| !b.is_empty() && b == boot_id()) {
            self.night_temp = nl["temp"].as_i64().unwrap_or(4500);
            self.night_light = true;
            self.sunset_update();
        }
        // Game Mode and Anti-flashbang, within the same Hyprland (before
        // apply_config: corners, gaps and opacity wait for Game Mode's end)
        (self.game_mode, self.anti_flash) = hypr_modes(&state["hyprModes"], &hypr_instance());
        if self.game_mode {
            Self::hypr_eval(GAME_MODE);
        }
        if self.anti_flash {
            self.apply_shader();
        }
        // A shell that restarts while the screen is locked locks again
        let mark = lock_mark();
        if std::path::Path::new(&mark).exists() {
            self.locked = true;
            h.ask("lock.set", json!([true]));
        }
        // WARP: is it connected?
        let t = tx.clone();
        std::thread::spawn(move || {
            let on = util::sh("command -v warp-cli >/dev/null && warp-cli status 2>/dev/null | grep -qi 'status update: connected' && echo on", std::time::Duration::from_secs(5)).map(|(_, o)| o.trim() == "on").unwrap_or(false);
            t(Box::new(Warp(on)));
        });
        // A config reload (saving a config file, or leaving game mode) puts back
        // the file's values; re-apply what the shell sets
        helpers::hypr_events(&["configreloaded"], move |_, _| tx(Box::new(Reloaded)));
        self.apply_config(h);
        self.publish(h);
    }

    fn config_changed(&mut self, h: &mut Host) {
        self.apply_config(h);
        self.night_schedule(h);
        self.publish(h); // (the clock format, in the status)
    }

    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let f = call.strip_prefix("system.").unwrap_or(call);
        match f {
            "setKeepAwake" => {
                let (on, m) = (arg_bool(args, 0, "on"), arg_i(args, 1, "minutes"));
                self.set_keep_awake(h, on, m);
            }
            "toggleDarkMode" => {
                // Config.options.appearance.mode = Theme.dark ? "light" : "dark"
                let mode = h.cfg()["appearance"]["mode"].as_str().unwrap_or("dark").to_string();
                let dark = match mode.as_str() {
                    "dark" => true,
                    "light" => false,
                    // (auto: what the shell shows now, Theme.dark; 17 Nov: read from
                    // a bus entry nothing filled, so it always went light)
                    _ => h.st.shell.look.dark,
                };
                util::config_set("appearance.mode", json!(if dark { "light" } else { "dark" }));
            }
            "power" => {
                let a = args.get(0).and_then(Value::as_str).or(args.as_str()).unwrap_or("").to_string();
                let anyway = args.get(1).and_then(Value::as_bool).unwrap_or(false);
                self.power(h, &a, anyway);
            }
            "repairShell" => {
                // a separate script (it outlives this shell): removes leftover and
                // duplicate shells and starts one fresh; apps keep running
                h.ask("panels.close", json!([]));
                tessera_core::services::bridge::run(&["setsid", "-f", &util::script("repair-shell.sh")]);
            }
            "locked" => {
                let on = arg_bool(args, 0, "locked");
                self.set_locked(h, on);
            }
            "lockSecure" => {
                let secure = arg_bool(args, 0, "lockSecure");
                if secure != self.lock_secure {
                    eprintln!("tessera-ui: system: the lock is {}", if secure { "confirmed (Sleep may go ahead)" } else { "down" });
                }
                self.lock_secure = secure;
                if self.lock_secure {
                    self.finish_sleep();
                }
                self.publish(h);
            }
            "set" => {
                let p = args.get(0).and_then(Value::as_str).unwrap_or("").to_string();
                let v = args.get(1).cloned().unwrap_or(Value::Null);
                self.set_prop(h, &p, &v);
            }
            "setEasyEffects" => {
                let on = arg_bool(args, 0, "on");
                self.easy_effects = on;
                tessera_core::services::bridge::run(&["easyeffects", "--bypass", if on { "2" } else { "1" }]);
                self.publish(h);
            }
            "setWarp" => {
                let on = arg_bool(args, 0, "on");
                self.warp = on;
                tessera_core::services::bridge::run(&["warp-cli", if on { "connect" } else { "disconnect" }]);
                self.publish(h);
            }
            "run" => {
                let c: Vec<String> = args.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                if !c.is_empty() {
                    let c: Vec<&str> = c.iter().map(String::as_str).collect();
                    tessera_core::services::bridge::run(&c);
                }
            }
            "hyprEval" => {
                if let Some(l) = args.get(0).and_then(Value::as_str).or(args.as_str()) {
                    Self::hypr_eval(l);
                }
            }
            "cursorTheme" => {
                if let Some(t) = args.get(0).and_then(Value::as_str).or(args.as_str()) {
                    Self::apply_cursor(t, cursor_size(h.cfg()));
                }
            }
            "identifySong" => {
                // listen for a few seconds and name the song that's playing (SongRec)
                tessera_core::services::bridge::run(&["sh", "-c", "command -v songrec >/dev/null || { notify-send -a 'Identify Song' 'SongRec is not installed' 'Install the songrec package to identify music.'; exit; }; notify-send -a 'Identify Song' 'Listening…' 'Play the song near your microphone.'; r=$(timeout 25 songrec recognize 2>/dev/null); if [ -n \"$r\" ]; then notify-send -a 'Identify Song' \"$r\" 'Copied to the clipboard'; printf %s \"$r\" | wl-copy; else notify-send -a 'Identify Song' 'No match' 'Try again with the music louder.'; fi"]);
            }
            // the shortcuts, menus and Spotlight's calls, each to the service that does it
            "toggleCaffeine" => self.set_keep_awake(h, !self.keep_awake, 0),
            "cyclePowerProfile" => h.ask("power.cycleProfile", json!([])),
            "toggleMic" => h.ask("audio.toggleMic", args.clone()),
            "installUpdates" => h.ask("updates.install", json!([])),
            "update" => h.ask("updates.update", args.clone()),
            // Spotlight's "Check for Updates": install what is waiting, else say there is nothing
            "checkUpdates" => {
                if crate::bus::field("updates", "count").as_i64().unwrap_or(0) > 0 {
                    h.ask("updates.install", json!([]));
                } else {
                    tessera_core::util::notify_live("Software Update", "", "", &tessera_core::util::Live::key("sysupdate", 0), "Your system is up to date", "");
                }
            }
            "bootRefresh" => h.ask("bootsplash.refresh", json!([])),
            "bootSet" => h.ask("bootsplash.set", args.clone()),
            "previewLogin" => h.ask("loginscreen.preview", json!([])),
            // [light | dark]
            "setAppearance" => {
                if let Some(m) = args.get(0).and_then(Value::as_str).filter(|m| *m == "light" || *m == "dark") {
                    util::config_set("appearance.mode", json!(m));
                }
            }
            // [on]; with none, the other way round
            "setNightLight" => {
                let on = args.get(0).and_then(Value::as_bool).unwrap_or(!self.night_light);
                self.set_prop(h, "nightLight", &json!(on));
            }
            // [style id]: the font of an emoji style, from the AUR in a terminal (EmojiFont.install)
            "installEmoji" => {
                // (no style: the configured one, EmojiFont.install's default)
                let style = args.get(0).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| h.cfg()["emoji"]["style"].as_str().unwrap_or("android").to_string());
                let pkg = match style.as_str() {
                    "android" => "noto-fonts-emoji",
                    "apple" => "ttf-apple-emoji",
                    "windows" => "ttf-fluent-emoji",
                    _ => return,
                };
                h.ask("launch.terminal", json!([["sh", "-c", "h=$(command -v yay || command -v paru) || { echo 'Install yay or paru first (an AUR helper), then try again.'; read -p 'Press Enter to close' _; exit 1; }; \"$h\" -S --needed \"$1\" && fc-cache -f; echo; read -p 'Done. Press Enter to close' _", "sh", pkg], false]));
            }
            // everything else is Settings' System page (bridge_system.rs)
            _ => {
                let mut out = Vec::new();
                self.bridge.call(h, f, args, &mut out);
                for (c, a) in out {
                    if c == "system.setKeepAwake" {
                        self.set_keep_awake(h, false, 0);
                    } else {
                        h.ask(&c, a);
                    }
                }
            }
        }
    }

    fn ipc(&mut self, h: &mut Host, target: &str, func: &str, args: &[String]) -> Option<String> {
        if target != "caffeine" {
            return None;
        }
        match func {
            "toggle" => self.set_keep_awake(h, !self.keep_awake, 0),
            "on" => {
                let m = args.first().and_then(|s| s.parse().ok()).unwrap_or(0);
                self.set_keep_awake(h, true, m)
            }
            "off" => self.set_keep_awake(h, false, 0),
            _ => {}
        }
        None
    }

    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Tick>() {
            Ok(t) => {
                match t.0 {
                    "keepUntil" => self.set_keep_awake(h, false, 0),
                    "sleepGuard" => {
                        // Sleep only once the compositor confirms the lock: never sleep
                        // with the desktop open
                        if std::mem::take(&mut self.sleep_pending) && !sleep_stale(self.sleep_asked, helpers::now_ms()) {
                            helpers::notify_send(&["-a", "Tessera", "-i", "system-lock-screen", "Didn't sleep", &format!("The screen couldn't be locked, so the computer stayed awake. Lock it first ({}), then choose Sleep.", tessera_core::mainkey::said("SUPER L"))]);
                        }
                    }
                    "gestureReload" => Self::reload_config(),
                    "opacityTimer" => {
                        if let Some(a) = self.applied.clone() {
                            self.apply_opacity(&a);
                        }
                    }
                    other => self.bridge.tick(h, other),
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Inhibited>() {
            Ok(i) => {
                let Inhibited(run, fd) = *i;
                if run == self.inhibit_run {
                    self.inhibit_asking = false;
                    self.inhibit = fd;
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Checked>() {
            Ok(c) => {
                let Checked(action, held) = *c;
                if held {
                    // (the power menu, on this action: Enter or a click lists what holds it up)
                    h.ask("panels.showSession", json!([action]));
                } else {
                    self.power_now(h, &action, false);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Warp>() {
            Ok(w) => {
                self.warp = w.0;
                return self.publish(h);
            }
            Err(m) => m,
        };
        match msg.downcast::<Reloaded>() {
            Ok(_) => {
                if let Some(a) = self.applied.clone() {
                    self.apply_radius(&a);
                    self.apply_gaps(&a.gaps);
                    self.apply_opacity(&a);
                }
                // (24 Dec: the file's blur and animations came back with
                // Game Mode still on)
                if self.game_mode {
                    Self::hypr_eval(GAME_MODE);
                }
                if self.anti_flash {
                    self.apply_shader();
                }
            }
            Err(m) => self.bridge.message(h, m),
        }
    }

    fn quit(&mut self, _h: &mut Host) {
        self.inhibit = None;
        for c in [self.sunset.take()].into_iter().flatten() {
            let mut c = c;
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

struct Warp(bool);
struct Reloaded;
/// logind's answer to the idle inhibitor asked for as ask number .0
struct Inhibited(u64, Option<zbus::zvariant::OwnedFd>);
/// whether anything holds power action .0 up (#305)
struct Checked(String, bool);

/// The power actions that look for what holds them up first (#305)
fn power_asks(action: &str) -> bool {
    matches!(action, "shutdown" | "restart" | "logout")
}

/// What to say when systemctl refuses a restart or shutdown (it exits
/// non-zero with a reason on stderr; before #305 the menu closed and
/// nothing happened, with no word): (title, body)
fn refused(action: &str, stderr: &str) -> (String, String) {
    let (title, again) = match action {
        "restart" => ("Didn't restart", "Restart"),
        "sleep" => ("Didn't sleep", "Sleep"),
        _ => ("Didn't shut down", "Shut Down"),
    };
    let line = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let body = if action == "sleep" && line.to_lowercase().contains("inhibit") {
        // (Sleep doesn't list what holds it up, as the other two do)
        "An app is keeping the computer awake. Close it, then choose Sleep again.".to_string()
    } else if line.to_lowercase().contains("inhibit") {
        format!("An app is holding it up. Choose {again} again to see which, and to {} anyway.", again.to_lowercase())
    } else if line.is_empty() {
        "systemctl stopped with an error.".to_string()
    } else {
        line.chars().take(200).collect()
    };
    (title.to_string(), body)
}

/// Run a sleep, restart or shutdown on a thread; when it's refused, say why
pub(crate) fn run_power(cmd: &[&str], action: &str) {
    let cmd: Vec<String> = cmd.iter().map(|s| s.to_string()).collect();
    let action = action.to_string();
    std::thread::spawn(move || {
        let mut c = Command::new(&cmd[0]);
        c.args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        {
            // (signals unblocked in the child, as bridge::run, audit #104)
            use std::os::unix::process::CommandExt;
            unsafe {
                c.pre_exec(|| {
                    tessera_core::util::child_signals();
                    Ok(())
                });
            }
        }
        let err = match c.output() {
            Ok(o) if o.status.success() => return,
            Ok(o) => String::from_utf8_lossy(&o.stderr).into_owned(),
            Err(e) => e.to_string(),
        };
        eprintln!("tessera-ui: system: {} refused: {}", cmd.join(" "), err.trim());
        let (title, body) = refused(&action, &err);
        helpers::notify_send(&["-a", "Tessera", "-i", "system-shutdown", &title, &body]);
    });
}

/// The systemd unit this session's Hyprland runs in (/proc/<pid>/cgroup; the
/// pid is the first line of its lock file), "" when it can't be read
fn compositor_cgroup() -> String {
    let sig = tessera_core::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
    if sig.is_empty() {
        return String::new();
    }
    let lock = std::fs::read_to_string(util::runtime_dir().join("hypr").join(sig).join("hyprland.lock")).unwrap_or_default();
    let Some(pid) = lock.lines().next().and_then(|l| l.trim().parse::<u32>().ok()) else { return String::new() };
    std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default()
}

/// How this session ends. One that uwsm started ("Hyprland (uwsm-managed)"
/// at the login screen: Hyprland is wayland-wm@….service then) by `uwsm
/// stop`: ended by Hyprland itself, it's taken from under its apps, which
/// are then killed instead of closed (wiki.hypr.land, uwsm; uwsm(1): "Do not
/// use compositor's native exit mechanism"). By this Hyprland's own unit,
/// not by whether uwsm is there: another session of yours may be uwsm's.
fn logout_command(cgroup: &str) -> &'static [&'static str] {
    if cgroup.contains("/wayland-wm@") {
        &["sh", "-c", "uwsm stop || exec hyprctl dispatch 'hl.dsp.exit()'"]
    } else {
        &["hyprctl", "dispatch", "hl.dsp.exit()"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sleep_asked_before_a_sleep_is_not_done_after_it() {
        assert!(!sleep_stale(1_000.0, 1_050.0));
        assert!(!sleep_stale(1_000.0, 4_100.0)); // (the lock took its 3 s)
        assert!(sleep_stale(1_000.0, 600_000.0));
    }

    #[test]
    fn game_mode_comes_back_only_in_the_same_hyprland() {
        let s = json!({"game": true, "antiFlash": false, "hypr": "abc_1"});
        assert_eq!(hypr_modes(&s, "abc_1"), (true, false));
        assert_eq!(hypr_modes(&s, "def_2"), (false, false));
        assert_eq!(hypr_modes(&Value::Null, "abc_1"), (false, false));
        assert_eq!(hypr_modes(&json!({"game": true, "hypr": ""}), ""), (false, false));
    }

    #[test]
    fn night_light_schedule_windows() {
        let sun = (6 * 60 + 30, 18 * 60 + 30);
        assert_eq!(night_window(&json!({}), sun), None);
        assert_eq!(night_window(&json!({"schedule": "off", "from": "20:00"}), sun), None);
        assert_eq!(night_window(&json!({"schedule": "sunset"}), sun), Some((18 * 60 + 30, 6 * 60 + 30)));
        assert_eq!(night_window(&json!({"schedule": "custom", "from": "22:15", "to": "06:45"}), sun), Some((22 * 60 + 15, 6 * 60 + 45)));
        assert_eq!(night_window(&json!({"schedule": "custom", "from": "junk"}), sun), Some((21 * 60, 7 * 60)));
        // across midnight, and within a day
        let night = (21 * 60, 7 * 60);
        assert!(in_night_window(23 * 60, night) && in_night_window(0, night) && in_night_window(6 * 60 + 59, night));
        assert!(!in_night_window(7 * 60, night) && !in_night_window(12 * 60, night));
        assert!(in_night_window(13 * 60, (13 * 60, 14 * 60)) && !in_night_window(14 * 60, (13 * 60, 14 * 60)));
        assert!(!in_night_window(5, (300, 300)));
    }

    #[test]
    fn night_light_switches_only_at_a_boundary() {
        // first look: on inside the window, left alone outside it
        assert_eq!(night_step(None, true), Some(true));
        assert_eq!(night_step(None, false), None);
        // the same wish: nothing (a switch by hand holds)
        assert_eq!(night_step(Some(true), true), None);
        assert_eq!(night_step(Some(false), false), None);
        // a boundary: the schedule wins again
        assert_eq!(night_step(Some(false), true), Some(true));
        assert_eq!(night_step(Some(true), false), Some(false));
        // a night: by hand off at 23:00 stays off until sunrise, then on again next evening
        let mut prev = None;
        let mut said = Vec::new();
        for wish in [false, true, true, true, false, false, true] {
            said.push(night_step(prev, wish));
            prev = Some(wish);
        }
        assert_eq!(said, vec![None, Some(true), None, None, Some(false), None, Some(true)]);
    }
    #[test]
    fn a_night_light_switched_by_hand_holds_across_a_restart() {
        // off by hand in the evening, the shell restarts: stays off until sunrise
        let s = night_saved(false, 4500, Some(true), "b1");
        assert_eq!(night_step(night_wished(&s, "b1"), true), None);
        // sunset came while no shell ran: on
        let s = night_saved(false, 4500, Some(false), "b1");
        assert_eq!(night_step(night_wished(&s, "b1"), true), Some(true));
        // on, and sunrise came meanwhile: off
        let s = night_saved(true, 4500, Some(true), "b1");
        assert_eq!(s["on"], true);
        assert_eq!(night_step(night_wished(&s, "b1"), false), Some(false));
        // another boot, an older shell's note, no schedule: a first look
        assert_eq!(night_wished(&s, "b2"), None);
        assert_eq!(night_wished(&json!({"on": true, "temp": 4500, "boot": "b1"}), "b1"), None);
        assert_eq!(night_wished(&night_saved(true, 4500, None, "b1"), "b1"), None);
        assert_eq!(night_saved(false, 4500, None, "b1"), Value::Null);
    }
    #[test]
    fn a_refused_shutdown_says_why() {
        assert!(power_asks("shutdown") && power_asks("restart") && power_asks("logout"));
        assert!(!power_asks("sleep") && !power_asks("lock"));
        let (t, b) = refused("shutdown", "Operation inhibited by \"Firefox\" (PID 42 \"firefox\", user me), reason is \"Downloading\".\nPlease retry operation after closing inhibitors and logging out other users.\n");
        assert_eq!(t, "Didn't shut down");
        assert_eq!(b, "An app is holding it up. Choose Shut Down again to see which, and to shut down anyway.");
        let (t, b) = refused("restart", "\nCall to Reboot failed: Access denied\n");
        assert_eq!((t.as_str(), b.as_str()), ("Didn't restart", "Call to Reboot failed: Access denied"));
        assert_eq!(refused("shutdown", "").1, "systemctl stopped with an error.");
        let (t, b) = refused("sleep", "Operation inhibited by \"mpv\".");
        assert!(t == "Didn't sleep" && b.starts_with("An app is keeping"), "{b}");
    }
    #[test]
    fn a_uwsm_session_is_ended_by_uwsm() {
        let uwsm = "0::/user.slice/user-1000.slice/user@1000.service/session.slice/wayland-wm@hyprland.desktop.service\n";
        assert_eq!(logout_command(uwsm)[..2], ["sh", "-c"]);
        assert!(logout_command(uwsm)[2].starts_with("uwsm stop || "));
        for plain in ["0::/user.slice/user-1000.slice/session-2.scope\n", ""] {
            assert_eq!(logout_command(plain), ["hyprctl", "dispatch", "hl.dsp.exit()"]);
        }
    }
    #[test]
    fn an_ended_child_is_told_from_a_running_one() {
        assert!(stat_zombie("4242 (hyprsunset) Z 1 4242 4242 0 -1"));
        assert!(!stat_zombie("4242 (hyprsunset) S 1 4242 4242 0 -1"));
        // (a name with ") Z" in it doesn't fool it)
        assert!(!stat_zombie("7 (a) Z (b) R 1 7"));
        assert!(!stat_zombie(""));
        assert!(!exited(std::process::id())); // (this test, running)
    }
    #[test]
    fn the_lock_mark_never_falls_back_to_a_shared_tmp() {
        assert_eq!(lock_mark_for(Some("/run/user/7".into()), Some("abc".into()), 7), "/run/user/7/tessera-locked-abc");
        assert_eq!(lock_mark_for(None, None, 1000), "/run/user/1000/tessera-locked-none");
        assert_eq!(lock_mark_for(Some(String::new()), Some(String::new()), 1000), "/run/user/1000/tessera-locked-none");
    }
    #[test]
    fn caffeine_words() {
        assert_eq!(awake_subtitle(0), "Staying awake until you turn it off");
        assert_eq!(awake_subtitle(30), "Staying awake for 30 min");
        assert_eq!(awake_subtitle(60), "Staying awake for 1 hour");
        assert_eq!(awake_subtitle(120), "Staying awake for 2 hours");
        assert_eq!(awake_subtitle(90), "Staying awake for 1.5 hours");
    }
    #[test]
    fn levels() {
        assert_eq!(gap_levels("comfortable"), (5, 10));
        assert_eq!(gap_levels("weird"), (3, 4));
        assert_eq!(opacity_levels("more"), Some((0.92, 0.86)));
        assert_eq!(opacity_levels("custom"), None);
    }
}
