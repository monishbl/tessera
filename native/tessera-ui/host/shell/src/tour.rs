//! The first-time tour (tessera_core::tour): runs its steps, hears what the
//! shell does, celebrates, and keeps where it is in the settings (tour.*).
//!
//! One card, start to finish: the card (the welcome surface: its blur only
//! while it's up) introduces each task; Try it shrinks it into the island,
//! which guides the task on the real desktop (no blur, the menu bar where it
//! always is); done, the island celebrates, the panel the task opened closes,
//! and the card grows back: a tip, then the next task. After the last one the
//! end card (Start using Tessera), with the extras as a small link.
//!
//! The guide is the island. It steps out beside Control Center and
//! Notification Center only while one of them is open (`besideNow`), and is
//! back in the island the moment it closes.
//!
//! Live keys (30 Nov): while a step waits for a shortcut, keybinds.lua tells
//! each modifier held or let go (TESSERA_TOUR_KEYS, non-consuming: no key is
//! ever taken) and the island lights those caps (`held`); the shortcut
//! itself reaches the shell's own handling (shortcuts.rs), which holds it a
//! moment for the guide's pop (`comboN`, tour.combo) and then runs it. Its
//! hold is the shortcut service's own timer: nothing to restore if the tour
//! goes, and the flag is cleared at every start (a tour that died).
//!
//! What it says: the shell's state `tour` (Tour::view_with, the keys as
//! they're bound now, plus `output`, `still`, `cheerN`, `goalN`, `comboN`,
//! `held`, `grab`, `besideNow`, `name`).
//!
//! What it hears, never a timer:
//!   Search, the Overview, Control Center, Notification Center, the sidebar
//!   opened: the state `open` (panels.rs)
//!   an app opened: a new window in the clients' list (closed again when the
//!   spaces step is done)
//!   a window to another space: the space keys themselves (wm/mod.rs: send,
//!   move, a new space with it; fixed or dynamic spaces, either numbering),
//!   and the clients' list (a window whose company changed: the Overview's drag)
//!   a circle drawn         tour.event [circled]         (Circle to Search)
//!
//! Calls: tour.start, tour.later, tour.event [goal], tour.card [shown],
//! tour.key [role, down], tour.combo [name], tour.act [go | next | more |
//! skip | stop | later | resume | finish | ended | escape | open:<panel> |
//! move2 | circle]. IPC (`tessera-ui ipc call tour …`): start, stop, resume,
//! finish, escape, go, next, more, skip, state, event <goal>; sandbox only:
//! step <n>, offer, reset.

use crate::common::*;
use crate::panels::focused;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use tessera_core::host::{Host, Service};
use tessera_core::services::clients::Windows;
use tessera_core::tour::{End, Goal, Outcome, Stage, Task, Tour as Steps, TASKS};

/// How long a celebration shows in the island before the card grows back
const CHEER_MS: u64 = 2400;
/// After the start, before a paused tour is offered (the desktop up first)
const OFFER_MS: u64 = 2500;
/// The card must be on screen within this, or the scene goes (never a blur
/// with no card: the way out is always in sight)
const CARD_WAIT_MS: u64 = 2000;

enum Tick {
    Advance(u64),
    Offer,
    /// the person's first name, asked of the system's accounts
    Name(String),
    CardWatch(u64),
    /// the finale note's button (notify-send --wait printed its key)
    Finale(String),
}

#[derive(Default)]
pub struct Tour {
    steps: Steps,
    /// the last `open` seen (a panel opening is heard once)
    open_was: String,
    /// address -> its workspace id, as the task began (a window moved, an app opened)
    windows: BTreeMap<String, i32>,
    /// the windows the tour's app steps opened (closed when spaces are done)
    opened: Vec<String>,
    gen: u64,
    cheer_n: u64,
    goal_n: u64,
    /// the shortcut the guide waited for, pressed (each one pops)
    combo_n: u64,
    /// the modifiers held now, by role (keybinds.lua: mod, super, ctrl, alt, shift)
    held: BTreeSet<String>,
    /// TESSERA_TOUR_KEYS is set in Hyprland
    keys_on: bool,
    saved: Option<tessera_core::tour::Saved>,
    output: String,
    name: String,
    /// the names to type: the file manager, a second app
    apps: [String; 2],
    cheer_note: bool,
    finale_sent: bool,
    /// the cheer went on under the Overview (it covers the island): shown
    /// again in full once it's closed
    cheer_covered: bool,
    offer_pending: bool,
    keymap: Value,
    keybinds: Value,
    /// the card said it's on screen
    card_shown: bool,
    watch_gen: u64,
    card_was: bool,
}

