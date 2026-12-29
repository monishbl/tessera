//! Display brightness (replaces services/Brightness.qml). The built-in
//! panel's backlight is core's services::brightness (sysfs + logind, what
//! brightnessctl does without a udev rule); the other half, external
//! monitors through ddcutil (DDC/CI), is here. `value`, `set()` and
//! `available` act on the display that has focus when it's an external with
//! DDC, else on the built-in backlight, so the keys, the slider and the OSD
//! follow the display you're working on.
//!
//! DDC: `ddcutil detect` takes seconds, so it runs in the background a little
//! after start and again when displays come and go; each display's value is
//! read once when it's found and when it gets focus. Writes are coalesced per
//! display (a DDC write takes about 50-200 ms); reads and writes run one at a
//! time.
//!
//! Calls (prefix "brightness"): set(v, quiet), setFor(id, v, quiet), rescan.
//! IPC `brightness rescan | status | dim | undim` (dim/undim: the idle step's,
//! idle-action.sh, for external monitors; IdleDim). State on the bus as "brightness": {value,
//! available, external, displayName, displays:[{id,name,value,builtIn}],
//! ddcDisplays:[{output,bus,model}], ddcValues, ddcInstalled, ddcProblem,
//! ddcScanned, ddcScanning, backlight}. And in the host's state, for the
//! surfaces: "displays" (each with its level) and "brightnessNow" {external,
//! name, value, changes}: the display the keys move, and a count of the
//! changes set on an external one (the OSD shows on each; #401).

use super::common::*;
use serde_json::{json, Map, Value};
use std::any::Any;
use std::collections::BTreeMap;
use std::time::Duration;
use tessera_core::host::{Host, Service};
use tessera_core::services::brightness::{self, Backlight};
use tessera_core::services::hypr::Snapshot;

/// How long one ddcutil read or write may take (they take well under a
/// second; a monitor asleep, behind a KVM or an MST hub may never answer)
const DDC_LIMIT: Duration = Duration::from_secs(10);

pub(crate) const NAME: &str = "Brightness";

#[derive(Clone, Debug, PartialEq)]
pub struct Ddc {
    pub output: String,
    pub bus: u32,
    pub model: String,
}

/// `ddcutil detect --brief` (or the probe's "PROBLEM module|access"): the
/// problem ("", module, access) and the usable displays
pub fn parse_detect(text: &str) -> (String, Vec<Ddc>) {
    if let Some(r) = text.strip_prefix("PROBLEM ") {
        let w: String = r.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if !w.is_empty() {
            return (w, vec![]);
        }
    }
    let low = text.to_lowercase();
    let problem = if low.contains("permission denied") || low.contains("ddcutil requires module i2c-dev") {
        if low.contains("i2c-dev") { "module" } else { "access" }
    } else {
        ""
    };
    // Blocks start with "Display N" (usable) or "Invalid display"
    let mut blocks: Vec<Vec<&str>> = vec![vec![]];
    for l in text.lines() {
        if l.trim().is_empty() {
            blocks.push(vec![]);
        } else {
            blocks.last_mut().unwrap().push(l);
        }
    }
    let after = |b: &[&str], key: &str| -> Option<String> { b.iter().find_map(|l| l.trim_start().strip_prefix(key).map(|r| r.trim().to_string())) };
    let mut found = vec![];
    for b in blocks {
        let usable = b.iter().any(|l| {
            let t = l.trim_start();
            t.strip_prefix("Display ").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        });
        if !usable {
            continue;
        }
        let bus = after(&b, "I2C bus:").and_then(|r| r.strip_prefix("/dev/i2c-").and_then(|n| n.split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse().ok())));
        let conn = after(&b, "DRM connector:").or_else(|| after(&b, "DRM_connector:")).and_then(|r| {
            let r = r.strip_prefix("card")?;
            let (_, rest) = r.split_once('-')?;
            rest.split_whitespace().next().map(str::to_string)
        });
        let (Some(bus), Some(conn)) = (bus, conn) else { continue };
        let mon = after(&b, "Monitor:").unwrap_or_default();
        let model = mon.split(':').nth(1).filter(|m| !m.trim().is_empty()).unwrap_or(&conn).trim().to_string();
        found.push(Ddc { output: conn, bus, model });
    }
    (problem.to_string(), found)
}

