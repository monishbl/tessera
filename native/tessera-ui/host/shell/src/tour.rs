//! The first-time tour (tessera_core::tour): runs its steps, hears what the
//! shell does, celebrates, and keeps where it is in the settings (tour.*).
//!
//! What it says: the shell's state `tour` (tessera_core::tour::Tour::view,
//! plus `hole`, the focused window shown through the blur, `output`, the
//! screen the scene is on, `still` for Reduce motion, `cheerN` and `goalN`
//! that count celebrations and goals for the island's pop, and `name`, the
//! person's first name for the sidebar's hello). The welcome surface draws
//! the scene from it (the blur over the desktop, the window's hole, the
//! picture to circle, the shrinking end card); the menu bar's island is the
//! guide; Spotlight, Control Center, Circle to Search and the sidebar each
//! celebrate in place.
//!
//! What it hears, never a timer:
//!   a look switched        tour.look against appearance.look (a switch
//!                          restarts the shell: read again at the start)
//!   Search, the Overview, Control Center, Notification Center, the sidebar
//!                          opened: the state `open` (panels.rs)
//!   a calculation shown    tour.event [calculated]   (Spotlight)
//!   something changed in Control Center   tour.event [controlChanged]
//!   a circle drawn         tour.event [circled]      (Circle to Search)
//!   an app opened, a window moved to another space: the clients' list
//!
//! Calls: tour.start, tour.later (the welcome's Start using), tour.event
//! [goal], tour.act [stop | resume | later | finish | appearance | ended].
//! IPC (`tessera-ui ipc call tour …`): start, stop, resume, finish, state,
//! event <goal>; in the sandbox only, for pictures and tests: step <n>
//! (that task, on goal 0), goal <n>, reset.

use crate::common::*;
use crate::panels::focused;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::BTreeMap;
use tessera_core::host::{Host, Service};
use tessera_core::services::clients::Windows;
use tessera_core::tour::{Goal, Outcome, Stage, Task, Tour as Steps};

/// How long a celebration shows before the next task (the island's pop and
/// its words; not what completes a task)
const CHEER_MS: u64 = 2600;
/// After the start, before a paused tour is offered (the desktop up first)
const OFFER_MS: u64 = 2500;

/// How long the scene's blur waits for the island guide to be above it
/// before it gives up (the tour goes on without the blur: never a blur with
/// no way out, 29 Nov)
const GUIDE_WAIT_MS: u64 = 1500;

/// Whether the scene's blur shows: only while the guide is above it (the
/// menu bar said so, `tour.guide [true]`) when the tour guides, never once
/// the watchdog gave up; the end card is its own way out (it takes the keys)
pub fn blur_shown(scene: bool, guiding: bool, guide_up: bool, gave_up: bool) -> bool {
    scene && !gave_up && (!guiding || guide_up)
}

/// What Hyprland itself says (`hyprctl layers -j`): the menu bar (the
/// island) is on a higher layer than the scene's blur on `output`. The menu
/// bar asking for the overlay layer isn't enough: after a look switch's
/// restart Hyprland kept it on the top layer, under the blur (29 Nov, the
/// user trapped); only this is trusted
pub fn bar_above(layers: &Value, output: &str) -> bool {
    let levels = &layers[output]["levels"];
    let level_of = |ns: &str| -> Option<u32> {
        levels.as_object()?.iter().find(|(_, list)| list.as_array().is_some_and(|l| l.iter().any(|x| x["namespace"] == ns))).and_then(|(lv, _)| lv.parse().ok())
    };
    match level_of("tessera:bar") {
        // (the blur is on the top layer, 2: only the overlay, 3, is above it)
        Some(bar) => bar >= 3 && level_of("tessera:welcome").map_or(true, |w| bar > w),
        None => false,
    }
}

enum Tick {
    /// the watchdog: the guide should be above the blur by now
    GuideWatch(u64),
    /// Hyprland's word on where the menu bar is (generation, it's above)
    Checked(u64, bool),
    Advance(u64),
    Offer,
    /// the finale card's button (notify-send --wait printed its key)
    Finale(String),
}

