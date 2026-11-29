//! The first-time tour (tessera_core::tour): runs its steps, hears what the
//! shell does, celebrates, and keeps where it is in the settings (tour.*).
//!
//! One card, start to finish (29 Nov, second design): the card (the welcome
//! surface: its blur only while it's up) introduces each task; Try it shrinks
//! it into the island, which guides the task on the real desktop (no blur, no
//! layer juggling: the menu bar stays where it always is); done, the island
//! celebrates and the card grows back for the next one.
//!
//! What it says: the shell's state `tour` (Tour::view_with, the keys as
//! they're bound now, plus `output`, `still`, `cheerN`, `goalN`, `name`).
//!
//! What it hears, never a timer:
//!   Search, the Overview, Control Center, Notification Center, the sidebar
//!   opened: the state `open` (panels.rs)
//!   a sum shown            tour.event [calculated]      (Spotlight)
//!   a window to another space: the space keys themselves (wm/mod.rs: send,
//!   move, a new space with it; fixed or dynamic spaces, either numbering),
//!   and the clients' list (a window whose space changed: the Overview's drag)
//!   a circle drawn         tour.event [circled]         (Circle to Search)
//!
//! Calls: tour.start, tour.later, tour.event [goal], tour.card [shown], tour.act
//! [go | more | skip | stop | later | resume | finish | ended | escape |
//! open:<panel> | move2 | circle]. IPC (`tessera-ui ipc call tour …`): start,
//! stop, resume, finish, escape, go, more, skip, state, event <goal>;
//! sandbox only: step <n>, offer, reset.

use crate::common::*;
use crate::panels::focused;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::BTreeMap;
use tessera_core::host::{Host, Service};
use tessera_core::services::clients::Windows;
use tessera_core::tour::{Goal, Outcome, Stage, Task, Tour as Steps, TASKS};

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
    CardWatch(u64),
    /// the finale card's button (notify-send --wait printed its key)
    Finale(String),
}

#[derive(Default)]
pub struct Tour {
    steps: Steps,
    /// the last `open` seen (a panel opening is heard once)
    open_was: String,
    /// address -> its workspace id, as the task began (a window moved)
    windows: BTreeMap<String, i32>,
    gen: u64,
    cheer_n: u64,
    goal_n: u64,
    saved: Option<tessera_core::tour::Saved>,
    output: String,
    name: String,
    cheer_note: bool,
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

/// The first start in this session (Sounds makes the mark just after)
fn first_start() -> bool {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_else(|_| "none".into());
    !runtime_dir().join(format!("tessera-session-started-{sig}")).exists()
}

impl Tour {
    fn still(h: &Host) -> bool {
        cfg_bool(h.cfg(), "appearance.reduceMotion", false) || tessera_core::saver::on()
    }

    fn publish(&mut self, h: &mut Host) {
        let (km, kb) = (&self.keymap, &self.keybinds);
        let mut v = self.steps.view_with(&|id| tessera_core::tour::bound_keys(km, kb, id));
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

    /// A task begins on the real desktop: its keys read again, the windows
    /// as they are now (what moves after counts), the panel open now known
    fn began(&mut self, h: &mut Host) {
        (self.keymap, self.keybinds) = read_keys();
        self.windows = h.st.shell.get::<Windows>().map(windows_now).unwrap_or_default();
        self.open_was = h.state("open").as_str().unwrap_or("").to_string();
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
        self.steps.advance();
        // (the card comes back over a clear desktop: the task's panel closes)
        if self.steps.card() {
            h.ask("panels.close", json!([]));
            // (Circle to Search too: else it stays under the card, its Esc the card's)
            h.ask("screen.cancelSelect", json!([]));
        }
        if self.steps.stage == Stage::Finale {
            self.finale(h);
        }
        self.publish(h);
    }

    fn finale(&mut self, h: &mut Host) {
        h.ask("sound.play", json!(["tourFinale"]));
        if !Self::still(h) {
            h.tell("menubar", json!({"assistantRipple": {"screen": self.output, "ms": 900, "still": false}}));
        }
        let send = h.sender("Tour");
        note(
            "tour.finale",
            "You know your way around",
            "You picked your look, searched, sent a window to another space, and opened Control Center and Notification Center.",
            &[("tour", "Take the tour again"), ("offers", "What Tessera offers")],
            "",
            Some(Box::new(move |k| send(Box::new(Tick::Finale(k))))),
        );
    }

    fn start(&mut self, h: &mut Host) {
        self.steps.start();
        self.output.clear();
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
            "more" => self.steps.more(),
            "skip" => {
                self.steps.skip();
                if self.steps.stage == Stage::Finale {
                    self.finale(h);
                }
            }
            "stop" | "later" => self.steps.stop(),
            "resume" => {
                self.steps.resume();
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
            "ended" => self.steps.ended(),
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
        self.publish(h);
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
        (self.keymap, self.keybinds) = read_keys();
        self.steps = Steps::from_settings(h.cfg());
        self.saved = Some(self.steps.saved());
        match self.steps.stage {
            // paused: offered at a login only, once the desktop is up
            Stage::Resume => {
                self.steps.stage = Stage::Off;
                if first_start() {
                    self.offer_pending = true;
                    let send = h.sender("Tour");
                    slint::Timer::single_shot(std::time::Duration::from_millis(OFFER_MS), move || send(Box::new(Tick::Offer)));
                }
                self.publish(h);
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
            // the welcome surface: the card is on screen
            "tour.card" => {
                if args.get(0).and_then(Value::as_bool) == Some(true) && !self.card_shown {
                    eprintln!("tessera-ui: tour: the card is on screen");
                    self.card_shown = true;
                }
            }
            "tour.act" => self.act(h, &a(0)),
            _ => {}
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        match func {
            "start" => self.start(h),
            "stop" | "resume" | "finish" | "later" | "ended" | "escape" | "go" | "more" | "skip" => self.act(h, func),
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
                        if self.steps.task_now() == Task::Finale {
                            self.steps.stage = Stage::Finale;
                        }
                    }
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
            if let Some(g) = Goal::of_panel(&open) {
                self.heard(h, g);
            }
        }
    }
    fn data(&mut self, h: &mut Host, what: std::any::TypeId) {
        if what != std::any::TypeId::of::<Windows>() || self.steps.stage != Stage::Task {
            return;
        }
        let Some(now) = h.st.shell.get::<Windows>().map(windows_now) else { return };
        let was = std::mem::replace(&mut self.windows, now.clone());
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