/// "VCP 10 C 50 100" (current, max)
pub fn parse_vcp(text: &str) -> Option<(u32, u32)> {
    let t: Vec<&str> = text.split_whitespace().collect();
    t.windows(5).find_map(|w| (w[0] == "VCP" && w[1] == "10" && w[2] == "C").then(|| Some((w[3].parse().ok()?, w[4].parse().ok()?)))?).filter(|(_, m)| *m > 0)
}

/// (no /dev/i2c-* with the module there, /sys/class/i2c-dev: "none", nothing to
/// load. A virtual machine was told to load a module it had)
const DETECT: &str = "set -- ${TESSERA_DEV:-/dev}/i2c-*; [ -e \"$1\" ] || { if [ -d \"${TESSERA_SYSFS:-/sys}/class/i2c-dev\" ]; then echo 'PROBLEM none'; else echo 'PROBLEM module'; fi; exit 0; }; ok=; for d; do [ -r \"$d\" ] && [ -w \"$d\" ] && ok=1; done; [ -n \"$ok\" ] || { echo 'PROBLEM access'; exit 0; }; exec ddcutil detect --brief 2>&1";

/// External monitors dimmed while you're away (24 Dec: only a laptop's own
/// screen dimmed). What each was at is kept in a file until it's read back at
/// that level: a monitor keeps the level it's given through a crash or a
/// restart, and one just waking from its sleep often misses the first write.
#[derive(Debug, Default)]
pub struct IdleDim {
    /// output -> its level before
    was: BTreeMap<String, f64>,
    /// those being put back -> how often it was tried
    back: BTreeMap<String, u32>,
}

/// The idle level: a tenth, as the laptop's own screen (idle-action.sh)
const DIM_TO: f64 = 0.1;
const TRIES: u32 = 6;

impl IdleDim {
    pub fn load(text: &str) -> Self {
        Self { was: serde_json::from_str(text).unwrap_or_default(), back: BTreeMap::new() }
    }
    pub fn text(&self) -> String {
        if self.was.is_empty() { String::new() } else { serde_json::to_string(&self.was).unwrap_or_default() }
    }
    /// You're away: what to write (never brighter; one dimmed already keeps
    /// the level it had first)
    pub fn dim(&mut self, values: &BTreeMap<String, f64>) -> Vec<(String, f64)> {
        let mut out = vec![];
        for (o, v) in values.iter().filter(|(_, v)| **v > DIM_TO) {
            self.was.entry(o.clone()).or_insert(*v);
            out.push((o.clone(), DIM_TO));
        }
        self.back.clear();
        out
    }
    /// You're back: what to write
    pub fn undim(&mut self) -> Vec<(String, f64)> {
        self.back = self.was.keys().map(|o| (o.clone(), 0)).collect();
        self.was.iter().map(|(o, v)| (o.clone(), *v)).collect()
    }
    /// A level read back while putting it back (None: it didn't answer).
    /// Some: write this again
    pub fn read(&mut self, output: &str, got: Option<f64>) -> Option<f64> {
        let tries = self.back.get_mut(output)?;
        let want = self.was.get(output).copied()?;
        if got.is_some_and(|g| (g - want).abs() < 0.02) {
            self.touched(output);
            return None;
        }
        *tries += 1;
        if *tries >= TRIES {
            // (off or gone: its level stays in the file, for the next time
            // it's found)
            self.back.remove(output);
            return None;
        }
        Some(want)
    }
    /// You set it yourself, or it's back: nothing to put back
    pub fn touched(&mut self, output: &str) -> bool {
        self.back.remove(output);
        self.was.remove(output).is_some()
    }
    /// What it was at before the dim (a brightness key steps from there: its
    /// press is also what wakes the screen)
    pub fn level(&self, output: &str) -> Option<f64> {
        self.was.get(output).copied()
    }
    pub fn restoring(&self) -> Vec<String> {
        self.back.keys().cloned().collect()
    }
}