#[derive(Default)]
pub struct Tour {
    steps: Steps,
    /// the last `open` seen (a panel opening is heard once)
    open_was: String,
    /// address -> its workspace id (an app opened, a window moved)
    windows: BTreeMap<String, i32>,
    windows_seen: bool,
    gen: u64,
    cheer_n: u64,
    goal_n: u64,
    saved: Option<tessera_core::tour::Saved>,
    /// the screen the scene is on (the focused one when it began)
    output: String,
    name: String,
    /// the celebration note is in Notification Center (removed at the end)
    cheer_note: bool,
    /// waiting for the desktop (offer at the start)
    offer_pending: bool,
    /// the shortcuts as bound now: keymap.json's defaults, your keybinds.json
    /// (read as each task begins, as Settings → Keyboard and the cheatsheet read them)
    keymap: Value,
    keybinds: Value,
    /// the island guide is on the overlay layer, above the blur (the menu bar says)
    guide_up: bool,
    /// the watchdog gave up on the blur for this run of the tour
    gave_up: bool,
    watch_gen: u64,
    watching: bool,
    /// Hyprland says the menu bar is above the blur (bar_above)
    verified: bool,
    check_gen: u64,
    /// the blur as last said (for the log)
    blur_was: bool,
}

/// The default shortcuts (hypr/tessera/keymap.json) and yours (keybinds.json)
fn read_keys() -> (Value, Value) {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
    (read(tessera_core::env::root().join("hypr/tessera/keymap.json")), read(config_dir().join("keybinds.json")))
}

/// The person's first name (the passwd entry's full name), "" none
fn first_name() -> String {
    let user = std::env::var("USER").unwrap_or_default();
    let Ok(out) = std::process::Command::new("getent").args(["passwd", &user]).output() else { return String::new() };
    name_of(&String::from_utf8_lossy(&out.stdout))
}

/// The first word of a passwd line's full name ("Ada Lovelace,,," -> "Ada")
pub fn name_of(passwd: &str) -> String {
    passwd.split(':').nth(4).and_then(|g| g.split(',').next()).and_then(|n| n.split_whitespace().next()).unwrap_or("").to_string()
}

/// The focused window as the blur's hole on `output` (x, y, w, h in the
/// screen's points), when it's on the screen's space now
pub fn hole(w: &Windows, output: &str) -> Option<[i32; 4]> {
    let m = w.monitors.iter().find(|m| m.name == output)?;
    let c = w.clients.iter().find(|c| c.address == w.active && c.mapped && !c.hidden)?;
    if c.monitor != m.id || c.workspace.id != m.active.id {
        return None;
    }
    let (x, y) = (c.at.0 - m.x, c.at.1 - m.y);
    (c.size.0 > 0 && c.size.1 > 0).then_some([x, y, c.size.0, c.size.1])
}

/// What changed in the clients' list: a new window, a window that moved to
/// another (ordinary) space
pub fn window_goals(was: &BTreeMap<String, i32>, now: &BTreeMap<String, i32>) -> Vec<Goal> {
    let mut out = Vec::new();
    if now.keys().any(|a| !was.contains_key(a)) {
        out.push(Goal::AppOpened);
    }
    if now.iter().any(|(a, ws)| was.get(a).is_some_and(|old| old != ws && *ws > 0 && *old > 0)) {
        out.push(Goal::MovedToSpace);
    }
    out
}

/// A note of the tour's in Notification Center (a live entry: its key
/// again changes it, `resolved: remove` takes it away). Quiet: no sound
fn note(key: &str, title: &str, body: &str, actions: &[(&str, &str)], resolved: &str, then: Option<Box<dyn Fn(String) + Send>>) {
    let mut a: Vec<String> = vec![
        "-a".into(), "Tessera".into(), "-u".into(), "low".into(), "-i".into(), "tessera".into(),
        "-h".into(), format!("string:x-tessera-key:{key}"), "-h".into(), "boolean:suppress-sound:true".into(),
    ];
    if !resolved.is_empty() {
        a.push("-h".into());
        a.push(format!("string:x-tessera-resolved:{resolved}"));
    }
    for (k, label) in actions {
        a.push("-A".into());
        a.push(format!("{k}={label}"));
    }
    if then.is_some() {
        a.push("--wait".into());
    }
    a.push("--".into());
    a.push(title.into());
    a.push(body.into());
    std::thread::spawn(move || {
        let Ok(out) = std::process::Command::new("notify-send").args(&a).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output() else { return };
        if let Some(f) = then {
            let k = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !k.is_empty() {
                f(k);
            }
        }
    });
}

