//! Shortcuts automations, the engine (standalone only): the rules are
//! tessera_core::automations (the file, its schema, matching, the loop
//! guard); this watches what the shell already reads and runs them.
//!
//! What it watches, all readings the core services already have (no polling
//! of its own): the displays and windows (clients::Windows), Wi-Fi and the
//! battery (status), Bluetooth (bluez), the clock (the host's shared
//! second), and the session's first start (login). Readings are debounced:
//! a change is looked at once it has held still for 1.5 s (5 s at most), so
//! a display that flickers or a network that drops for a moment is one
//! event or none. The first reading is only the baseline: what's already
//! connected at start is never "connected".
//!
//! It never loops: core's Guard lets go of a rule's own trigger for 20 s
//! after it ran, holds a rule that started on its own six times in ten
//! minutes, and pauses every automatic rule for five minutes after twenty
//! runs in a minute. Each run (and each hold) is written to Health
//! (`{"ev":"automation",…}`) and its last run is shown in Settings →
//! Automations (the "automations" feed; kept in automations-runs.json in
//! the state folder).
//!
//! Calls: `automations.run [id, how]` (Run now, Search: how "search"),
//! `automations.reload` (Settings saved the file). IPC: `automations run
//! <id or name>`, `automations list`, `automations hotkey <id>` (a rule's
//! hotkey: the global shortcut `tessera:automation-<id>`, bound through
//! keybinds.json's custom shortcuts by host-system's Keymap,
//! `keymap.setAutomations`).

use crate::common::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Instant, SystemTime};
use tessera_core::automations::{self as auto, Action, Book, Event, Facts, Rule, Trigger, Verdict};
use tessera_core::host::{Host, Service};
use tessera_core::services::{apps::Apps, bluez::Bluetooth, clients::Windows, status};

/// A change is looked at once it held still this long…
const SETTLE_MS: u128 = 1500;
/// …or this long after it began, whatever else is changing
const SETTLE_MAX_MS: u128 = 5000;
/// An app opened "on space n" is put there when its window comes within this
const PLACE_MS: u128 = 30_000;
/// The login trigger waits this many seconds for the readings to arrive
const LOGIN_AFTER_S: u64 = 6;

/// A window still to come for "open … on space n"
struct Place {
    app: String,
    space: u32,
    since: Instant,
    known: HashSet<String>,
}

#[derive(Default)]
pub struct Automations {
    book: Book,
    mtime: Option<SystemTime>,
    guard: auto::Guard,
    // the last settled readings (None: not read yet, the baseline)
    displays: Option<BTreeMap<String, String>>,
    ssid: Option<String>,
    plugged: Option<bool>,
    percent: Option<f64>,
    bt: Option<BTreeSet<String>>,
    apps: Option<BTreeMap<String, (String, String)>>,
    /// a reading changed: (first, last) change
    dirty: Option<(Instant, Instant)>,
    minute: Option<u32>,
    login_at: Option<u64>,
    /// the last run of each rule, for Settings: {at, ok, text, how}
    runs: BTreeMap<String, Value>,
    /// commands waiting for you to allow them: (rule id, command)
    pending: Vec<(String, String)>,
    placing: Vec<Place>,
    /// the hotkey names registered with Hyprland, and the list Keymap has
    registered: HashSet<String>,
    keys_sent: Option<Value>,
    feed_sent: String,
    /// "paused" said once per pause
    told_paused: bool,
}

fn runs_path() -> std::path::PathBuf {
    tessera_core::util::state_dir().join("automations-runs.json")
}

/// The local time now: (minutes after midnight, weekday 0 = Sunday)
fn local_now() -> (u32, u8) {
    let t = tessera_core::util::strftime("%H %M %w", now_ms() / 1000);
    let p: Vec<u32> = t.split(' ').filter_map(|x| x.parse().ok()).collect();
    match p[..] {
        [h, m, w] => (h * 60 + m, w as u8),
        _ => (0, 0),
    }
}

/// An app's desktop id for a window class (its class when it has none)
fn app_of(apps: Option<&Apps>, class: &str) -> (String, String) {
    match apps.and_then(|a| a.entry_for(class)) {
        Some(e) => (e.id.clone(), e.name.clone()),
        None => (class.to_string(), class.to_string()),
    }
}

