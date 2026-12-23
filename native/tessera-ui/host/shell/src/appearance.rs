//! Cool-down and what the glass follows that only the shell knows:
//! shell/common/CoolDown.qml, and RustUi.qml's `glassLine`
//! (`{"src":"shell","kind":"glass","tone":"#rrggbb","cooldown":"keep"}`: the
//! wallpaper's tone and Cool-down's cheaper glass; said at the start and on
//! each change). `qs ipc call cooldown toggle | on | off`.
//!
//!   cooldown.hot [bool]       the island's temperature watch (island.rs)
//!   cooldown.battery [bool]   on battery (the power service)
//!   cooldown.answer [bool]    the "Running hot" alert's Cool down / Not now
//!   cooldown.toggle           the Control Center control
//! State: "cooldown" {active, why, glass, motionScale, pauseLive}.
//!
//! While it is on, as set: the glass turns frosted or solid, Hyprland's blur
//! gets lighter (fewer, smaller passes), animations get shorter (Theme.motion),
//! a live wallpaper pauses, and (if asked) the laptop's own panel drops to its
//! lowest refresh rate. All of it comes back when cool-down ends, also after a
//! restart in the middle (what it changed is kept in state.json's coolDown).

use crate::common::*;
use serde_json::{json, Value};
use std::any::Any;
use tessera_core::host::{Host, Service};

enum Msg {
    Tone(String, Option<String>),
    /// the current blur, read: (passes, size)
    Blur(i64, i64),
    /// hyprctl -j monitors
    Monitors(Value),
    /// Hyprland reloaded its config (its blur and rates are the file's again)
    Reapply,
    /// the 30 s ping for a plugin that is missing
    Ping,
}

#[derive(Default)]
pub struct Appearance {
    cool: Cool,
    tone: Option<String>,
    tone_for: String,
    sent: String,
    last_active: bool,
    /// the blur the config had, to put back
    saved_blur: Option<(i64, i64)>,
    reading_blur: bool,
    /// output -> the refresh rate before cool-down
    saved_rates: serde_json::Map<String, Value>,
    /// the window frost the plugin was last told (None: not since it was found)
    frost_sent: Option<f32>,
    /// pings for the glass plugin: at start, and now and then while it is missing
    ping_timer: slint::Timer,
}

/// The (width, height, rate) modes a monitor lists: "2560x1600@165.00Hz"
pub fn parse_mode(m: &str) -> Option<(i64, i64, f64)> {
    let (wh, rest) = m.split_once('@')?;
    let (w, h) = wh.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?, rest.strip_suffix("Hz")?.parse().ok()?))
}

/// The lowest rate (40 Hz or more) at the monitor's own resolution, if it differs
pub fn lowest_rate(modes: &[String], width: i64, height: i64, current: f64) -> Option<f64> {
    let pick = modes.iter().filter_map(|m| parse_mode(m)).filter(|(w, h, r)| *w == width && *h == height && *r >= 40.0).map(|(_, _, r)| r).fold(f64::INFINITY, f64::min);
    (pick.is_finite() && (pick - current).abs() >= 0.5).then_some(pick)
}

/// The cheaper glass Cool-down chose, or battery saver's frosted glass (no
/// lens: its refraction is the costliest part) when Cool-down keeps it
pub fn saver_glass(cool: &str, saver: bool) -> String {
    if saver && cool == "keep" { "frosted".into() } else { cool.into() }
}

/// Is this output the laptop's own panel (eDP, LVDS, DSI)
pub fn internal(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p))
}

fn hypr_eval(lua: &str) {
    // (its "error: …" in the log: a refused hl.config looked applied)
    let lua = lua.to_string();
    std::thread::spawn(move || tessera_core::services::hypr::eval_logged(&lua));
}