/// The two apps the tour opens from Search, by the names to type: the file
/// manager first, then a terminal or a browser (installed ones, shown in
/// Search); "Files" and "Terminal" when none is found
pub fn pick_apps(entries: &[tessera_core::services::apps::Entry]) -> [String; 2] {
    let shown: Vec<_> = entries.iter().filter(|e| !e.no_display && !e.name.is_empty()).collect();
    let find = |wanted: &[&str], not: &str| -> Option<String> {
        wanted.iter().find_map(|w| shown.iter().find(|e| e.name != not && (e.id.to_lowercase().contains(w) || e.exec.split_whitespace().next().is_some_and(|x| x.ends_with(w)))).map(|e| e.name.clone()))
    };
    let first = find(&["nautilus", "dolphin", "thunar", "nemo", "caja", "pcmanfm"], "").unwrap_or_else(|| "Files".into());
    let second = find(&["kitty", "foot", "alacritty", "konsole", "gnome-terminal", "ptyxis", "wezterm", "firefox", "chromium", "brave"], &first).unwrap_or_else(|| "Terminal".into());
    [first, second]
}

/// A key cap's role in the live keys ("Super" is $MOD's cap: bound_keys;
/// another main key: by what the key marked so does)
pub fn cap_role(cap: &str) -> Option<&'static str> {
    let now = tessera_core::mainkey::now();
    let up = if cap == "Caps Lock" { "CAPS".to_string() } else { cap.to_uppercase() };
    Some(match now.does(&up) {
        "SUPER" if now.main == tessera_core::mainkey::Main::Alt => "super",
        "ALT" if now.main == tessera_core::mainkey::Main::Alt => "mod",
        "SUPER" => "mod",
        "CTRL" => "ctrl",
        "ALT" => "alt",
        "SHIFT" => "shift",
        _ => return None,
    })
}

/// Which caps are lit: the modifiers held now (the key itself only shows
/// pressed in the pop, when the shortcut arrives)
pub fn caps_held(caps: &[String], held: &BTreeSet<String>) -> Vec<bool> {
    caps.iter().map(|c| cap_role(c).is_some_and(|r| held.contains(r))).collect()
}