/// The app a rule names: a desktop id, a name, or the end of an id ("code")
fn find_app<'a>(apps: &'a Apps, wanted: &str) -> Option<&'a tessera_core::services::apps::Entry> {
    let w = wanted.trim();
    if let Some(e) = apps.by_id(w) {
        return Some(e);
    }
    let l = w.to_lowercase();
    apps.entries.iter().filter(|e| !e.no_display).find(|e| auto::app_matches(&l, &e.id, &e.wm_class, &e.name)).or_else(|| apps.entries.iter().find(|e| e.name.to_lowercase() == l))
}

/// The windows of an app a rule names
fn windows_of(h: &Host, wanted: &str) -> Vec<String> {
    let apps = h.st.shell.get::<Apps>();
    let Some(w) = h.st.shell.get::<Windows>() else { return vec![] };
    w.clients
        .iter()
        .filter(|c| c.mapped && !c.aside())
        .filter(|c| {
            let (id, name) = app_of(apps, &c.class);
            auto::app_matches(wanted, &id, &c.class, &name) || apps.and_then(|a| find_app(a, wanted)).is_some_and(|e| e.id == id)
        })
        .map(|c| c.address.clone())
        .collect()
}

impl Automations {
    fn reload(&mut self, h: &mut Host) {
        let p = auto::path();
        self.mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        self.book = auto::load_from(&p);
        if !self.book.errors.is_empty() {
            eprintln!("tessera-ui: automations: {}", self.book.errors.join(" "));
        }
        // (allowed since: no longer waiting; a rule that's gone: forgotten)
        let (rules, approved) = (&self.book.rules, &self.book.approved);
        self.pending.retain(|(id, c)| !approved.contains(c) && rules.iter().any(|r| &r.id == id));
        self.runs.retain(|id, _| rules.iter().any(|r| &r.id == id));
        self.sync_keys(h);
        self.feed(h);
    }

    /// The manual rules' hotkeys: registered as global shortcuts, and bound
    /// in keybinds.json (host-system's Keymap)
    fn sync_keys(&mut self, h: &mut Host) {
        let keys = if tessera_core::settings::automations_on(h.cfg()) { auto::hotkeys(&self.book.rules) } else { vec![] };
        let fresh: Vec<String> = keys.iter().map(|(id, _, _)| format!("automation-{id}")).filter(|n| !self.registered.contains(n)).collect();
        if !fresh.is_empty() {
            self.registered.extend(fresh.iter().cloned());
            tessera_core::global_shortcuts::register("tessera", fresh, |name, pressed| {
                if pressed {
                    if let Some(id) = name.strip_prefix("automation-") {
                        tessera_core::host::route_ipc(&["automations".into(), "hotkey".into(), id.into()], None);
                    }
                }
            });
        }
        let list = json!(keys.iter().map(|(id, k, name)| json!({"id": format!("automation-{id}"), "keys": k, "label": format!("Automation: {name}")})).collect::<Vec<_>>());
        if self.keys_sent.as_ref() != Some(&list) {
            self.keys_sent = Some(list.clone());
            h.ask("keymap.setAutomations", json!([list]));
        }
    }

    fn feed(&mut self, h: &mut Host) {
        let pending: Vec<Value> = self.pending.iter().map(|(id, c)| json!({"id": id, "command": c})).collect();
        let f = json!({"runs": self.runs, "pending": pending, "paused": self.guard.paused(now_ms()), "errors": self.book.errors, "engine": true});
        let text = f.to_string();
        if text != self.feed_sent {
            self.feed_sent = text;
            h.ask("settings.feed", json!(["automations", f]));
        }
    }

    fn save_runs(&self) {
        let text = Value::Object(self.runs.clone().into_iter().collect()).to_string();
        tessera_core::work::spawn(move || {
            let p = runs_path();
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = tessera_core::util::write_atomic(&p, text.as_bytes());
        });
    }

    fn facts(&self, h: &Host) -> Facts {
        let b = h.st.shell.get::<status::Battery>();
        Facts {
            at: local_now().0,
            on_battery: b.is_some_and(|b| b.present && !b.plugged),
            displays: h.st.shell.get::<Windows>().map_or(1, |w| w.monitors.len() as u32),
            focus: h.state("focus.on").as_bool().unwrap_or(false),
        }
    }