impl Tour {
    fn look(h: &Host) -> String {
        cfg_str(h.cfg(), "appearance.look", "glass").to_string()
    }

    fn still(h: &Host) -> bool {
        cfg_bool(h.cfg(), "appearance.reduceMotion", false) || tessera_core::saver::on()
    }

    /// The state the scene and the guide draw, and the settings kept
    fn publish(&mut self, h: &mut Host) {
        let (km, kb) = (&self.keymap, &self.keybinds);
        let mut v = self.steps.view_with(&|id| tessera_core::tour::bound_keys(km, kb, id));
        if self.steps.scene() && self.output.is_empty() {
            let f = focused(h);
            self.output = if f.is_empty() { crate::panels::first_output(h) } else { f };
        }
        if !self.steps.scene() {
            self.output.clear();
            self.gave_up = false;
        }
        // The blur only while the guide is above it (or the end card shows):
        // the island is asked to come up first (`lift`), and once it says
        // it's there the blur follows; if it never does, the watchdog
        // turns the blur off and the tour goes on without it
        let up = self.guide_up && self.verified;
        let blur = blur_shown(self.steps.scene(), self.steps.guiding(), up, self.gave_up);
        if self.steps.guiding() && self.steps.scene() && !up && !self.gave_up {
            if !self.watching {
                self.watching = true;
                self.arm_watch(h);
            }
        } else {
            self.watching = false;
        }
        if blur != self.blur_was {
            let why = if blur {
                if self.steps.guiding() { "the guide is above it" } else { "the end card" }
            } else if !self.steps.scene() {
                "the tour is off"
            } else if self.gave_up {
                "the guide never came above it"
            } else {
                "waiting for the guide to come above it"
            };
            eprintln!("tessera-ui: tour: scene {} on {} ({why})", if blur { "up" } else { "down" }, if self.output.is_empty() { "-" } else { &self.output });
            self.blur_was = blur;
        }
        v["lift"] = json!(self.steps.guiding());
        v["scene"] = json!(blur);
        let hole = if v["window"].as_bool() == Some(true) { h.st.shell.get::<Windows>().and_then(|w| hole(w, &self.output)) } else { None };
        v["hole"] = hole.map_or(Value::Null, |r| json!(r));
        v["output"] = json!(self.output);
        v["still"] = json!(Self::still(h));
        v["cheerN"] = json!(self.cheer_n);
        v["goalN"] = json!(self.goal_n);
        v["name"] = json!(self.name);
        h.set_state("tour", v);
        let saved = self.steps.saved();
        if self.saved.as_ref() != Some(&saved) {
            if self.saved.as_ref().map(|s| s.state) != Some(saved.state) {
                set_config("tour.state", json!(saved.state));
            }
            if self.saved.as_ref().map(|s| s.step) != Some(saved.step) {
                set_config("tour.step", json!(saved.step));
            }
            if self.saved.as_ref().map(|s| s.done) != Some(saved.done) {
                set_config("tour.done", json!(saved.done));
            }
            self.saved = Some(saved);
        }
    }