/// The shell's name for a shortcut id's action (keymap.json): what its bind
/// hands the shell (`tessera:<name>`), the one the guide holds for its pop
pub fn action_name(keymap: &Value, id: &str) -> String {
    let Some(e) = keymap.as_array().and_then(|l| l.iter().find(|e| e["id"] == id)) else {
        return match id {
            "spotlight" => "spotlight",
            "overview" => "overview",
            "control-center" => "controlCenter",
            "notifications" => "notificationCenter",
            "circle-search" => "circleSearch",
            "sidebar" => "sidebar",
            "ws-move-2" => "space-move-2",
            _ => "",
        }
        .to_string();
    };
    let a = &e["action"];
    if let Some(s) = a["shell"].as_str() {
        return s.to_string();
    }
    match (a["space"].as_str(), a["n"].as_i64()) {
        (Some(op), Some(n)) => format!("space-{op}-{n}"),
        _ => String::new(),
    }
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

/// The windows by address and space, as Hyprland has them now
/// A panel open over the island (the Overview covers the whole screen)
pub fn covers_island(open: &str) -> bool {
    matches!(open, "overview" | "missionControl")
}

pub fn windows_now(w: &Windows) -> BTreeMap<String, i32> {
    w.clients.iter().filter(|c| c.mapped).map(|c| (c.address.clone(), c.workspace.id)).collect()
}

/// A window moved to another (ordinary) space since `was`: the Overview's
/// drag, or any way the space keys didn't already say (they say it
/// themselves: wm/mod.rs moves_window). Dynamic spaces renumber (Hyprland's
/// change_id) as spaces open and close up, which changes a space's id with
/// all its windows in it, a new window's too: that's no move. A move is a
/// window whose company changed: it left windows behind, or joined others
/// (a lone window to an empty space reads as a renumber: the keys say it)
pub fn moved(was: &BTreeMap<String, i32>, now: &BTreeMap<String, i32>) -> bool {
    let mates = |m: &BTreeMap<String, i32>, a: &str, ws: i32| -> Vec<String> { m.iter().filter(|(b, w)| b.as_str() != a && **w == ws).map(|(b, _)| b.clone()).collect() };
    now.iter().any(|(a, ws)| {
        let Some(old) = was.get(a) else { return false };
        if old == ws || *old <= 0 || *ws <= 0 {
            return false;
        }
        // (the windows it was with that are still there, and the ones it's with now that were there before)
        let before: Vec<String> = mates(was, a, *old).into_iter().filter(|b| now.contains_key(b)).collect();
        let after: Vec<String> = mates(now, a, *ws).into_iter().filter(|b| was.contains_key(b)).collect();
        before != after
    })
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

/// The first start in this session (Sounds makes the mark just after; the
/// answer is kept, so Automations, which starts after Sounds, hears the same)
pub(crate) fn first_start() -> bool {
    static FIRST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FIRST.get_or_init(|| {
        let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_else(|_| "none".into());
        !runtime_dir().join(format!("tessera-session-started-{sig}")).exists()
    })
}

impl Tour {
    fn still(h: &Host) -> bool {
        cfg_bool(h.cfg(), "appearance.reduceMotion", false) || tessera_core::saver::on()
    }

    fn publish(&mut self, h: &mut Host) {
        let (km, kb) = (&self.keymap, &self.keybinds);
        let mut v = self.steps.view_with(&|id| tessera_core::tour::bound_keys(km, kb, id), [&self.apps[0], &self.apps[1]]);
        if self.steps.on() && self.output.is_empty() {
            let f = focused(h);
            self.output = if f.is_empty() { crate::panels::first_output(h) } else { f };
        }
        if !self.steps.on() {
            self.output.clear();
        }
        // (the card's blur: only while the card is; a card that never showed
        // took the scene away, CardWatch)
        let card = self.steps.card();
        if card != self.card_was {
            eprintln!("tessera-ui: tour: the card {} ({:?}, {})", if card { "comes up" } else { "goes" }, self.steps.stage, self.steps.task_now().id());
            self.card_was = card;
            self.card_shown = false;
            if card {
                self.watch_gen += 1;
                let (send, gen) = (h.sender("Tour"), self.watch_gen);
                slint::Timer::single_shot(std::time::Duration::from_millis(CARD_WAIT_MS), move || send(Box::new(Tick::CardWatch(gen))));
            }
        }
        // the live keys: the caps held, the shortcut the guide holds for its pop
        let caps: Vec<String> = v["keys"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
        let waiting = self.steps.stage == Stage::Task && !caps.is_empty();
        let grab = if waiting { action_name(&self.keymap, v["bind"].as_str().unwrap_or("")) } else { String::new() };
        self.keys_flag(waiting);
        v["held"] = json!(caps_held(&caps, &self.held));
        v["grab"] = json!(grab);
        v["comboN"] = json!(self.combo_n);
        // the guide steps out beside its panels only while one is open
        let beside = v["beside"].as_array().is_some_and(|b| b.iter().any(|p| p.as_str() == Some(self.open_was.as_str())));
        v["besideNow"] = json!(self.steps.guiding() && beside);
        v["scene"] = json!(card);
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

    /// TESSERA_TOUR_KEYS in Hyprland: the modifiers told while a step waits
    /// for its shortcut (keybinds.lua; they're only ever told, never taken)
    fn keys_flag(&mut self, on: bool) {
        if on == self.keys_on {
            return;
        }
        self.keys_on = on;
        if !on {
            self.held.clear();
        }
        let lua = if on { "TESSERA_TOUR_KEYS = true" } else { "TESSERA_TOUR_KEYS = nil" };
        std::thread::spawn(move || tessera_core::services::hypr::eval_logged(lua));
    }

    /// A task begins on the real desktop: its keys read again, the windows
    /// as they are now (what moves or opens after counts), the panel open now known
    fn began(&mut self, h: &mut Host) {
        (self.keymap, self.keybinds) = read_keys();
        self.windows = h.st.shell.get::<Windows>().map(windows_now).unwrap_or_default();
        self.open_was = h.state("open").as_str().unwrap_or("").to_string();
        self.held.clear();
        if let Some(a) = h.st.shell.get::<tessera_core::services::apps::Apps>() {
            self.apps = pick_apps(&a.entries);
        }
        eprintln!("tessera-ui: tour: task {} begins ({} windows)", self.steps.task_now().id(), self.windows.len());
    }

    fn heard(&mut self, h: &mut Host, g: Goal) {
        let out = self.steps.event(g);
        if out != Outcome::None {
            eprintln!("tessera-ui: tour: heard {} ({:?})", g.id(), out);
        }
        match out {
            Outcome::None => return,
            Outcome::Goal => self.goal_n += 1,
            Outcome::Cheer(task) => self.cheer(h, task),
        }
        if g == Goal::NotificationsOpened && !self.cheer_note {
            self.cheer_note = true;
            note("tour.cheer", "You did it", "This is Notification Center. Everything new lands here, and you can clear it all at once.", &[], "", None);
        }
        self.publish(h);
    }

    /// A task done: the island's pop, the chime, the edge light's burst (not
    /// with Reduce motion), then the card grows back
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
        let task = self.steps.task_now();
        self.steps.advance();
        // (the card comes back over a clear desktop: the task's panel closes,
        // Circle to Search too: else it stays under the card, its Esc the card's)
        if self.steps.card() {
            h.ask("panels.close", json!([]));
            h.ask("screen.cancelSelect", json!([]));
        }
        // the apps the tour opened, closed once the spaces are seen
        if task == Task::Spaces {
            self.close_opened();
        }
        self.after(h);
    }

    fn close_opened(&mut self) {
        for addr in std::mem::take(&mut self.opened) {
            eprintln!("tessera-ui: tour: closes the app it opened ({addr})");
            tessera_core::services::hypr::dispatch(format!("hl.dsp.window.close({{ window = \"address:{addr}\" }})"));
        }
    }

    /// After a step: the end reached sounds and leaves its note, then publish
    fn after(&mut self, h: &mut Host) {
        if self.steps.stage == Stage::Ending(End::Done) && !self.finale_sent {
            self.finale_sent = true;
            self.finale(h);
        }
        self.publish(h);
    }

    fn finale(&mut self, h: &mut Host) {
        h.ask("sound.play", json!(["tourFinale"]));
        if self.cheer_note {
            self.cheer_note = false;
            note("tour.cheer", "You did it", "", &[], "remove", None);
        }
        let send = h.sender("Tour");
        note(
            "tour.finale",
            "You know your way around",
            "You picked your look, opened apps from Search, sent a window to a space of its own, and opened Quick Settings and Notification Center.",
            &[("tour", "Take the tour again"), ("offers", "What Tessera offers")],
            "",
            Some(Box::new(move |k| send(Box::new(Tick::Finale(k))))),
        );
    }

    fn start(&mut self, h: &mut Host) {
        self.steps.start();
        // (begun by hand: stopped again, it waits for the next login, not the
        // offer still on its way for this one, 24 Dec)
        self.offer_pending = false;
        self.output.clear();
        self.finale_sent = false;
        self.opened.clear();
        self.publish(h);
    }

    /// The way out from anywhere (Super+Esc, Esc three times on the card,
    /// `ipc call tour escape`, a card that never showed): the tour put away
    /// (offered at the next login, at this task), the card and its blur gone
    fn escape(&mut self, h: &mut Host, why: &str) {
        eprintln!("tessera-ui: tour: escape ({why}): the tour stops and the scene goes");
        if self.steps.on() {
            // (as Stop for now leaves it, without its ending card)
            let mut s = self.steps.clone();
            s.stop();
            s.stage = Stage::Off;
            self.steps = s;
        }
        self.gen += 1;
        h.tell("welcome", json!({"kill": true}));
        self.publish(h);
    }

    fn act(&mut self, h: &mut Host, what: &str) {
        match what {
            // Try it: the card goes into the island
            "go" => {
                self.steps.go();
                self.began(h);
            }
            // Continue, on a tip
            "next" => self.steps.next(),
            "more" => {
                self.steps.more();
                self.finale_sent = true;
            }
            "skip" => self.steps.skip(),
            "stop" | "later" => self.steps.stop(),
            "resume" => self.steps.resume(),
            "finish" => self.steps.finish(),
            "ended" => {
                self.steps.ended();
                self.close_opened();
            }
            "escape" => return self.escape(h, "asked"),
            // a goal's way without its keys, when nothing is bound to them
            w if w.starts_with("open:") => {
                let out = self.output.clone();
                h.ask("panels.show", json!([&w[5..], out]));
            }
            "move2" => h.ask("spaces.key", json!(["move", "2"])),
            "circle" => h.ask("screen.do", json!(["select", "circle"])),
            _ => return,
        }
        self.after(h);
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
        h.st.shell.want("apps");
        // (on a thread: with accounts on the network getent waits for their
        // server, and the whole shell waited with it at login; 24 Dec)
        let to = h.sender("Tour");
        std::thread::spawn(move || to(Box::new(Tick::Name(first_name()))));
        self.apps = ["Files".into(), "Terminal".into()];
        (self.keymap, self.keybinds) = read_keys();
        // (a tour that died with its key watch on: off again, whatever it left)
        std::thread::spawn(|| tessera_core::services::hypr::eval_logged("TESSERA_TOUR_KEYS = nil"));
        let login = first_start();
        self.steps = Steps::from_settings(h.cfg(), login);
        // (what the file says, so that publish writes what changed: a
        // "running" from the last session is "later" before the offer comes)
        let mut on_file = self.steps.saved();
        on_file.state = match h.cfg()["tour"]["state"].as_str() {
            Some("running") => "running",
            Some("later") => "later",
            _ => "off",
        };
        if self.steps.stage == Stage::Resume {
            // left halfway: offered at a login only, once the desktop is up
            // (and once: showing it saves "off")
            self.steps.stage = Stage::Off;
            if login {
                self.offer_pending = true;
                let send = h.sender("Tour");
                slint::Timer::single_shot(std::time::Duration::from_millis(OFFER_MS), move || send(Box::new(Tick::Offer)));
            }
        }
        self.saved = Some(on_file);
        self.publish(h);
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
            // the welcome surface: the card is on screen
            "tour.card" => {
                if args.get(0).and_then(Value::as_bool) == Some(true) && !self.card_shown {
                    eprintln!("tessera-ui: tour: the card is on screen");
                    self.card_shown = true;
                }
            }
            // a modifier held or let go (keybinds.lua, through shortcuts.rs)
            "tour.key" => {
                if !self.keys_on {
                    return;
                }
                let role = a(0);
                let changed = if args.get(1).and_then(Value::as_bool) == Some(true) { self.held.insert(role) } else { self.held.remove(&role) };
                if changed {
                    self.publish(h);
                }
            }
            // the shortcut the guide waited for: its pop (shortcuts.rs runs it after)
            "tour.combo" => {
                eprintln!("tessera-ui: tour: the shortcut {} pressed (the guide's pop)", a(0));
                self.combo_n += 1;
                self.publish(h);
            }
            "tour.act" => self.act(h, &a(0)),
            _ => {}
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        match func {
            "start" => self.start(h),
            "stop" | "resume" | "finish" | "later" | "ended" | "escape" | "go" | "next" | "more" | "skip" => self.act(h, func),
            "event" => match Goal::from_id(&arg(0)) {
                Some(g) => self.heard(h, g),
                None => return Some(format!("no goal {}\n", arg(0))),
            },
            "state" => return Some(format!("{}\n", h.state("tour"))),
            // (sandbox only: a task's card straight away, for pictures and tests)
            "step" | "offer" | "reset" if sandboxed() => {
                match func {
                    "step" => {
                        let n: usize = arg(0).parse().unwrap_or(1);
                        self.steps = Steps { stage: Stage::Intro, task: n.clamp(1, TASKS.len() - 1), ..Steps::default() };
                    }
                    "offer" => self.steps.stage = Stage::Resume,
                    _ => {
                        self.steps = Steps::default();
                        self.finale_sent = false;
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
            Tick::Name(n) => {
                self.name = n;
                if self.steps.on() {
                    self.publish(h);
                }
            }
            Tick::Advance(gen) => {
                if gen == self.gen && self.steps.stage == Stage::Cheer {
                    // (the Overview over the island: the cheer waits to be seen)
                    let ms = if covers_island(&self.open_was) {
                        self.cheer_covered = true;
                        400
                    } else if std::mem::take(&mut self.cheer_covered) {
                        CHEER_MS
                    } else {
                        return self.advance(h);
                    };
                    let send = h.sender("Tour");
                    slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || send(Box::new(Tick::Advance(gen))));
                }
            }
            Tick::CardWatch(gen) => {
                if gen == self.watch_gen && self.steps.card() && !self.card_shown {
                    self.escape(h, "the card didn't come on screen");
                }
            }
            Tick::Offer => {
                if !self.offer_pending {
                    return;
                }
                if h.state("locked").as_bool() == Some(true) || h.state("welcome.open").as_bool() == Some(true) {
                    let send = h.sender("Tour");
                    slint::Timer::single_shot(std::time::Duration::from_millis(5000), move || send(Box::new(Tick::Offer)));
                    return;
                }
                self.offer_pending = false;
                if !self.steps.paused {
                    return; // (begun or finished meanwhile)
                }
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
        let open = h.state("open").as_str().unwrap_or("").to_string();
        if open != self.open_was {
            self.open_was = open.clone();
            if let Some(g) = Goal::of_panel(&open).filter(|_| self.steps.stage == Stage::Task) {
                self.heard(h, g);
            }
            // (the guide steps out beside a panel, or back into the island)
            if self.steps.guiding() {
                self.publish(h);
            }
        }
    }
    fn data(&mut self, h: &mut Host, what: std::any::TypeId) {
        if what != std::any::TypeId::of::<Windows>() || self.steps.stage != Stage::Task {
            return;
        }
        let Some(now) = h.st.shell.get::<Windows>().map(windows_now) else { return };
        let was = std::mem::replace(&mut self.windows, now.clone());
        // an app opened: a window that wasn't there (the task's app)
        if let Some(g) = self.steps.app_goal() {
            if let Some(new) = now.keys().find(|a| !was.contains_key(*a)) {
                eprintln!("tessera-ui: tour: an app opened ({new})");
                self.opened.push(new.clone());
                self.heard(h, g);
            }
        }
        if moved(&was, &now) {
            self.heard(h, Goal::MovedToSpace);
        }
    }
    fn config_changed(&mut self, h: &mut Host) {
        if self.steps.on() {
            self.publish(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: &[(&str, i32)]) -> BTreeMap<String, i32> {
        v.iter().map(|(a, w)| (a.to_string(), *w)).collect()
    }

    #[test]
    fn a_first_name_from_passwd() {
        assert_eq!(name_of("ada:x:1000:1000:Ada Lovelace,,,:/home/ada:/bin/fish"), "Ada");
        assert_eq!(name_of("ada:x:1000:1000::/home/ada:/bin/fish"), "");
    }

    #[test]
    fn the_overview_holds_the_cheer() {
        assert!(covers_island("overview") && covers_island("missionControl"));
        assert!(!covers_island("controlCenter") && !covers_island("notificationCenter") && !covers_island(""));
    }

    #[test]
    fn caps_light_for_another_main_key() {
        use tessera_core::mainkey::{with, Main, MainKey};
        let roles = |k: MainKey| with(k, || ["Super", "Alt", "Caps Lock", "Ctrl"].map(cap_role));
        assert_eq!(roles(MainKey::default()), [Some("mod"), Some("alt"), Some("mod"), Some("ctrl")]);
        assert_eq!(roles(MainKey { main: Main::Alt, swap: false }), [Some("super"), Some("mod"), Some("super"), Some("ctrl")]);
        assert_eq!(roles(MainKey { main: Main::Super, swap: true }), [Some("alt"), Some("mod"), Some("mod"), Some("ctrl")]);
    }

    #[test]
    fn the_apps_to_open_and_the_live_keys() {
        use tessera_core::services::apps::Entry;
        let e = |id: &str, name: &str, exec: &str| Entry { id: id.into(), name: name.into(), exec: exec.into(), ..Default::default() };
        let list = vec![e("org.mozilla.firefox", "Firefox", "firefox %u"), e("org.kde.dolphin", "Dolphin", "dolphin %u"), e("kitty", "kitty", "kitty")];
        assert_eq!(pick_apps(&list), ["Dolphin".to_string(), "kitty".to_string()], "the file manager, then a terminal");
        assert_eq!(pick_apps(&[]), ["Files".to_string(), "Terminal".to_string()]);
        assert_eq!(pick_apps(&[e("firefox", "Firefox", "firefox")]), ["Files".to_string(), "Firefox".to_string()]);
        // the caps lit by what's held; the key itself only in the pop
        let caps: Vec<String> = ["Super", "Ctrl", "Alt", "2"].iter().map(|s| s.to_string()).collect();
        let held: BTreeSet<String> = ["mod", "alt"].iter().map(|s| s.to_string()).collect();
        assert_eq!(caps_held(&caps, &held), vec![true, false, true, false]);
        assert_eq!(caps_held(&caps, &BTreeSet::new()), vec![false; 4]);
        // the shortcut the guide holds, by what its bind hands the shell
        let km = json!([{"id": "spotlight", "action": {"shell": "spotlight"}}, {"id": "ws-move-2", "action": {"space": "move", "n": 2}}]);
        assert_eq!(action_name(&km, "spotlight"), "spotlight");
        assert_eq!(action_name(&km, "ws-move-2"), "space-move-2");
        assert_eq!(action_name(&Value::Null, "control-center"), "controlCenter");
        assert_eq!(action_name(&km, ""), "");
    }

    #[test]
    fn a_window_moved_to_another_space() {
        // fixed spaces, or dynamic per display (ids 1..n): a moves 1 -> 2
        assert!(moved(&m(&[("a", 1), ("b", 1)]), &m(&[("a", 2), ("b", 1)])));
        // dynamic, the second display's block (ids 101..): onto b's space
        assert!(moved(&m(&[("a", 101), ("b", 102)]), &m(&[("a", 102), ("b", 102)])));
        // dynamic, sequential numbering across displays: away from b, onto c's
        assert!(moved(&m(&[("a", 2), ("b", 2), ("c", 3)]), &m(&[("a", 3), ("b", 2), ("c", 3)])));
        // a new window's space renumbered (change_id) right after it opened: no move
        assert!(!moved(&m(&[("k", 1)]), &m(&[("k", 2)])));
        assert!(!moved(&m(&[("k", 1), ("j", 1)]), &m(&[("k", 2), ("j", 2)])));
        // the only window sent to a new space past the end, its old space
        // closing up: it lands on 1 again in a renumbered list (a's id 1 -> 2 -> 1):
        // the key itself says it (wm/mod.rs moves_window); the list alone can't
        assert!(!moved(&m(&[("a", 1)]), &m(&[("a", 1)])));
        // the empty space 1 closing up: every window after it one lower, nothing moved
        assert!(!moved(&m(&[("a", 2), ("b", 3), ("c", 4), ("d", 4)]), &m(&[("a", 1), ("b", 2), ("c", 3), ("d", 3)])));
        // a new window, a window closed, the scratchpad: not a move
        assert!(!moved(&m(&[("a", 1)]), &m(&[("a", 1), ("b", 1)])));
        assert!(!moved(&m(&[("a", 1), ("b", 1)]), &m(&[("a", 1)])));
        assert!(!moved(&m(&[("a", 1)]), &m(&[("a", -98)])));
    }
}