    // ── What changed ──

    fn readings(h: &Host) -> (Option<BTreeMap<String, String>>, Option<String>, Option<(bool, f64)>, Option<BTreeSet<String>>, Option<BTreeMap<String, (String, String)>>) {
        let w = h.st.shell.get::<Windows>();
        let apps = h.st.shell.get::<Apps>();
        let displays = w.filter(|w| !w.monitors.is_empty()).map(|w| w.monitors.iter().map(|m| (m.name.clone(), m.description.clone())).collect());
        let ssid = h.st.shell.get::<status::Wifi>().map(|x| x.ssid.clone());
        let power = h.st.shell.get::<status::Battery>().filter(|b| b.present).map(|b| (b.plugged, b.percent));
        let bt = h.st.shell.get::<Bluetooth>().map(|b| b.devices.iter().filter(|d| d.connected).map(|d| d.address.clone()).collect());
        // (apps: once the app list has loaded, so a class isn't taken for an app id and then changed)
        let open = w.filter(|_| apps.is_some()).map(|w| {
            let mut m = BTreeMap::new();
            for c in w.clients.iter().filter(|c| c.mapped && !c.class.is_empty() && !tessera_core::wm::own_window(&c.class)) {
                let (id, name) = app_of(apps, &c.class);
                m.entry(id).or_insert((c.class.clone(), name));
            }
            m
        });
        (displays, ssid, power, bt, open)
    }

    /// The settled readings against the last: the events between them
    fn diff(&mut self, h: &Host) -> Vec<Event> {
        let (displays, ssid, power, bt, open) = Self::readings(h);
        let mut out = Vec::new();
        if let Some(now) = displays {
            if let Some(old) = &self.displays {
                for (n, d) in &now {
                    if !old.contains_key(n) {
                        out.push(Event::Display { connected: true, name: n.clone(), description: d.clone() });
                    }
                }
                for (n, d) in old {
                    if !now.contains_key(n) {
                        out.push(Event::Display { connected: false, name: n.clone(), description: d.clone() });
                    }
                }
            }
            self.displays = Some(now);
        }
        if let Some(now) = ssid {
            if let Some(old) = &self.ssid {
                if *old != now {
                    if !old.is_empty() {
                        out.push(Event::Wifi { joined: false, ssid: old.clone() });
                    }
                    if !now.is_empty() {
                        out.push(Event::Wifi { joined: true, ssid: now.clone() });
                    }
                }
            }
            self.ssid = Some(now);
        }
        if let Some((plugged, pct)) = power {
            if self.plugged.is_some_and(|p| p != plugged) {
                out.push(Event::Power { plugged });
            }
            if let Some(from) = self.percent {
                if pct < from && !plugged {
                    out.push(Event::Battery { from, to: pct });
                }
            }
            self.plugged = Some(plugged);
            self.percent = Some(pct);
        }
        if let Some(now) = bt {
            if let Some(old) = &self.bt {
                let devs = h.st.shell.get::<Bluetooth>();
                for a in now.difference(old) {
                    let d = devs.and_then(|b| b.devices.iter().find(|d| &d.address == a));
                    out.push(Event::Bluetooth { name: d.map(|d| d.name.clone()).unwrap_or_default(), address: a.clone(), icon: d.map(|d| d.icon.clone()).unwrap_or_default() });
                }
            }
            self.bt = Some(now);
        }
        if let Some(now) = open {
            if let Some(old) = &self.apps {
                for (id, (class, name)) in &now {
                    if !old.contains_key(id) {
                        out.push(Event::App { opened: true, id: id.clone(), class: class.clone(), name: name.clone() });
                    }
                }
                for (id, (class, name)) in old {
                    if !now.contains_key(id) {
                        out.push(Event::App { opened: false, id: id.clone(), class: class.clone(), name: name.clone() });
                    }
                }
            }
            self.apps = Some(now);
        }
        out
    }

    fn fire(&mut self, h: &mut Host, e: &Event) {
        if !tessera_core::settings::automations_on(h.cfg()) || self.book.broken {
            return;
        }
        let f = self.facts(h);
        let due: Vec<Rule> = auto::due(&self.book.rules, e, &f).into_iter().cloned().collect();
        for r in due {
            self.run(h, &r, "auto");
        }
    }