fn dim_note() -> std::path::PathBuf {
    crate::util::state_dir().join("idle-dimmed-displays.json")
}

enum M {
    /// look whether the displays being put back are
    CheckBack,
    StartScan,
    Detected(String),
    Read(String, String),
    Written,
}

#[derive(Default)]
pub struct Brightness {
    ddc: Vec<Ddc>,
    values: BTreeMap<String, f64>,
    max: BTreeMap<String, u32>,
    problem: String,
    scanned: bool,
    detecting: bool,
    detect_again: bool,
    /// a DDC read or write is running (they go one at a time)
    op_busy: bool,
    read_queue: Vec<String>,
    read_at: BTreeMap<String, f64>,
    pending: BTreeMap<String, f64>,
    reading: String,
    focused: String,
    scan: slint::Timer,
    last: Value,
    installed: bool,
    /// levels set on an external display (the OSD shows each)
    changes: u64,
    idle: IdleDim,
    /// dimmed by this shell, and you aren't back yet
    dimmed_here: bool,
    check: slint::Timer,
}

/// A level stepped by D, kept in LOW..1 on a 0.1 % grid (the keys' step)
pub fn step_level(now: f64, d: f64, low: f64) -> f64 {
    (((now + d) * 1000.0).round() / 1000.0).clamp(low, 1.0)
}

impl Brightness {
    fn target(&self) -> Option<&Ddc> {
        self.ddc.iter().find(|d| d.output == self.focused)
    }

    fn backlight(h: &Host) -> (bool, f64) {
        h.st.shell.get::<Backlight>().map(|b| (b.present, b.value)).unwrap_or((false, 0.5))
    }

    fn publish(&mut self, h: &mut Host) {
        let (present, bl) = Self::backlight(h);
        let t = self.target();
        let value = t.map(|d| self.values.get(&d.output).copied().unwrap_or(0.5)).unwrap_or(bl);
        let mut displays = vec![];
        if present {
            displays.push(json!({"id": "backlight", "name": "Built-in display", "value": bl, "builtIn": true}));
        }
        for d in &self.ddc {
            displays.push(json!({"id": d.output, "name": if d.model.is_empty() { &d.output } else { &d.model }, "value": self.values.get(&d.output).copied().unwrap_or(0.5), "builtIn": false}));
        }
        let vals: Map<String, Value> = self.values.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        let v = json!({
            "value": value, "available": t.is_some() || present, "external": t.is_some(), "displayName": t.map(|d| d.model.clone()).unwrap_or_default(),
            "displays": displays, "ddcDisplays": self.ddc.iter().map(|d| json!({"output": d.output, "bus": d.bus, "model": d.model})).collect::<Vec<_>>(),
            "ddcValues": vals, "ddcInstalled": self.installed, "ddcProblem": self.problem, "ddcScanned": self.scanned, "ddcScanning": self.detecting,
            "backlight": present, "target": t.map(|d| json!({"output": d.output, "bus": d.bus, "model": d.model})),
        });
        // (straight to the surfaces: the OSD follows an external display's level)
        h.set_state("displays", v["displays"].clone());
        h.set_state("brightnessNow", json!({"external": v["external"], "name": v["displayName"], "value": v["value"], "changes": self.changes}));
        if v != self.last {
            crate::bus::put(NAME, v.clone());
            self.last = v;
        }
    }