    /// Ask Hyprland where the menu bar is (off the UI thread)
    fn check_bar(&mut self, h: &mut Host, after_ms: u64) {
        self.check_gen += 1;
        let (send, gen, output) = (h.sender("Tour"), self.check_gen, self.output.clone());
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(after_ms));
            let ok = tessera_core::services::hypr::request("j/layers").ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).is_some_and(|v| bar_above(&v, &output));
            send(Box::new(Tick::Checked(gen, ok)));
        });
    }

    /// The watchdog: the guide must be above the blur within GUIDE_WAIT_MS
    fn arm_watch(&mut self, h: &mut Host) {
        self.watch_gen += 1;
        let (send, gen) = (h.sender("Tour"), self.watch_gen);
        slint::Timer::single_shot(std::time::Duration::from_millis(GUIDE_WAIT_MS), move || send(Box::new(Tick::GuideWatch(gen))));
    }

    /// The way out from anywhere (Super+Esc, Esc three times on the blur,
    /// `ipc call tour escape`): the tour put away (offered again at the next
    /// login, at this task), the blur and its window gone at once
    fn escape(&mut self, h: &mut Host, why: &str) {
        eprintln!("tessera-ui: tour: escape ({why}): the tour stops and the scene goes");
        if self.steps.on() {
            let done = self.steps.done;
            let task = if self.steps.stage == Stage::Cheer { (self.steps.task + 1).min(tessera_core::tour::TASKS.len() - 1) } else { self.steps.task };
            self.steps = Steps { stage: Stage::Off, task, goal: 0, done, paused: !done };
        }
        self.gen += 1;
        h.tell("welcome", json!({"kill": true}));
        self.publish(h);
    }

    /// A task began: what it starts from
    fn began(&mut self, h: &mut Host) {
        (self.keymap, self.keybinds) = read_keys();
        if self.steps.stage == Stage::Task && self.steps.task_now() == Task::Looks {
            set_config("tour.look", json!(Self::look(h)));
        }
        // (an app opened or moved counts from now on)
        self.windows_seen = false;
    }

    fn heard(&mut self, h: &mut Host, g: Goal) {
        match self.steps.event(g) {
            Outcome::None => return,
            Outcome::Goal => self.goal_n += 1,
            Outcome::Cheer(task) => self.cheer(h, task),
        }
        // the notification center opened: a note of its own appears in it
        if g == Goal::NotificationsOpened && !self.cheer_note {
            self.cheer_note = true;
            note("tour.cheer", "You did it", "This is Notification Center. Everything new lands here, and you can clear it all at once.", &[], "", None);
        }
        self.publish(h);
    }

    /// A task done: the island's pop (cheerN), the chime, the edge light's
    /// burst (not with Reduce motion), then the next task
    fn cheer(&mut self, h: &mut Host, _task: Task) {
        self.cheer_n += 1;
        h.ask("sound.play", json!(["tourDone"]));
        if !Self::still(h) {
            h.tell("menubar", json!({"assistantRipple": {"screen": self.output, "ms": 420, "still": false}}));
        }
        self.gen += 1;
        let (send, gen) = (h.sender("Tour"), self.gen);
        slint::Timer::single_shot(std::time::Duration::from_millis(CHEER_MS), move || send(Box::new(Tick::Advance(gen))));
    }

    fn advance(&mut self, h: &mut Host) {
        self.steps.advance();
        if self.steps.stage == Stage::Finale {
            self.finale(h);
        }
        self.began(h);
        self.publish(h);
    }

    /// The last screen: a bigger burst, the finale chime, and a card in
    /// Notification Center of what was learned, with the way back to both
    fn finale(&mut self, h: &mut Host) {
        h.ask("sound.play", json!(["tourFinale"]));
        if !Self::still(h) {
            h.tell("menubar", json!({"assistantRipple": {"screen": self.output, "ms": 900, "still": false}}));
        }
        let send = h.sender("Tour");
        note(
            "tour.finale",
            "You know your way around",
            "You switched looks, searched, sent a window to another space, changed a setting in Control Center, circled to search and opened the sidebar.",
            &[("tour", "Take the tour again"), ("offers", "What Tessera offers")],
            "",
            Some(Box::new(move |k| send(Box::new(Tick::Finale(k))))),
        );
    }

    fn start(&mut self, h: &mut Host) {
        self.steps.start();
        self.output.clear();
        self.open_was = h.state("open").as_str().unwrap_or("").to_string();
        self.began(h);
        self.publish(h);
    }

    fn act(&mut self, h: &mut Host, what: &str) {
        match what {
            "stop" | "later" => self.steps.stop(),
            "resume" => {
                self.steps.resume();
                self.open_was = h.state("open").as_str().unwrap_or("").to_string();
                self.began(h);
                if self.steps.stage == Stage::Finale {
                    self.finale(h);
                }
            }
            "finish" => {
                self.steps.finish();
                if self.cheer_note {
                    self.cheer_note = false;
                    note("tour.cheer", "You did it", "", &[], "remove", None);
                }
            }
            // the Looks task's help: Settings → Appearance (shown through the blur)
            "appearance" => h.ask("panels.openSettings", json!(["appearance"])),
            // a task's way without its keys, when nothing is bound to them
            w if w.starts_with("open:") => {
                let out = self.output.clone();
                h.ask("panels.show", json!([&w[5..], out]));
            }
            // (the terminal you chose, with nothing run in it: open-app.sh terminal)
            "terminal" => launch_terminal(&[], false),
            // (the focused window to space 2, following it: as its shortcut does)
            "move2" => tessera_core::services::hypr::dispatch("hl.dsp.window.move({ workspace = 2, follow = true })"),
            "circle" => h.ask("screen.do", json!(["select", "circle"])),
            // the end card put away (its fade done): the scene goes
            "ended" => self.steps.ended(),
            "escape" => return self.escape(h, "asked"),
            _ => return,
        }
        self.publish(h);
    }

    /// The clients changed: an app opened, a window moved; the hole follows
    fn windows(&mut self, h: &mut Host) {
        let Some(w) = h.st.shell.get::<Windows>() else { return };
        let now: BTreeMap<String, i32> = w.clients.iter().filter(|c| c.mapped).map(|c| (c.address.clone(), c.workspace.id)).collect();
        let goals = if self.windows_seen { window_goals(&self.windows, &now) } else { Vec::new() };
        self.windows = now;
        self.windows_seen = true;
        for g in goals {
            self.heard(h, g);
        }
        if self.steps.on() {
            self.publish(h);
        }
    }
}