    // ── Running a rule ──

    /// `how`: "auto" (its trigger), "now" (Settings' Run now: no
    /// conditions), "search" or "hotkey" (a person asked: conditions hold)
    fn run(&mut self, h: &mut Host, r: &Rule, how: &str) {
        let now = now_ms();
        let by_hand = how != "auto";
        match self.guard.check(&r.id, now, by_hand) {
            Verdict::Run => {}
            Verdict::Quiet => return,
            Verdict::Paused => return self.feed(h),
            Verdict::TooOften => {
                // (said once: the hold, until it may run again)
                if self.runs.get(&r.id).and_then(|v| v["held"].as_bool()) != Some(true) {
                    tessera_core::health::event("automation", json!({"rule": r.name, "ok": false, "why": "held: it started on its own too often"}));
                    self.record(h, r, false, "Held: it started on its own too often. It can run again in a few minutes.", how, true);
                }
                return;
            }
            Verdict::Burst => {
                tessera_core::health::event("automation", json!({"rule": r.name, "ok": false, "why": "paused: too many runs in a minute"}));
                if !self.told_paused {
                    self.told_paused = true;
                    tessera_core::util::notify("Automations", "preferences-system", "normal", "Automations paused for 5 minutes", "They ran too many times in a minute. Check your rules in Settings → Automations.");
                }
                return self.feed(h);
            }
        }
        self.told_paused = false;
        if how == "search" || how == "hotkey" {
            let f = self.facts(h);
            if let Some(c) = r.conditions.iter().find(|c| !auto::holds(c, &f)) {
                let why = format!("Didn't run: only when {}", auto::condition_text(c, true));
                self.record(h, r, false, &why, how, false);
                h.ask("island.post", json!([{"kind": "custom", "icon": "lightning", "title": format!("{} didn't run", r.name), "subtitle": format!("Only when {}", auto::condition_text(c, tessera_core::locale::clock24(h.cfg()))), "color": "orange"}, 3000]));
                return;
            }
        }
        self.guard.ran(&r.id, now);
        let mut problems: Vec<String> = Vec::new();
        // (a new look restarts the shell: it goes last)
        let mut acts: Vec<&Action> = r.actions.iter().collect();
        acts.sort_by_key(|a| matches!(a, Action::Look { .. }));
        for a in acts {
            if let Err(why) = self.act(h, r, a) {
                problems.push(why);
            }
        }
        let ok = problems.is_empty();
        let text = if ok { "Ran".to_string() } else { format!("Ran, but {}", problems.join("; ")) };
        tessera_core::health::event("automation", json!({"rule": r.name, "how": how, "ok": ok, "why": problems.join("; ")}));
        self.record(h, r, ok, &text, how, false);
        if by_hand && how != "now" {
            h.ask("island.post", json!([{"kind": "custom", "icon": "lightning", "title": r.name, "subtitle": if ok { "Done".to_string() } else { problems[0].clone() }, "color": if ok { "blue" } else { "orange" }}, 2500]));
        }
    }

    fn record(&mut self, h: &mut Host, r: &Rule, ok: bool, text: &str, how: &str, held: bool) {
        self.runs.insert(r.id.clone(), json!({"at": now_ms(), "ok": ok, "text": text, "how": how, "held": held}));
        self.save_runs();
        self.feed(h);
    }