    fn hush(h: &mut Host) {
        h.tell("osd", json!({"hush": "brightness"})); // (tessera-ui's OSD, when it draws it)
    }

    fn set_ddc(&mut self, h: &mut Host, output: &str, v: f64) {
        let x = v.clamp(0.0, 1.0);
        self.values.insert(output.into(), x);
        if tessera_core::env::sandboxed() {
            return; // (real monitors: the sandbox never writes)
        }
        self.pending.insert(output.into(), x);
        self.flush_ddc(h);
    }

    fn flush_ddc(&mut self, h: &mut Host) {
        if self.op_busy {
            return;
        }
        let Some(out) = self.pending.keys().next().cloned() else { return self.next_read(h) };
        let v = self.pending.remove(&out).unwrap_or(0.0);
        let Some(d) = self.ddc.iter().find(|d| d.output == out).cloned() else { return self.flush_ddc(h) };
        self.op_busy = true;
        let send = h.sender(NAME);
        let val = (v * self.max.get(&out).copied().unwrap_or(100) as f64).round() as i64;
        // (a deadline: a monitor that stopped answering DDC/CI must not hold
        // op_busy, and every later change on every display, for ever)
        capture_then_within(
            vec!["ddcutil".into(), "--bus".into(), d.bus.to_string(), "--noverify".into(), "setvcp".into(), "10".into(), val.to_string()],
            None,
            Some(DDC_LIMIT),
            move |_, _| send(Box::new(M::Written)),
        );
    }

    fn read_ddc(&mut self, h: &mut Host, output: &str) {
        if self.op_busy && self.reading == output {
            return;
        }
        if !self.read_queue.iter().any(|o| o == output) {
            self.read_queue.push(output.into());
        }
        self.next_read(h);
    }

    fn next_read(&mut self, h: &mut Host) {
        if self.op_busy || self.read_queue.is_empty() {
            return;
        }
        let out = self.read_queue.remove(0);
        let Some(d) = self.ddc.iter().find(|d| d.output == out).cloned() else { return self.next_read(h) };
        self.op_busy = true;
        self.reading = d.output.clone();
        self.read_at.insert(d.output.clone(), now_ms());
        let send = h.sender(NAME);
        let o = d.output.clone();
        capture_then_within(
            vec!["ddcutil".into(), "--bus".into(), d.bus.to_string(), "--brief".into(), "getvcp".into(), "10".into()],
            None,
            Some(DDC_LIMIT),
            move |_, t| send(Box::new(M::Read(o, t))),
        );
    }

    fn rescan(&mut self, h: &mut Host) {
        if !self.installed {
            return;
        }
        if self.detecting {
            self.detect_again = true;
        } else {
            self.detecting = true;
            let send = h.sender(NAME);
            capture_then_within(sh_cmd(DETECT, &[]), None, Some(Duration::from_secs(60)), move |_, t| send(Box::new(M::Detected(t))));
        }
    }

    fn schedule_scan(&mut self, h: &Host) {
        if self.installed {
            let send = h.sender(NAME);
            self.scan.start(slint::TimerMode::SingleShot, Duration::from_millis(4000), move || send(Box::new(M::StartScan)));
        }
    }

    fn keep_note(&self) {
        let text = self.idle.text();
        tessera_core::cfgfile::FILES.run(move || {
            if text.is_empty() {
                let _ = std::fs::remove_file(dim_note());
            } else {
                let _ = crate::util::write_atomic(&dim_note(), &text);
            }
        });
    }

    /// Set by you: what the idle dim remembers for it no longer counts
    fn set_by_you(&mut self, h: &mut Host, output: &str, v: f64) {
        if self.idle.touched(output) {
            self.keep_note();
        }
        self.set_ddc(h, output, v);
    }