impl Appearance {
    fn cfg_cool<'a>(&self, h: &'a Host) -> &'a Value {
        h.cfg()
    }

    fn glass_line(&self, h: &Host) -> Value {
        json!({"src": "shell", "kind": "glass", "tone": self.tone.clone().unwrap_or_default(), "cooldown": saver_glass(&self.cool.glass(self.cfg_cool(h)), tessera_core::saver::on())})
    }

    /// Say the glass line when it changed
    fn say_glass(&mut self, h: &mut Host) {
        let line = self.glass_line(h);
        let text = line.to_string();
        if text != self.sent {
            self.sent = text;
            h.say(line);
        }
    }

    fn publish(&self, h: &mut Host) {
        // (a copy: h is written to below)
        let c = &self.cfg_cool(h).clone();
        let active = self.cool.active(c);
        let why = if !active {
            if self.cool.snoozed || self.cool.declined { "Off until it cools or you plug in" } else { "" }
        } else if self.cool.manual {
            "Turned on"
        } else if self.cool.hot_on(c) {
            "The CPU is hot"
        } else {
            "On battery"
        };
        let pause = active && cfg_bool(c, "cooling.pauseLiveWallpaper", true);
        // (savedRates: the rates before cool-down lowered them, CoolDown.savedRates: host-system's
        // Displays keeps those in what it saves, and shows a lowered screen as lowered)
        let state = json!({"active": active, "why": why, "glass": self.cool.glass(c), "motionScale": self.cool.motion_scale(c), "pauseLive": pause, "hot": self.cool.hot, "savedRates": self.saved_rates});
        h.set_state("cooldown", state);
        // what the Settings pages and the lock read of the wallpaper and the look
        h.set_state("wallpaper.tone", json!(self.tone.clone().unwrap_or_default()));
        h.set_state("wallpaper.path", json!(Self::picture(h)));
        h.set_state("dark", json!(dark(c)));
    }

    /// The wallpaper showing now (for its tone)
    fn picture(h: &Host) -> String {
        tessera_core::wallpaper::showing_now(h.cfg(), material(h.cfg()))
    }

    fn read_tone(&mut self, h: &mut Host) {
        let pic = Self::picture(h);
        if pic == self.tone_for || pic.is_empty() {
            return;
        }
        self.tone_for = pic.clone();
        let send = h.sender("Appearance");
        std::thread::spawn(move || {
            let tone = wallpaper_tone(&pic);
            send(Box::new(Msg::Tone(pic, tone)));
        });
    }

    /// Something changed: say it, and do what Cool-down changes
    /// GlassPlugin.qml's window frost and what is known of the plugin: its
    /// version (2+: gloss, 3 and 4: see mouse.rs) in the state `glass`
    fn glass_plugin(&mut self, h: &mut Host) {
        // (frost is one blur everywhere now: the plugin is told none extra
        // over windows, so an older plugin build matches too)
        let frost = 0.0f32;
        let ok = h.st.shell.plugin;
        if ok && self.frost_sent != Some(frost) {
            h.st.shell.glass.window_frost(frost);
            self.frost_sent = Some(frost);
        }
        if !ok {
            self.frost_sent = None; // (a plugin that loads later starts blank)
        }
        h.set_state("glass", json!({"available": ok, "version": tessera_core::services::hypr::plugin_version(), "frost": frost}));
    }

    fn changed(&mut self, h: &mut Host) {
        self.glass_plugin(h);
        self.cool.spell_over(h.cfg());
        let active = self.cool.active(h.cfg());
        if !active && self.last_active {
            // coming back
            self.restore(h);
        }
        if active != self.last_active || self.light_blur(h) != (self.saved_blur.is_some() || self.reading_blur) {
            self.apply_blur(h);
            self.apply_rates(h);
        }
        self.last_active = active;
        self.say_glass(h);
        self.publish(h);
    }

    fn light_blur(&self, h: &Host) -> bool {
        self.cool.active(h.cfg()) && cfg_bool(h.cfg(), "cooling.lightBlur", true)
    }

    fn apply_blur(&mut self, h: &mut Host) {
        if self.light_blur(h) {
            match self.saved_blur {
                None if !self.reading_blur => {
                    self.reading_blur = true;
                    let send = h.sender("Appearance");
                    std::thread::spawn(move || {
                        let out = capture(&["sh", "-c", "hyprctl -j getoption decoration:blur:passes; hyprctl -j getoption decoration:blur:size"]).unwrap_or_default();
                        let nums: Vec<i64> = out.split("\"int\":").skip(1).filter_map(|p| p.trim().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()).collect();
                        send(Box::new(Msg::Blur(nums.first().copied().unwrap_or(3), nums.get(1).copied().unwrap_or(8))));
                    });
                }
                Some(_) => hypr_eval("hl.config({ decoration = { blur = { passes = 1, size = 5 } } })"),
                None => {}
            }
        } else if let Some((passes, size)) = self.saved_blur.take() {
            hypr_eval(&format!("hl.config({{ decoration = {{ blur = {{ passes = {passes}, size = {size} }} }} }})"));
            self.remember();
        }
    }

    fn remember(&self) {
        let v = if self.saved_blur.is_none() && self.saved_rates.is_empty() { Value::Null } else { json!({"blur": self.saved_blur.map(|(p, s)| json!({"passes": p, "size": s})), "rates": self.saved_rates}) };
        ui_set("coolDown", v);
    }

    /// The laptop's own panel at its lowest rate while cool-down is on (only if asked for)
    fn apply_rates(&mut self, h: &mut Host) {
        let low = self.cool.active(h.cfg()) && cfg_bool(h.cfg(), "cooling.refreshDrop", false);
        if !low && self.saved_rates.is_empty() {
            return;
        }
        let send = h.sender("Appearance");
        std::thread::spawn(move || {
            if let Some(out) = capture(&["hyprctl", "-j", "monitors"]) {
                if let Ok(v) = serde_json::from_str::<Value>(&out) {
                    send(Box::new(Msg::Monitors(v)));
                }
            }
        });
    }

    fn monitors(&mut self, h: &mut Host, mons: Value) {
        let low = self.cool.active(h.cfg()) && cfg_bool(h.cfg(), "cooling.refreshDrop", false);
        let set_rate = |m: &Value, rate: f64| {
            let mut lua = format!("hl.monitor({{ output = \"{}\", mode = \"{}x{}@{:.2}\", position = \"{}x{}\", scale = {}", m["name"].as_str().unwrap_or(""), m["width"], m["height"], rate, m["x"], m["y"], m["scale"]);
            if m["transform"].as_i64().unwrap_or(0) != 0 {
                lua.push_str(&format!(", transform = {}", m["transform"]));
            }
            lua.push_str(" })");
            hypr_eval(&lua);
        };
        let mut saved = self.saved_rates.clone();
        for m in mons.as_array().cloned().unwrap_or_default() {
            let name = m["name"].as_str().unwrap_or("").to_string();
            if !internal(&name) || m["mirrorOf"].as_str().is_some_and(|x| x != "none") {
                continue;
            }
            let current = m["refreshRate"].as_f64().unwrap_or(0.0);
            if !low {
                // Only put back what cool-down changed
                if let Some(was) = saved.get(&name).and_then(Value::as_f64) {
                    if (was - current).abs() >= 0.5 {
                        set_rate(&m, was);
                    }
                }
                saved.remove(&name);
                continue;
            }
            let modes: Vec<String> = m["availableModes"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            let Some(pick) = lowest_rate(&modes, m["width"].as_i64().unwrap_or(0), m["height"].as_i64().unwrap_or(0), current) else { continue };
            saved.entry(name).or_insert(json!(current));
            set_rate(&m, pick);
        }
        self.saved_rates = saved;
        self.remember();
    }

    fn restore(&mut self, h: &mut Host) {
        let _ = h;
    }
}