    fn act(&mut self, h: &mut Host, r: &Rule, a: &Action) -> Result<(), String> {
        let pct = |p: &u8| json!([*p as f64 / 100.0]);
        match a {
            Action::Open { app, space } => {
                let entry = h.st.shell.get::<Apps>().and_then(|x| find_app(x, app)).map(|e| e.id.clone());
                let Some(id) = entry else { return Err(format!("there's no app called {app}")) };
                let wins = windows_of(h, app);
                if *space > 0 {
                    for w in &wins {
                        h.ask("spaces.sendWindowTo", json!([w, space]));
                    }
                    self.placing.retain(|p| p.app != id);
                    self.placing.push(Place { app: id.clone(), space: *space, since: Instant::now(), known: wins.iter().cloned().collect() });
                }
                if wins.is_empty() || *space == 0 {
                    // (its usual place isn't followed: nobody may be here)
                    if wins.is_empty() {
                        tessera_core::services::apps::unattended(&id);
                    }
                    h.ask("apps.launch", json!([id]));
                }
            }
            Action::Move { app, space } => {
                let wins = windows_of(h, app);
                if wins.is_empty() {
                    return Err(format!("{app} isn't open"));
                }
                for w in wins {
                    h.ask("spaces.sendWindowTo", json!([w, space]));
                }
            }
            Action::Volume { percent } => h.ask("audio.setVolume", pct(percent)),
            Action::Brightness { percent } => h.ask("brightness.set", pct(percent)),
            Action::Focus { mode, on, .. } => {
                // (a mode Focus doesn't have, deleted since the rule was made: said, not passed over)
                let modes = h.state("focus.modes");
                if !mode.is_empty() && modes.as_array().is_some_and(|m| !m.is_empty() && !m.iter().any(|x| x["id"] == mode.as_str())) {
                    return Err(format!("there's no Focus mode {}", tessera_core::automations::focus_name(mode, "")));
                }
                if *on {
                    h.ask("focus.activate", json!([mode, 0, false]));
                } else if mode.is_empty() || h.state("focus.active").as_str() == Some(mode.as_str()) {
                    // (off: that mode, only if it's the one on; no mode: whichever is)
                    h.ask("focus.deactivate", json!([]));
                }
            }
            Action::Look { look } => {
                if cfg_str(h.cfg(), "appearance.look", "glass") != look {
                    h.ask("settings", json!(["act", "look", "switchLook", look]));
                }
            }
            Action::Appearance { mode } => {
                set_config("appearance.mode", json!(mode));
            }
            Action::Wallpaper { path } => {
                if !tessera_core::away::is_file(std::path::Path::new(path), true) {
                    return Err(format!("the wallpaper {path} isn't there"));
                }
                h.ask("wallpaper.set", json!([path]));
            }
            Action::Wifi { on } => h.ask("network.wifi", json!([on])),
            Action::Bluetooth { on } => tessera_core::services::radio::toggle(tessera_core::services::radio::Radio::Bluetooth, *on),
            Action::Power { mode } => h.ask("power.setMode", json!([mode])),
            Action::Url { url } => {
                let u = url.clone();
                std::thread::spawn(move || {
                    tessera_core::weblink::quicklook(&u);
                });
            }
            Action::Notify { title, body } => tessera_core::util::notify("Automations", "preferences-system", "normal", title, body),
            Action::Ipc { target, func, args } => {
                // (checked again here: the file may have been edited by hand)
                auto::ipc_allowed(target, func, args)?;
                let mut v = vec![target.clone(), func.clone()];
                v.extend(args.iter().cloned());
                tessera_core::host::route_ipc(&v, None);
            }
            Action::Command { command } => {
                if !tessera_core::settings::automation_commands(h.cfg()) {
                    return Err("shell commands are off (Settings → Automations)".into());
                }
                if !self.book.approved.iter().any(|c| c == command) {
                    if !self.pending.iter().any(|(id, c)| id == &r.id && c == command) {
                        self.pending.push((r.id.clone(), command.clone()));
                        tessera_core::util::notify("Automations", "dialog-warning", "normal", &format!("“{}” wants to run a command", r.name), "Allow it in Settings → Automations. It doesn't run until you do.");
                    }
                    return Err("its command is waiting for you to allow it".into());
                }
                launch_run(&["sh", "-c", command.as_str()], "automation");
            }
        }
        Ok(())
    }

    /// New windows of an app opened "on space n": put there
    fn place(&mut self, h: &mut Host) {
        if self.placing.is_empty() {
            return;
        }
        self.placing.retain(|p| p.since.elapsed().as_millis() < PLACE_MS);
        let mut moves = Vec::new();
        for p in self.placing.iter_mut() {
            for w in windows_of(h, &p.app) {
                if p.known.insert(w.clone()) {
                    moves.push((w, p.space));
                }
            }
        }
        for (w, n) in moves {
            h.ask("spaces.sendWindowTo", json!([w, n]));
        }
    }

    fn find(&self, key: &str) -> Option<Rule> {
        let k = key.trim().to_lowercase();
        self.book.rules.iter().find(|r| r.id == key.trim()).or_else(|| self.book.rules.iter().find(|r| r.name.to_lowercase() == k)).cloned()
    }