impl Service for Tour {
    fn name(&self) -> &'static str {
        "Tour"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["tour"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["tour"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("clients");
        self.name = first_name();
        let look = Self::look(h);
        self.steps = Tour::steps_at_start(h.cfg(), &look);
        self.saved = Some(self.steps.saved());
        match self.steps.stage {
            // (a restart mid-tour, a look switch: on at once)
            Stage::Task | Stage::Finale => {
                self.began(h);
                self.publish(h);
            }
            // the look switched (the shell restarted into it): that's done
            Stage::Cheer => {
                self.cheer_n += 1;
                self.publish(h);
                let (send, gen) = (h.sender("Tour"), self.gen);
                // (after the look's cover has gone: the chime and pop then)
                slint::Timer::single_shot(std::time::Duration::from_millis(1800), move || send(Box::new(Tick::Advance(gen))));
                h.ask("sound.play", json!(["tourDone"]));
            }
            // paused: offered again, once the desktop is up and unlocked
            Stage::Resume => {
                self.steps.stage = Stage::Off;
                self.offer_pending = true;
                let send = h.sender("Tour");
                slint::Timer::single_shot(std::time::Duration::from_millis(OFFER_MS), move || send(Box::new(Tick::Offer)));
            }
            _ => self.publish(h),
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let a = |i: usize| args.get(i).and_then(Value::as_str).unwrap_or("").to_string();
        match call {
            "tour.start" => self.start(h),
            "tour.later" => {
                self.steps.start_using();
                self.publish(h);
            }
            "tour.event" => {
                if let Some(g) = Goal::from_id(&a(0)) {
                    self.heard(h, g);
                }
            }
            "tour.act" => self.act(h, &a(0)),
            // the menu bar: the guide is above the blur now (or no longer)
            "tour.guide" => {
                let up = args.get(0).and_then(Value::as_bool).unwrap_or(false);
                if up != self.guide_up {
                    eprintln!("tessera-ui: tour: the menu bar says the guide is {} the blur{}", if up { "above" } else { "no longer above" }, if up { format!(" on {}", a(1)) } else { String::new() });
                    self.guide_up = up;
                    self.verified = false;
                    if up && self.output.is_empty() {
                        self.output = a(1);
                    }
                    if up {
                        // (then Hyprland is asked: only its word counts)
                        self.check_bar(h, 60);
                    }
                    self.publish(h);
                }
            }
            _ => {}
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        match func {
            "start" => self.start(h),
            "stop" | "resume" | "finish" | "later" | "ended" | "escape" => self.act(h, func),
            "event" => {
                if let Some(g) = Goal::from_id(&arg(0)) {
                    self.heard(h, g);
                } else {
                    return Some(format!("no goal {}\n", arg(0)));
                }
            }
            "state" => return Some(format!("{}\n", h.state("tour"))),
            // (sandbox only: a task or a goal straight away, for pictures and tests)
            "step" | "goal" | "reset" | "offer" if sandboxed() => {
                let n: usize = arg(0).parse().unwrap_or(0);
                match func {
                    "step" => {
                        self.steps = Steps { stage: Stage::Task, task: n.min(tessera_core::tour::TASKS.len() - 1), goal: 0, done: false, paused: false };
                        if self.steps.task_now() == Task::Finale {
                            self.steps.stage = Stage::Finale;
                        }
                        self.began(h);
                    }
                    "goal" => self.steps.goal = n,
                    "offer" => self.steps.stage = Stage::Resume,
                    _ => {
                        self.steps = Steps::default();
                        self.gen += 1;
                    }
                }
                self.publish(h);
            }
            _ => tessera_core::host::ipc_unknown(),
        }
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(t) = msg.downcast::<Tick>() else { return };
        match *t {
            Tick::Checked(gen, ok) => {
                if gen != self.check_gen || !self.guide_up {
                    return;
                }
                if ok != self.verified {
                    eprintln!("tessera-ui: tour: Hyprland says the menu bar is {} the blur", if ok { "above" } else { "not above" });
                    self.verified = ok;
                    self.publish(h);
                }
                // (not yet: again shortly, until the watchdog gives up; then
                // now and then, so a bar that drops under it takes the blur away)
                if !self.gave_up && self.steps.guiding() {
                    self.check_bar(h, if ok { 2000 } else { 250 });
                }
            }
            Tick::GuideWatch(gen) => {
                self.watching = false;
                if gen == self.watch_gen && self.steps.guiding() && !self.guide_up && !self.gave_up {
                    eprintln!("tessera-ui: tour: the guide isn't above the blur after {GUIDE_WAIT_MS} ms: the blur stays off, the tour goes on");
                    self.gave_up = true;
                    self.publish(h);
                }
            }
            Tick::Advance(gen) => {
                if gen == self.gen && self.steps.stage == Stage::Cheer {
                    self.advance(h);
                }
            }
            Tick::Offer => {
                if !self.offer_pending {
                    return;
                }
                // (locked, or the welcome is up: a little later)
                if h.state("locked").as_bool() == Some(true) || h.state("welcome.open").as_bool() == Some(true) {
                    let send = h.sender("Tour");
                    slint::Timer::single_shot(std::time::Duration::from_millis(5000), move || send(Box::new(Tick::Offer)));
                    return;
                }
                self.offer_pending = false;
                self.steps.stage = Stage::Resume;
                self.publish(h);
            }
            Tick::Finale(k) => match k.as_str() {
                "tour" => self.start(h),
                "offers" => h.ask("welcome.offers", json!([])),
                _ => {}
            },
        }
    }
    fn settled(&mut self, h: &mut Host) {
        // a panel opening (Search, the Overview, Control Center, Notification
        // Center, the sidebar): heard once, as it opens
        let open = h.state("open").as_str().unwrap_or("").to_string();
        if open != self.open_was {
            self.open_was = open.clone();
            if let Some(g) = Goal::of_panel(&open) {
                self.heard(h, g);
            }
        }
    }
    fn data(&mut self, h: &mut Host, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<Windows>() {
            self.windows(h);
        }
    }
    fn config_changed(&mut self, h: &mut Host) {
        // (the look switched without a restart, or Reduce motion changed)
        if self.steps.stage == Stage::Task && self.steps.task_now() == Task::Looks {
            let then = cfg_str(h.cfg(), "tour.look", "");
            if !then.is_empty() && then != Self::look(h) {
                self.heard(h, Goal::LookSwitched);
                return;
            }
        }
        if self.steps.on() {
            self.publish(h);
        }
    }
}

impl Tour {
    /// The steps at the shell's start: a paused tour is offered only at a
    /// login (the first start in this session), not after a restart such as
    /// a look switch, which carries a running tour straight on
    fn steps_at_start(cfg: &Value, look: &str) -> Steps {
        let s = Steps::from_settings(cfg, look);
        if s.stage == Stage::Resume && !first_start() {
            return Steps { stage: Stage::Off, ..s };
        }
        s
    }
}

/// The first start in this session (Sounds makes the mark just after: this
/// service starts before it)
fn first_start() -> bool {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_else(|_| "none".into());
    !runtime_dir().join(format!("tessera-session-started-{sig}")).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_core::services::clients::{Client, Monitor, WsRef};

    #[test]
    fn only_hyprlands_word_that_the_bar_is_above() {
        // (the user's trap: the bar asked for the overlay layer, stayed on the top one)
        let trapped = json!({"DP-1": {"levels": {"2": [{"namespace": "tessera:bar"}, {"namespace": "tessera:dock"}, {"namespace": "tessera:welcome"}], "3": [{"namespace": "tessera:spotlight"}]}}});
        assert!(!bar_above(&trapped, "DP-1"));
        let fine = json!({"DP-1": {"levels": {"2": [{"namespace": "tessera:welcome"}], "3": [{"namespace": "tessera:bar"}]}}});
        assert!(bar_above(&fine, "DP-1"));
        assert!(!bar_above(&fine, "HDMI-A-1"), "another screen");
        assert!(!bar_above(&json!({}), "DP-1"));
    }

    #[test]
    fn the_blur_only_once_the_guide_is_above_it() {
        // (a restart mid-tour: the scene is wanted, the bar not up yet: no blur)
        assert!(!blur_shown(true, true, false, false));
        // the bar said it's on the overlay layer: the blur follows
        assert!(blur_shown(true, true, true, false));
        // the watchdog gave up: never a blur
        assert!(!blur_shown(true, true, true, true));
        // the end card (no guide): it's its own way out
        assert!(blur_shown(true, false, false, false));
        assert!(!blur_shown(false, false, true, false));
    }

    #[test]
    fn a_first_name_from_passwd() {
        assert_eq!(name_of("ada:x:1000:1000:Ada Lovelace,,,:/home/ada:/bin/fish"), "Ada");
        assert_eq!(name_of("ada:x:1000:1000::/home/ada:/bin/fish"), "");
        assert_eq!(name_of(""), "");
    }

    #[test]
    fn new_and_moved_windows() {
        let was: BTreeMap<String, i32> = [("a".to_string(), 1)].into();
        let same = was.clone();
        assert!(window_goals(&was, &same).is_empty());
        let opened: BTreeMap<String, i32> = [("a".to_string(), 1), ("b".to_string(), 1)].into();
        assert_eq!(window_goals(&was, &opened), vec![Goal::AppOpened]);
        let moved: BTreeMap<String, i32> = [("a".to_string(), 2)].into();
        assert_eq!(window_goals(&was, &moved), vec![Goal::MovedToSpace]);
        // (to the scratchpad, a special space: not another space)
        let special: BTreeMap<String, i32> = [("a".to_string(), -98)].into();
        assert!(window_goals(&was, &special).is_empty());
    }

    #[test]
    fn the_hole_is_the_focused_window_on_this_screen_now() {
        let mut w = Windows::default();
        w.monitors.push(Monitor { id: 0, name: "DP-1".into(), x: 1920, y: 0, width: 3840, height: 2160, scale: 2.0, active: WsRef { id: 1, name: "1".into() }, ..Default::default() });
        w.clients.push(Client { address: "0xa".into(), workspace: WsRef { id: 1, name: "1".into() }, at: (2020, 100), size: (800, 600), mapped: true, monitor: 0, ..Default::default() });
        assert_eq!(hole(&w, "DP-1"), None, "not focused");
        w.active = "0xa".into();
        assert_eq!(hole(&w, "DP-1"), Some([100, 100, 800, 600]));
        assert_eq!(hole(&w, "HDMI-A-1"), None);
        w.clients[0].workspace.id = 2;
        assert_eq!(hole(&w, "DP-1"), None, "moved to another space");
    }
}