impl Service for Appearance {
    fn name(&self) -> &'static str {
        "Appearance"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["cooldown"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["cooldown"]
    }
    fn start(&mut self, h: &mut Host) {
        // what a restart in the middle of cool-down left (to put back)
        let s = ui_get("coolDown");
        if s.is_object() {
            if let (Some(p), Some(z)) = (s["blur"]["passes"].as_i64(), s["blur"]["size"].as_i64()) {
                self.saved_blur = Some((p, z));
            }
            if let Some(r) = s["rates"].as_object() {
                self.saved_rates = r.clone();
            }
        }
        h.st.shell.want("status");
        // Is the plugin there? Asked at start (the first answer came before the loop), again
        // after 1.5 s, and every 30 s while it is missing (plugins load after config reloads)
        let glass = h.st.shell.glass.clone();
        slint::Timer::single_shot(std::time::Duration::from_millis(1500), {
            let g = glass.clone();
            move || g.ping()
        });
        let send = h.sender("Appearance");
        self.ping_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(30), move || send(Box::new(Msg::Ping)));
        // A config reload puts back the file's blur and refresh rates: cool-down
        // applies its own again (as System does for its settings)
        let send = h.sender("Appearance");
        std::thread::Builder::new()
            .name("appearance-reload".into())
            .spawn(move || loop {
                use std::io::BufRead;
                let Some(path) = tessera_core::services::hypr::dir().map(|d| d.join(".socket2.sock")) else { return };
                if let Ok(s) = std::os::unix::net::UnixStream::connect(path) {
                    for l in std::io::BufReader::new(s).lines().map_while(Result::ok) {
                        if l.starts_with("configreloaded>>") {
                            send(Box::new(Msg::Reapply));
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(3));
            })
            .ok();
        self.read_tone(h);
        self.changed(h);
        // (once: puts back what a restart left, if cool-down has ended meanwhile)
        self.apply_blur(h);
        self.apply_rates(h);
    }
    fn plugin_changed(&mut self, h: &mut Host) {
        self.frost_sent = None;
        self.glass_plugin(h);
    }
    fn config_changed(&mut self, h: &mut Host) {
        self.read_tone(h);
        self.changed(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call.strip_prefix("cooldown.").unwrap_or("") {
            "hot" => {
                self.cool.hot = args[0].as_bool().unwrap_or(false);
                if !self.cool.hot {
                    self.cool.accepted = false;
                    self.cool.declined = false;
                }
            }
            "battery" => {
                self.cool.on_battery = args[0].as_bool().unwrap_or(false);
            }
            "answer" => {
                if args[0].as_bool().unwrap_or(false) {
                    self.cool.accepted = true;
                    // Low Power comes with the yes
                    h.ask("power.ask", json!(["cooldown", "power-saver", "cooling down"]));
                } else {
                    self.cool.declined = true;
                }
                h.ask("island.hotAnswered", json!([]));
            }
            "toggle" => {
                let c = h.cfg().clone();
                self.cool.toggle(&c);
            }
            other => eprintln!("tessera-ui: host: no cooldown.{other}"),
        }
        self.changed(h);
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, _args: &[String]) -> Option<String> {
        match func {
            "toggle" => {
                let c = h.cfg().clone();
                self.cool.toggle(&c);
            }
            "on" => {
                self.cool.snoozed = false;
                self.cool.manual = true;
            }
            "off" => {
                self.cool.manual = false;
                if self.cool.automatic(h.cfg()) {
                    self.cool.snoozed = true;
                }
            }
            _ => {}
        }
        self.changed(h);
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<Msg>() else { return };
        match *m {
            Msg::Ping => {
                if !h.st.shell.plugin {
                    h.st.shell.glass.ping();
                }
            }
            Msg::Tone(pic, tone) => {
                if pic == self.tone_for {
                    self.tone = tone;
                    self.say_glass(h);
                }
            }
            Msg::Blur(passes, size) => {
                self.reading_blur = false;
                // Cool-down may have ended while this was reading: then nothing was changed
                if !self.light_blur(h) {
                    return;
                }
                self.saved_blur = Some((passes, size));
                self.remember();
                self.apply_blur(h);
            }
            Msg::Monitors(v) => self.monitors(h, v),
            Msg::Reapply => {
                // (a plugin loaded or taken out reloads the config: one loaded
                // again at the same version is blank; 24 Dec)
                h.st.shell.glass.ping();
                // (only while cool-down holds them: else there is nothing to put back)
                if !self.cool.active(h.cfg()) {
                    return;
                }
                self.saved_blur = None;
                self.apply_blur(h);
                self.apply_rates(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_saver_frosts_the_glass() {
        assert_eq!(saver_glass("keep", true), "frosted");
        assert_eq!(saver_glass("solid", true), "solid");
        assert_eq!(saver_glass("frosted", true), "frosted");
        assert_eq!(saver_glass("keep", false), "keep");
    }

    #[test]
    fn turned_off_by_hand_lasts_the_hot_spell() {
        let cfg = json!({});
        let mut c = Cool { hot: true, ..Default::default() };
        assert!(c.active(&cfg));
        c.toggle(&cfg);
        c.spell_over(&cfg);
        assert!(c.snoozed && !c.active(&cfg), "still hot: stays off");
        // cooled, then hot again: on by itself
        c.hot = false;
        c.spell_over(&cfg);
        c.hot = true;
        assert!(c.active(&cfg));
    }

    #[test]
    fn modes_parse() {
        assert_eq!(parse_mode("2560x1600@165.00Hz"), Some((2560, 1600, 165.0)));
        assert_eq!(parse_mode("1920x1080"), None);
    }

    #[test]
    fn the_lowest_rate_at_the_same_resolution() {
        let modes: Vec<String> = ["2560x1600@165.00Hz", "2560x1600@48.00Hz", "2560x1600@30.00Hz", "1920x1080@40.00Hz"].iter().map(|s| s.to_string()).collect();
        assert_eq!(lowest_rate(&modes, 2560, 1600, 165.0), Some(48.0));
        // already there
        assert_eq!(lowest_rate(&modes, 2560, 1600, 48.0), None);
        // no mode of 40 Hz or more at that size
        assert_eq!(lowest_rate(&modes, 1280, 800, 60.0), None);
    }

    #[test]
    fn only_the_laptop_panel() {
        assert!(internal("eDP-1") && internal("LVDS-1") && internal("DSI-1"));
        assert!(!internal("DP-1") && !internal("HDMI-A-1"));
    }
}