    fn run_key(&mut self, h: &mut Host, key: &str, how: &str) -> bool {
        match self.find(key) {
            Some(r) if r.enabled || how == "now" => {
                self.run(h, &r, how);
                true
            }
            _ => false,
        }
    }
}

impl Service for Automations {
    fn name(&self) -> &'static str {
        "Automations"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["automations"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["automations"]
    }
    fn start(&mut self, h: &mut Host) {
        for s in ["clients", "status", "bluez", "apps"] {
            h.st.shell.want(s);
        }
        if let Ok(t) = std::fs::read_to_string(runs_path()) {
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&t) {
                self.runs = m.into_iter().collect();
            }
        }
        self.reload(h);
        // Login: the first start of this session (a restarted shell isn't a
        // login). By the session's own mark, which carries Hyprland's instance:
        // a mark of its own in the runtime dir outlived the session when
        // something kept that dir, and the next login ran nothing (24 Dec)
        if crate::tour::first_start() {
            self.login_at = Some(LOGIN_AFTER_S);
        }
    }
    fn config_changed(&mut self, h: &mut Host) {
        self.sync_keys(h);
    }
    fn data(&mut self, h: &mut Host, what: std::any::TypeId) {
        use std::any::TypeId;
        if what == TypeId::of::<Windows>() {
            self.place(h);
        }
        if [TypeId::of::<Windows>(), TypeId::of::<status::Wifi>(), TypeId::of::<status::Battery>(), TypeId::of::<Bluetooth>(), TypeId::of::<Apps>()].contains(&what) {
            let now = Instant::now();
            self.dirty = Some(self.dirty.map_or((now, now), |(first, _)| (first, now)));
        }
    }
    fn every_second(&mut self, h: &mut Host, n: u64) {
        // the file, every 2 s (Settings also says when it saved)
        if n % 2 == 0 {
            let m = std::fs::metadata(auto::path()).and_then(|m| m.modified()).ok();
            if m != self.mtime {
                self.reload(h);
            }
        }
        // the readings, once they have held still
        if let Some((first, last)) = self.dirty {
            if last.elapsed().as_millis() >= SETTLE_MS || first.elapsed().as_millis() >= SETTLE_MAX_MS {
                self.dirty = None;
                for e in self.diff(h) {
                    self.fire(h, &e);
                }
            }
        }
        // a new minute
        let (at, weekday) = local_now();
        if self.minute != Some(at) {
            let first = self.minute.is_none();
            self.minute = Some(at);
            if !first {
                self.fire(h, &Event::Time { at, weekday });
            }
        }
        if self.login_at.is_some_and(|s| n >= s) {
            self.login_at = None;
            self.fire(h, &Event::Login);
        }
        if n % 30 == 0 {
            // (the pause ends on its own: Settings says so)
            self.feed(h);
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call {
            "automations.run" => {
                let how = match args[1].as_str() {
                    Some("search") => "search",
                    _ => "now",
                };
                self.run_key(h, args[0].as_str().unwrap_or(""), how);
            }
            "automations.reload" => self.reload(h),
            other => eprintln!("tessera-ui: host: no {other}"),
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        match func {
            "run" => Some(if self.run_key(h, &args.join(" "), "now") { "ran\n".into() } else { "no such rule\n".into() }),
            "hotkey" => {
                // (only a rule that still has that hotkey)
                let r = self.find(args.first().map_or("", String::as_str)).filter(|r| r.enabled && matches!(&r.trigger, Trigger::Manual { keys, .. } if !keys.is_empty()));
                if let (Some(r), true) = (r, tessera_core::settings::automations_on(h.cfg())) {
                    self.run(h, &r, "hotkey");
                }
                None
            }
            "list" => Some(self.book.rules.iter().map(|r| format!("{}\t{}\t{}\t{}\n", r.id, if r.enabled { "on" } else { "off" }, r.name, auto::describe(r, true))).collect()),
            _ => {
                tessera_core::host::ipc_unknown();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_clock_reads_as_minutes() {
        let (at, wd) = local_now();
        assert!(at < 24 * 60);
        assert!(wd <= 6);
    }
}