    fn idle_dim(&mut self, h: &mut Host) {
        let here: BTreeMap<String, f64> = self.values.iter().filter(|(o, _)| self.ddc.iter().any(|d| d.output == **o)).map(|(o, v)| (o.clone(), *v)).collect();
        let set = self.idle.dim(&here);
        if set.is_empty() {
            return;
        }
        self.dimmed_here = true;
        self.check.stop();
        self.keep_note(); // (before the write: a crash between still knows)
        for (o, v) in set {
            self.set_ddc(h, &o, v);
        }
    }

    fn idle_undim(&mut self, h: &mut Host) {
        self.dimmed_here = false;
        for (o, v) in self.idle.undim() {
            if self.ddc.iter().any(|d| d.output == o) {
                self.set_ddc(h, &o, v);
            }
        }
        self.check_back(h);
    }

    /// Read them again in a moment, while any is being put back
    fn check_back(&mut self, h: &Host) {
        if self.idle.restoring().is_empty() {
            return;
        }
        let send = h.sender(NAME);
        self.check.start(slint::TimerMode::SingleShot, Duration::from_millis(2500), move || send(Box::new(M::CheckBack)));
    }

    fn set_backlight(&self, v: f64) {
        brightness::set(v);
    }
}

impl Service for Brightness {
    fn name(&self) -> &'static str {
        NAME
    }
    fn calls(&self) -> &'static [&'static str] {
        &["brightness"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["brightness"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("brightness");
        h.st.shell.want("hypr");
        self.installed = has_tool("ddcutil");
        self.idle = IdleDim::load(&std::fs::read_to_string(dim_note()).unwrap_or_default());
        // A few seconds after start (not in the startup rush)
        self.schedule_scan(h);
        self.publish(h);
    }
    // (what it shows follows the backlight's readings and the focused
    // screen as they arrive: it was a 500 ms poll of both, 17 Nov)
    fn data(&mut self, h: &mut Host, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<Snapshot>() {
            // Focus moved to an external: read it again (its own buttons may
            // have changed it), not again right after a read
            let focused = h.st.shell.get::<Snapshot>().map(|s| s.focused.clone()).unwrap_or_default();
            if focused != self.focused {
                self.focused = focused;
                if let Some(o) = self.target().map(|d| d.output.clone()) {
                    if now_ms() - self.read_at.get(&o).copied().unwrap_or(0.0) > 10000.0 {
                        self.read_ddc(h, &o);
                    }
                }
                self.publish(h);
            }
        } else if what == std::any::TypeId::of::<Backlight>() {
            self.publish(h);
        }
    }
    fn outputs_changed(&mut self, h: &mut Host) {
        self.schedule_scan(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let a = args_list(args);
        let f = |i: usize| a.get(i).and_then(Value::as_f64).unwrap_or(0.0);
        let q = |i: usize| a.get(i).and_then(Value::as_bool).unwrap_or(false);
        match call.strip_prefix("brightness.").unwrap_or("") {
            "set" => {
                if q(1) {
                    Self::hush(h);
                }
                if let Some(o) = self.target().map(|d| d.output.clone()) {
                    self.changes += 1;
                    self.set_by_you(h, &o, f(0));
                } else if Self::backlight(h).0 {
                    self.set_backlight(f(0));
                }
            }
            // a brightness key, the bar's scroll: a step on the display the
            // keys move (an external one through DDC when it has focus, else
            // the built-in backlight). The keys and the scroll wrote the
            // backlight only: with the laptop's panel off they dimmed the
            // dark panel, never the monitor (GitHub #3)
            "step" => {
                if q(1) {
                    Self::hush(h);
                }
                if let Some(o) = self.target().map(|d| d.output.clone()) {
                    let now = self.idle.level(&o).or_else(|| self.values.get(&o).copied()).unwrap_or(0.5);
                    self.changes += 1;
                    self.set_by_you(h, &o, step_level(now, f(0), 0.0));
                } else if let (true, now) = Self::backlight(h) {
                    self.set_backlight(step_level(now, f(0), 0.01));
                }
            }
            "setFor" => {
                let id = str_arg(&a, 0);
                if q(2) {
                    Self::hush(h);
                }
                if id != "backlight" {
                    self.changes += 1;
                    self.set_by_you(h, &id, f(1));
                } else if Self::backlight(h).0 {
                    self.set_backlight(f(1));
                }
            }
            "hush" => Self::hush(h),
            "rescan" | "rescanDdc" => self.rescan(h),
            // Settings -> Displays' DDC slider: [output, value]
            "setDdc" => self.set_by_you(h, &str_arg(&a, 0), f(1)),
            _ => {}
        }
        self.publish(h);
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, _args: &[String]) -> Option<String> {
        match func {
            "rescan" => {
                self.rescan(h);
                None
            }
            "dim" | "undim" => {
                if func == "dim" { self.idle_dim(h) } else { self.idle_undim(h) }
                self.publish(h);
                None
            }
            "status" => {
                let (present, bl) = Self::backlight(h);
                let t = self.target();
                Some(json!({"target": t.map(|d| json!({"output": d.output, "bus": d.bus, "model": d.model})), "value": t.map(|d| self.values.get(&d.output).copied().unwrap_or(0.5)).unwrap_or(bl),
                            "backlight": present, "ddc": self.ddc.iter().map(|d| json!({"output": d.output, "bus": d.bus, "model": d.model})).collect::<Vec<_>>(),
                            "problem": self.problem, "installed": self.installed}).to_string())
            }
            _ => None,
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::StartScan => self.rescan(h),
            M::CheckBack => {
                for o in self.idle.restoring() {
                    if self.ddc.iter().any(|d| d.output == o) {
                        self.read_ddc(h, &o);
                    } else {
                        self.idle.read(&o, None);
                    }
                }
                // (a read that never comes back answers empty after its limit)
                self.check_back(h);
            }
            M::Detected(t) => {
                self.detecting = false;
                self.scanned = true;
                // (no output at all, a detect that timed out or failed to run: the
                // displays found before stay, until the next display change scans)
                if !(t.trim().is_empty() && !self.ddc.is_empty()) {
                    let (problem, found) = parse_detect(&t);
                    self.problem = problem;
                    self.ddc = found;
                }
                if self.detect_again {
                    self.detect_again = false;
                    self.rescan(h);
                }
                for o in self.ddc.iter().map(|d| d.output.clone()).collect::<Vec<_>>() {
                    self.read_ddc(h, &o);
                }
                // (dimmed when the shell last ended: put back; but not while
                // you're still away and this shell dimmed them)
                if !self.dimmed_here {
                    self.idle_undim(h);
                }
            }
            M::Read(output, t) => {
                let read = parse_vcp(&t);
                let had = self.idle.text();
                if let Some(v) = self.idle.read(&output, read.map(|(c, m)| c as f64 / m as f64)) {
                    self.pending.insert(output.clone(), v);
                }
                if self.idle.text() != had {
                    self.keep_note();
                }
                if let Some((cur, max)) = read {
                    self.max.insert(output.clone(), max);
                    // (don't undo a change made while this read was running)
                    if !self.pending.contains_key(&output) {
                        self.values.insert(output, cur as f64 / max as f64);
                    }
                }
                self.op_busy = false;
                self.flush_ddc(h);
                self.next_read(h);
            }
            M::Written => {
                self.op_busy = false;
                self.flush_ddc(h);
            }
        }
        self.publish(h);
    }
    fn quit(&mut self, _h: &mut Host) {
        self.scan.stop();
        self.check.stop();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_monitor_dimmed_while_away_gets_its_level_back() {
        use super::IdleDim;
        let v = |l: &[(&str, f64)]| l.iter().map(|(o, v)| (o.to_string(), *v)).collect::<std::collections::BTreeMap<_, _>>();
        let mut d = IdleDim::default();
        // only what is brighter than a tenth
        assert_eq!(d.dim(&v(&[("DP-1", 0.8), ("DP-2", 0.05)])), vec![("DP-1".to_string(), 0.1)]);
        // dimmed again before you're back: still the first level
        d.dim(&v(&[("DP-1", 0.5)]));
        assert_eq!(d.level("DP-1"), Some(0.8));
        // the shell ends and starts again: the file knows
        let mut d = IdleDim::load(&d.text());
        assert_eq!(d.undim(), vec![("DP-1".to_string(), 0.8)]);
        // the first write missed (it was waking): written again, then done
        assert_eq!(d.read("DP-1", None), Some(0.8));
        assert_eq!(d.read("DP-1", Some(0.1)), Some(0.8));
        assert_eq!(d.read("DP-1", Some(0.8)), None);
        assert!(d.text().is_empty() && d.restoring().is_empty());
        // one that never answers isn't asked for ever, and is still remembered
        d.dim(&v(&[("DP-1", 0.8)]));
        d.undim();
        assert!((0..20).filter(|_| d.read("DP-1", None).is_some()).count() < 6);
        assert!(d.restoring().is_empty() && !d.text().is_empty());
        // set by you meanwhile: yours stays
        assert!(d.touched("DP-1") && d.undim().is_empty());
    }

    #[test]
    fn a_key_steps_the_level_and_never_goes_past_its_ends() {
        assert_eq!(step_level(0.5, 0.05, 0.01), 0.55);
        assert_eq!(step_level(0.98, 0.05, 0.01), 1.0);
        // (the backlight never fully dark; a monitor through DDC may go to 0)
        assert_eq!(step_level(0.03, -0.05, 0.01), 0.01);
        assert_eq!(step_level(0.03, -0.05, 0.0), 0.0);
        assert_eq!(step_level(0.1 + 0.2, 0.05, 0.0), 0.35);
    }

    use super::*;

    #[test]
    fn detects_displays_and_problems() {
        assert_eq!(parse_detect("PROBLEM module\n"), ("module".into(), vec![]));
        assert_eq!(parse_detect("PROBLEM access").0, "access");
        let t = "Display 1\n   I2C bus:  /dev/i2c-12\n   DRM_connector:  card1-DP-1\n   Monitor:  BNQ:BenQ GW2786TC:12345\n\nInvalid display\n   I2C bus:  /dev/i2c-3\n\nDisplay 2\n   I2C bus:  /dev/i2c-5\n   DRM connector:  card1-HDMI-A-1\n   Monitor:  :\n";
        let (p, d) = parse_detect(t);
        assert_eq!(p, "");
        assert_eq!(d, vec![Ddc { output: "DP-1".into(), bus: 12, model: "BenQ GW2786TC".into() }, Ddc { output: "HDMI-A-1".into(), bus: 5, model: "HDMI-A-1".into() }]);
        assert_eq!(parse_detect("ddcutil requires module i2c-dev\n").0, "module");
        // no display bus: the module missing, or there and nothing to talk to
        let d = std::env::temp_dir().join(format!("tessera-ddc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("dev")).unwrap();
        let ask = || {
            let o = std::process::Command::new("sh").args(["-c", DETECT]).env("TESSERA_DEV", d.join("dev")).env("TESSERA_SYSFS", d.join("sys")).output().unwrap();
            parse_detect(&String::from_utf8_lossy(&o.stdout)).0
        };
        assert_eq!(ask(), "module");
        std::fs::create_dir_all(d.join("sys/class/i2c-dev")).unwrap();
        assert_eq!(ask(), "none");
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(parse_detect("open: Permission denied\n").0, "access");
    }

    #[test]
    fn reads_vcp() {
        assert_eq!(parse_vcp("VCP 10 C 50 100\n"), Some((50, 100)));
        assert_eq!(parse_vcp("VCP 10 C 5 0"), None);
        assert_eq!(parse_vcp("nothing"), None);
    }
}
