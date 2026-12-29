//! The first-time tour, after the welcome's card (30 Nov, third round). The
//! card is the welcome's: hello, the look and light or dark, a wallpaper,
//! What Tessera offers, then Start using or Take a tour. The tour goes on in
//! the same card: each task is introduced there, then the card shrinks up
//! into the island, the blur lifts, and the task is done on the real
//! desktop with the island as the guide (the task, its keys as they're
//! bound and as they're held right now, "2 of 4"); done, the island
//! celebrates, the panel the task opened closes, and the card grows back
//! out of the island: a tip of what else the feature does, then the next
//! task. The blur is up only while the card is.
//!
//! The look picked in the card is the first task (done before the tour
//! starts). Then: an app opened from Search (a tip: Search does sums, units,
//! files and the web); a second app the same way, one of them sent to a
//! space of its own with the space keys, and the Overview with both (the
//! apps it opened close after); Control Center and Notification Center.
//! After the last one, straight to the end card (Start using Tessera), which
//! offers two more as a small link, skippable: Circle to Search and the
//! sidebar.
//!
//! Every goal is done only by what the shell says happened (host shell
//! tour.rs): never a timer. Plain logic here, every transition tested.
//! Settings:
//!   tour.state  "off" | "running" (a restart carries on, at the task's card)
//!               | "later" (offered at the next login, at tour.step, once:
//!                 the offer itself saves "off")
//!               | "paused" (before 24 Dec: offered at EVERY login; now off)
//!   tour.step   the task it's on (TASKS' index)
//!   tour.done   finished once

use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    Looks,
    Apps,
    Spaces,
    Desk,
    Circle,
    Sidebar,
}

pub const TASKS: [Task; 6] = [Task::Looks, Task::Apps, Task::Spaces, Task::Desk, Task::Circle, Task::Sidebar];

/// The tasks counted in "2 of 4" (the extras aren't)
pub const MAIN: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Goal {
    LookPicked,
    SearchOpened,
    AppOpened,
    SecondApp,
    MovedToSpace,
    OverviewOpened,
    ControlOpened,
    NotificationsOpened,
    Circled,
    SidebarOpened,
}

const ALL_GOALS: [Goal; 10] = [
    Goal::LookPicked,
    Goal::SearchOpened,
    Goal::AppOpened,
    Goal::SecondApp,
    Goal::MovedToSpace,
    Goal::OverviewOpened,
    Goal::ControlOpened,
    Goal::NotificationsOpened,
    Goal::Circled,
    Goal::SidebarOpened,
];

impl Goal {
    pub fn id(self) -> &'static str {
        match self {
            Goal::LookPicked => "lookPicked",
            Goal::SearchOpened => "searchOpened",
            Goal::AppOpened => "appOpened",
            Goal::SecondApp => "secondApp",
            Goal::MovedToSpace => "movedToSpace",
            Goal::OverviewOpened => "overviewOpened",
            Goal::ControlOpened => "controlOpened",
            Goal::NotificationsOpened => "notificationsOpened",
            Goal::Circled => "circled",
            Goal::SidebarOpened => "sidebarOpened",
        }
    }
    pub fn from_id(s: &str) -> Option<Goal> {
        ALL_GOALS.iter().copied().find(|g| g.id() == s)
    }
    /// The goal a panel opening is (the shell's state `open`)
    pub fn of_panel(open: &str) -> Option<Goal> {
        Some(match open {
            "spotlight" => Goal::SearchOpened,
            "overview" | "missionControl" => Goal::OverviewOpened,
            "controlCenter" => Goal::ControlOpened,
            "notificationCenter" => Goal::NotificationsOpened,
            "sidebar" => Goal::SidebarOpened,
            _ => return None,
        })
    }
}

/// A goal's words in the island: what to do, the shortcut's id in
/// hypr/tessera/keymap.json (shown as it's bound now: bound_keys), what to
/// type (`app`: the app's name, given by the host), the button when nothing
/// is bound to it
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Words {
    pub line: &'static str,
    pub bind: &'static str,
    pub hint: Hint,
    pub instead: Option<(&'static str, &'static str)>,
}

/// What to type, under the line
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hint {
    None,
    /// the first app's name (the file manager)
    First,
    /// the second app's name
    Second,
}

const fn w(line: &'static str, bind: &'static str, instead: (&'static str, &'static str)) -> Words {
    Words { line, bind, hint: Hint::None, instead: Some(instead) }
}

/// A tip after a task: what else the feature does (one card, tiny examples)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tip {
    pub title: &'static str,
    pub text: &'static str,
    /// (what you type or do, what you get)
    pub rows: &'static [(&'static str, &'static str)],
}

impl Task {
    pub fn index(self) -> usize {
        TASKS.iter().position(|t| *t == self).unwrap_or(0)
    }
    pub fn id(self) -> &'static str {
        match self {
            Task::Looks => "looks",
            Task::Apps => "apps",
            Task::Spaces => "spaces",
            Task::Desk => "desk",
            Task::Circle => "circle",
            Task::Sidebar => "sidebar",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Task::Looks => "Make it yours",
            Task::Apps => "Open an app",
            Task::Spaces => "Windows and spaces",
            Task::Desk => "Quick Settings and notifications",
            Task::Circle => "Circle to Search",
            Task::Sidebar => "The sidebar",
        }
    }
    /// What the card says before the task (it then shrinks into the island)
    pub fn intro(self) -> &'static str {
        match self {
            Task::Looks => "You picked your look. You can change it any time in Settings.",
            Task::Apps => "Search opens any app by its name. Try it on the real desktop: the island will guide you, and light up the keys as you press them.",
            Task::Spaces => "Spaces keep your windows apart, and come and go as you use them. Open a second app, send one to a space of its own, then see them all in the Overview.",
            Task::Desk => "Wi-Fi, sound and brightness live in Quick Settings; everything new lands in Notification Center. Open each once.",
            Task::Circle => "Circle anything on your screen to look it up, copy its text or translate it.",
            Task::Sidebar => "Chats with the assistant, translation and more, one shortcut away.",
        }
    }
    pub fn goals(self) -> &'static [Goal] {
        match self {
            Task::Looks => &[Goal::LookPicked],
            Task::Apps => &[Goal::SearchOpened, Goal::AppOpened],
            Task::Spaces => &[Goal::SecondApp, Goal::MovedToSpace, Goal::OverviewOpened],
            Task::Desk => &[Goal::ControlOpened, Goal::NotificationsOpened],
            Task::Circle => &[Goal::Circled],
            Task::Sidebar => &[Goal::SidebarOpened],
        }
    }
    pub fn words(self, g: Goal) -> Words {
        match g {
            Goal::LookPicked => Words { line: "Pick a look.", bind: "", hint: Hint::None, instead: None },
            Goal::SearchOpened => w("Open Search: press these together.", "spotlight", ("Open Search", "open:spotlight")),
            Goal::AppOpened => Words { line: "Type its name, then press Enter:", bind: "", hint: Hint::First, instead: None },
            Goal::SecondApp => Words { line: "Open a second app the same way: Search, then", bind: "spotlight", hint: Hint::Second, instead: Some(("Open Search", "open:spotlight")) },
            Goal::MovedToSpace => w("Send this window to a space of its own.", "ws-move-2", ("Send it to space 2", "move2")),
            Goal::OverviewOpened => w("Now see both spaces at once.", "overview", ("Open the Overview", "open:overview")),
            Goal::ControlOpened => w("Open Quick Settings.", "control-center", ("Open Quick Settings", "open:controlCenter")),
            Goal::NotificationsOpened => w("Open Notification Center.", "notifications", ("Open Notification Center", "open:notificationCenter")),
            Goal::Circled => w("Open Circle to Search, then circle anything.", "circle-search", ("Circle to Search", "circle")),
            Goal::SidebarOpened => w("Open the sidebar.", "sidebar", ("Open the sidebar", "open:sidebar")),
        }
    }
    /// The celebration's words
    pub fn cheer(self) -> &'static str {
        match self {
            Task::Looks => "Looking good.",
            Task::Apps => "Any app, one shortcut away.",
            Task::Spaces => "Every space in one view.",
            Task::Desk => "That's the everyday switches and everything new.",
            Task::Circle => "Nice circle.",
            Task::Sidebar => "That's the sidebar.",
        }
    }
    /// What else the feature does, on a card after the task
    pub fn tip(self) -> Option<Tip> {
        match self {
            Task::Apps => Some(Tip {
                title: "Search does more",
                text: "The same box does sums, converts units, finds files and searches the web.",
                rows: &[("12*7+5", "89"), ("5 km in miles", "3.11 miles"), ("invoice.pdf", "your files"), ("weather in Paris", "the web")],
            }),
            Task::Spaces => Some(Tip {
                title: "Spaces, your way",
                text: "Spaces open and close as you use them.",
                rows: &[("Drag a window onto a space", "in the Overview"), ("Type in the Overview", "finds a window"), ("The space keys with another number", "sends it there")],
            }),
            Task::Desk => Some(Tip {
                title: "Quick Settings does more",
                text: "Everything you switch often, in one place.",
                rows: &[("Drag a slider", "brightness and sound"), ("Click a tile's arrow", "its details: networks, devices"), ("Clear all", "every notification at once")],
            }),
            _ => None,
        }
    }
    pub fn extra(self) -> bool {
        matches!(self, Task::Circle | Task::Sidebar)
    }
    /// The panels the guide steps out beside while they're open (they open
    /// at the top right: never under or over them); else it's the island
    pub fn beside(self) -> &'static [&'static str] {
        if self == Task::Desk { &["controlCenter", "notificationCenter"] } else { &[] }
    }
}

/// How the scene ends (the card shrinks, Start using Tessera, it fades out)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Done,
    Stopped,
    Later,
}

impl End {
    pub fn id(self) -> &'static str {
        match self {
            End::Done => "done",
            End::Stopped => "stopped",
            End::Later => "later",
        }
    }
    pub fn line(self) -> &'static str {
        match self {
            End::Done => "You're ready. Enjoy your new desktop.",
            End::Stopped => "We'll continue next time.",
            End::Later => "Take the tour any time from Settings, in About.",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Off,
    /// the card, at a login after a stop: "Welcome back"
    Resume,
    /// the card introduces the task (Try it)
    Intro,
    /// the island guides the task on the real desktop (no blur)
    Task,
    /// the island celebrates, then the card grows back out of it
    Cheer,
    /// the card: what else the feature does (Continue)
    Tip,
    /// the card shrinks and fades (Start using Tessera)
    Ending(End),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    None,
    Goal,
    Cheer(Task),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub state: &'static str,
    pub step: usize,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tour {
    pub stage: Stage,
    pub task: usize,
    /// the task's goals done (bits, in goals() order)
    pub got: u8,
    pub done: bool,
    pub paused: bool,
    /// the extras were offered and done or skipped (the end card doesn't offer them again)
    pub more_done: bool,
}

impl Default for Tour {
    fn default() -> Self {
        Tour { stage: Stage::Off, task: 1, got: 0, done: false, paused: false, more_done: false }
    }
}

fn clamp_task(i: usize) -> usize {
    i.clamp(1, TASKS.len() - 1)
}

impl Tour {
    /// At the shell's start: running carries on at the task's card (a restart
    /// mid-session). At a login a tour left halfway is offered, once: the
    /// offer saves "off", so whatever happens to it (Not now, ignored, a
    /// power cut) it's not back at the next one. A tour never begun isn't
    /// offered at all (24 Dec: "some laptops trigger onboarding on every
    /// boot": Start using, Not now and an interrupted tour all came back at
    /// every login, for good).
    pub fn from_settings(cfg: &Value, login: bool) -> Tour {
        let t = &cfg["tour"];
        let state = t["state"].as_str().unwrap_or("off");
        let task = clamp_task(t["step"].as_u64().unwrap_or(1) as usize);
        let done = t["done"].as_bool().unwrap_or(false);
        let mut tour = Tour { task, done, paused: !done && (state == "later" || (state == "running" && login)), ..Tour::default() };
        tour.stage = match state {
            _ if tour.paused => Stage::Resume,
            // (taken again, or its extras, and cut off: never at a login)
            "running" if !(login && done) => Stage::Intro,
            _ => Stage::Off,
        };
        tour
    }

    pub fn task_now(&self) -> Task {
        TASKS[clamp_task(self.task)]
    }

    pub fn on(&self) -> bool {
        self.stage != Stage::Off
    }

    /// The card (and its blur) is up
    pub fn card(&self) -> bool {
        matches!(self.stage, Stage::Resume | Stage::Intro | Stage::Tip | Stage::Ending(_))
    }

    /// The island is the guide (no blur)
    pub fn guiding(&self) -> bool {
        matches!(self.stage, Stage::Task | Stage::Cheer)
    }

    /// Take a tour (the card's choice, Settings → About): the look was
    /// picked in the card, so the first task done, an app next
    pub fn start(&mut self) {
        *self = Tour { stage: Stage::Intro, task: Task::Apps.index(), done: self.done, ..Tour::default() };
    }

    /// Try it, on a task's card: the card goes into the island
    pub fn go(&mut self) {
        if self.stage == Stage::Intro {
            self.got = 0;
            self.stage = Stage::Task;
        }
    }

    /// Something happened. Any goal of the task counts, in any order; the
    /// task is done when they all are
    pub fn event(&mut self, g: Goal) -> Outcome {
        if self.stage != Stage::Task {
            return Outcome::None;
        }
        let task = self.task_now();
        let goals = task.goals();
        let Some(at) = goals.iter().position(|x| *x == g) else { return Outcome::None };
        let before = self.got;
        self.got |= 1 << at;
        if self.got == before {
            return Outcome::None;
        }
        if self.got.count_ones() as usize >= goals.len() {
            self.stage = Stage::Cheer;
            Outcome::Cheer(task)
        } else {
            Outcome::Goal
        }
    }

    /// The goal shown now (the first not done)
    pub fn goal_now(&self) -> Option<Goal> {
        self.task_now().goals().iter().enumerate().find(|(i, _)| self.got & (1 << i) == 0).map(|(_, g)| *g)
    }

    /// A new window counts as the task's app: the first app (Apps) or the
    /// second (Spaces), whichever the task waits for
    pub fn app_goal(&self) -> Option<Goal> {
        match self.task_now() {
            Task::Apps => Some(Goal::AppOpened),
            Task::Spaces => Some(Goal::SecondApp),
            _ => None,
        }
    }

    /// After the celebration: the task's tip, else what comes next
    pub fn advance(&mut self) {
        if self.stage != Stage::Cheer {
            return;
        }
        if self.task_now().tip().is_some() {
            self.stage = Stage::Tip;
        } else {
            self.next_after(self.task_now());
        }
    }

    /// Continue, on a tip's card
    pub fn next(&mut self) {
        if self.stage == Stage::Tip {
            self.next_after(self.task_now());
        }
    }

    fn next_after(&mut self, t: Task) {
        self.got = 0;
        match t {
            // the last main task: straight to the end card
            Task::Desk => {
                self.done = true;
                self.paused = false;
                self.stage = Stage::Ending(End::Done);
            }
            Task::Circle => {
                self.task = Task::Sidebar.index();
                self.stage = Stage::Intro;
            }
            Task::Sidebar => {
                self.more_done = true;
                self.done = true;
                self.paused = false;
                self.stage = Stage::Ending(End::Done);
            }
            _ => {
                self.task = clamp_task(self.task + 1);
                self.stage = Stage::Intro;
            }
        }
    }

    /// Show me more, the end card's link: the extras
    pub fn more(&mut self) {
        if self.stage == Stage::Ending(End::Done) && !self.more_done {
            self.task = Task::Circle.index();
            self.got = 0;
            self.stage = Stage::Intro;
        }
    }

    /// Skip, only for the extras
    pub fn skip(&mut self) {
        if matches!(self.stage, Stage::Intro | Stage::Task) && self.task_now().extra() {
            self.next_after(self.task_now());
        }
    }

    /// Stop for now: the card's ending, offered at the next login at this task
    pub fn stop(&mut self) {
        if !self.on() || matches!(self.stage, Stage::Ending(_)) {
            return;
        }
        // (among the extras the tour is done already: they just end)
        if self.task_now().extra() {
            self.more_done = true;
            self.stage = Stage::Ending(End::Done);
            return;
        }
        if matches!(self.stage, Stage::Cheer | Stage::Tip) {
            let t = self.task_now();
            self.next_after(t);
            if matches!(self.stage, Stage::Ending(_)) {
                return;
            }
        }
        // (Not now, on the offer: that was the once)
        let offered = self.stage == Stage::Resume;
        self.got = 0;
        self.paused = !offered;
        self.stage = Stage::Ending(if offered { End::Later } else { End::Stopped });
    }

    pub fn resume(&mut self) {
        if self.stage == Stage::Resume {
            self.paused = false;
            self.got = 0;
            self.stage = Stage::Intro;
        }
    }

    /// Start using, at the card's choice
    pub fn start_using(&mut self) {
        let done = self.done;
        *self = Tour { stage: Stage::Ending(End::Later), task: Task::Apps.index(), done, ..Tour::default() };
    }

    /// Done now, from anywhere (`ipc call tour finish`): the end card
    pub fn finish(&mut self) {
        if self.on() && !matches!(self.stage, Stage::Ending(_)) {
            self.done = true;
            self.paused = false;
            self.stage = Stage::Ending(End::Done);
        }
    }

    pub fn ended(&mut self) {
        if matches!(self.stage, Stage::Ending(_)) {
            self.stage = Stage::Off;
        }
    }

    pub fn saved(&self) -> Saved {
        let state = match self.stage {
            Stage::Intro | Stage::Task | Stage::Cheer | Stage::Tip => "running",
            _ if self.done => "off",
            Stage::Resume => "off", // (offered: once)
            _ if self.paused => "later",
            _ => "off",
        };
        // (celebrating or on the tip: what comes next is where a restart picks up)
        let mut t = self.clone();
        if matches!(t.stage, Stage::Cheer | Stage::Tip) {
            let task = t.task_now();
            t.next_after(task);
        }
        let state = if matches!(self.stage, Stage::Cheer | Stage::Tip) && t.done { "off" } else { state };
        Saved { state, step: t.task, done: t.done }
    }

    /// The main tasks done (the look always, then each one celebrated)
    pub fn progress(&self) -> usize {
        let t = self.task_now();
        if t.extra() || self.done {
            return MAIN;
        }
        (t.index() + usize::from(matches!(self.stage, Stage::Cheer | Stage::Tip))).min(MAIN)
    }

    /// The view without settings (the shortcuts' defaults: tests)
    pub fn view(&self) -> Value {
        self.view_with(&|id| default_keys(id), ["Files", "Terminal"])
    }

    /// The state the card and the island draw (`tour` in the shell's state);
    /// `apps`: the names to type for the first and second app
    pub fn view_with(&self, keys: &dyn Fn(&str) -> Option<String>, apps: [&str; 2]) -> Value {
        let task = self.task_now();
        let stage = match self.stage {
            Stage::Off => "",
            Stage::Resume => "resume",
            Stage::Intro => "intro",
            Stage::Task => "task",
            Stage::Cheer => "cheer",
            Stage::Tip => "tip",
            Stage::Ending(_) => "ending",
        };
        // the island's words: the goal now, its keys as bound (or a button)
        let (mut line, mut caps, mut hint, mut action, mut bind) = (String::new(), Vec::new(), String::new(), Value::Null, "");
        if self.stage == Stage::Task {
            if let Some(g) = self.goal_now() {
                let wd = task.words(g);
                let bound = if wd.bind.is_empty() { None } else { keys(wd.bind) };
                if !wd.bind.is_empty() && bound.is_none() {
                    line = format!("{} There's no shortcut for it now, so use the button.", wd.line.split(':').next().unwrap_or(wd.line).trim_end_matches('.').to_string() + ".");
                    action = wd.instead.map_or(Value::Null, |(l, a)| json!({"label": l, "act": a}));
                } else {
                    line = wd.line.to_string();
                    caps = bound.map(|k| caps_of(&k)).unwrap_or_default();
                    bind = wd.bind;
                }
                hint = match wd.hint {
                    Hint::None => String::new(),
                    Hint::First => apps[0].to_string(),
                    Hint::Second => apps[1].to_string(),
                };
            }
        } else if self.stage == Stage::Cheer {
            line = task.cheer().to_string();
        }
        // the card's words
        let tip = if self.stage == Stage::Tip { task.tip() } else { None };
        let (card_title, card_text) = match (self.stage, tip) {
            (Stage::Resume, _) => ("Welcome back".to_string(), format!("Pick up where you left off: {}.", task.title())),
            (Stage::Intro, _) => (task.title().to_string(), task.intro().to_string()),
            (Stage::Tip, Some(t)) => (t.title.to_string(), t.text.to_string()),
            _ => (String::new(), String::new()),
        };
        let tips: Vec<Value> = tip.map(|t| t.rows.iter().map(|(a, b)| json!({"try": a, "get": b})).collect()).unwrap_or_default();
        // the card's preview of the task's first keys
        // (the task's own shortcut: Search's only when it's the task's only one)
        let preview: Vec<String> = if self.stage == Stage::Intro {
            let binds: Vec<&str> = task.goals().iter().map(|g| task.words(*g).bind).filter(|b| !b.is_empty()).collect();
            binds.iter().find(|b| **b != "spotlight").or(binds.first()).and_then(|b| keys(b)).map(|k| caps_of(&k)).unwrap_or_default()
        } else {
            Vec::new()
        };
        let end = match self.stage {
            Stage::Ending(e) => json!({"kind": e.id(), "line": e.line()}),
            _ => Value::Null,
        };
        let progress = self.progress();
        let label = if self.guiding() { format!("Tour, {} of {}: {}. {}", (progress + usize::from(self.stage == Stage::Task)).clamp(1, MAIN), MAIN, task.title(), line) } else { String::new() };
        json!({
            "on": self.guiding(),
            "card": self.card(),
            "stage": stage,
            "task": task.id(),
            "extra": task.extra(),
            "beside": task.beside(),
            "title": task.title(),
            "line": line,
            "keys": caps,
            "bind": bind,
            "hint": hint,
            "action": action,
            "progress": progress,
            "total": MAIN,
            "cardTitle": card_title,
            "cardText": card_text,
            "tips": tips,
            "preview": preview,
            "more": self.stage == Stage::Ending(End::Done) && !self.more_done,
            "end": end,
            "label": label,
        })
    }
}

/// The keys bound to a shortcut now, as Hyprland binds them
/// (keybinds.lua): your change in keybinds.json (`keybinds[id]`: other
/// keys, or `disabled`), else the default in keymap.json; if that one is
/// off, another default or a shortcut of your own with the same action.
/// None: nothing is bound to it. A saved change that still says a
/// default's old keys counts as no change (keybinds.lua OLD_DEFAULTS).
pub fn bound_keys(defaults: &Value, user: &Value, id: &str) -> Option<String> {
    // (keymap.json unreadable: its defaults as this file knows them)
    let Some(list) = defaults.as_array() else { return default_keys(id) };
    let entry = list.iter().find(|e| e["id"] == id)?;
    let change = &user["keybinds"];
    let keys_of = |e: &Value| -> Option<String> {
        let eid = e["id"].as_str().unwrap_or("");
        let c = &change[eid];
        if c["disabled"].as_bool() == Some(true) {
            return None;
        }
        let old = eid.strip_prefix("ws-move-").and_then(|n| n.parse::<u32>().ok()).map(|n| format!("$MOD + SHIFT + {}", n % 10));
        match c["keys"].as_str().filter(|k| !k.trim().is_empty()) {
            Some(k) if old.as_deref().map_or(true, |o| norm(o) != norm(k)) => Some(k.to_string()),
            _ => e["keys"].as_str().map(String::from),
        }
    };
    if let Some(k) = keys_of(entry) {
        return Some(k);
    }
    let action = &entry["action"];
    // (the same action: the same thing to do, or the same shell call, held or not)
    let same = |e: &Value| !action.is_null() && (e["action"] == *action || (action.get("shell").is_some() && e["action"].get("shell") == action.get("shell")));
    list.iter().filter(|e| e["id"] != id && same(e)).find_map(keys_of).or_else(|| {
        user["shortcuts"].as_array()?.iter().filter(|e| e["disabled"].as_bool() != Some(true) && same(e)).find_map(|e| e["keys"].as_str().map(String::from))
    })
}

fn norm(k: &str) -> String {
    let mut p: Vec<String> = k.to_uppercase().split('+').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    p.sort();
    p.join("+")
}

/// Keys as key caps: "$MOD + ALT + C" -> Super, Alt, C
pub fn caps_of(keys: &str) -> Vec<String> {
    let (mut mods, mut rest) = (Vec::new(), Vec::new());
    for k in keys.split('+').map(str::trim).filter(|k| !k.is_empty()) {
        match k.to_uppercase().as_str() {
            "$MOD" | "SUPER" | "MOD4" | "WIN" => mods.push("SUPER".to_string()),
            "SHIFT" => mods.push("SHIFT".into()),
            "CTRL" | "CONTROL" => mods.push("CTRL".into()),
            "ALT" | "MOD1" => mods.push("ALT".into()),
            _ => rest.push(k),
        }
    }
    // (another main key: as it's pressed, by what's on the keys)
    let now = crate::mainkey::now();
    now.turn(&mut mods, &rest.join(" + "));
    let mods = mods.iter().map(|m| match now.marked(m) {
        "SUPER" => "Super",
        "CAPS" => "Caps Lock",
        "CTRL" => "Ctrl",
        "ALT" => "Alt",
        _ => "Shift",
    });
    let rest = rest
        .into_iter()
        .map(|k| match k.to_uppercase().as_str() {
            "RETURN" | "ENTER" => "Enter".into(),
            "SPACE" => "Space".into(),
            "TAB" => "Tab".into(),
            "ESCAPE" => "Esc".into(),
            u if u.chars().count() == 1 => u.to_string(),
            _ => {
                let mut c = k.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        });
    mods.map(String::from).chain(rest).collect()
}

/// The default keys (keymap.json's, for the tests and the view without settings)
fn default_keys(id: &str) -> Option<String> {
    Some(
        match id {
            "spotlight" => "$MOD + Space",
            "ws-move-2" => "$MOD + CTRL + ALT + 2",
            "overview" => "$MOD + Tab",
            "control-center" => "$MOD + ALT + C",
            "notifications" => "$MOD + N",
            "circle-search" => "$MOD + SHIFT + Space",
            "sidebar" => "$MOD + A",
            _ => return None,
        }
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(state: &str, step: usize, done: bool) -> Value {
        json!({"tour": {"state": state, "step": step, "done": done}})
    }

    #[test]
    fn off_by_default_and_once_done() {
        assert_eq!(Tour::from_settings(&json!({}), true).stage, Stage::Off);
        assert_eq!(Tour::from_settings(&cfg("later", 2, true), true).stage, Stage::Off);
        assert!(!Tour::default().card() && !Tour::default().guiding());
    }

    #[test]
    fn the_card_then_the_island_task_by_task_counting_each() {
        let mut t = Tour::default();
        t.start();
        // (the look was picked in the card: 1 of 4 done, the app's card)
        assert_eq!((t.stage, t.task_now(), t.progress()), (Stage::Intro, Task::Apps, 1));
        assert!(t.card() && !t.guiding());
        assert_eq!(t.view()["preview"], json!(["Super", "Space"]));
        // (nothing counts on a card)
        assert_eq!(t.event(Goal::SearchOpened), Outcome::None);
        t.go();
        assert!(t.guiding() && !t.card(), "the island guides, no blur");
        assert_eq!(t.view()["label"], "Tour, 2 of 4: Open an app. Open Search: press these together.");
        assert_eq!(t.view()["bind"], "spotlight", "the shortcut the guide takes over while it waits");
        assert_eq!(t.event(Goal::SearchOpened), Outcome::Goal);
        assert_eq!(t.event(Goal::SearchOpened), Outcome::None, "once");
        assert_eq!(t.app_goal(), Some(Goal::AppOpened));
        let v = t.view_with(&|id| default_keys(id), ["Dolphin", "Firefox"]);
        assert_eq!((v["line"].as_str().unwrap(), v["hint"].as_str().unwrap(), v["bind"].as_str().unwrap()), ("Type its name, then press Enter:", "Dolphin", ""));
        assert_eq!(t.event(Goal::AppOpened), Outcome::Cheer(Task::Apps));
        assert_eq!(t.progress(), 2);
        // the tip, on the card
        t.advance();
        assert_eq!((t.stage, t.card()), (Stage::Tip, true));
        assert_eq!(t.view()["cardTitle"], "Search does more");
        assert_eq!(t.view()["tips"][1], json!({"try": "5 km in miles", "get": "3.11 miles"}));
        assert_eq!(t.saved().step, Task::Spaces.index(), "a restart on the tip goes on");
        t.next();
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Spaces));
        t.go();
        let v = t.view_with(&|id| default_keys(id), ["Dolphin", "Firefox"]);
        assert_eq!((v["keys"].clone(), v["hint"].as_str().unwrap()), (json!(["Super", "Space"]), "Firefox"));
        assert_eq!(t.app_goal(), Some(Goal::SecondApp));
        assert_eq!(t.event(Goal::SecondApp), Outcome::Goal);
        assert_eq!(t.view()["keys"], json!(["Super", "Ctrl", "Alt", "2"]));
        // (either order: the Overview first, then the window sent)
        assert_eq!(t.event(Goal::OverviewOpened), Outcome::Goal);
        assert_eq!(t.view()["line"], "Send this window to a space of its own.");
        assert_eq!(t.event(Goal::MovedToSpace), Outcome::Cheer(Task::Spaces));
        t.advance();
        assert_eq!(t.view()["cardTitle"], "Spaces, your way");
        t.next();
        t.go();
        assert_eq!(t.view()["beside"], json!(["controlCenter", "notificationCenter"]), "beside those panels while they're open");
        assert_eq!(t.event(Goal::NotificationsOpened), Outcome::Goal);
        assert_eq!(t.event(Goal::ControlOpened), Outcome::Cheer(Task::Desk));
        assert_eq!(t.progress(), 4);
        t.advance();
        assert_eq!(t.stage, Stage::Tip);
        t.next();
        // no finale card: straight to the end
        assert_eq!(t.stage, Stage::Ending(End::Done));
        assert!(t.done && t.card());
        assert!(t.view()["more"].as_bool().unwrap(), "the end card's small link");
        assert_eq!(t.saved(), Saved { state: "off", step: Task::Desk.index(), done: true });
        t.ended();
        assert_eq!(t.stage, Stage::Off);
    }

    #[test]
    fn show_me_more_from_the_end_then_the_extras_skippable() {
        let mut t = Tour { stage: Stage::Ending(End::Done), task: Task::Desk.index(), done: true, ..Tour::default() };
        t.more();
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Circle));
        assert_eq!(t.progress(), MAIN, "the extras aren't counted");
        t.go();
        assert_eq!(t.event(Goal::Circled), Outcome::Cheer(Task::Circle));
        t.advance();
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Sidebar));
        t.skip();
        assert_eq!(t.stage, Stage::Ending(End::Done));
        assert!(!t.view()["more"].as_bool().unwrap(), "offered once");
        // (a main task can't be skipped)
        let mut m = Tour { stage: Stage::Task, task: Task::Apps.index(), ..Tour::default() };
        m.skip();
        assert_eq!(m.stage, Stage::Task);
        // stopped among the extras: just the end
        let mut x = Tour { stage: Stage::Task, task: Task::Circle.index(), done: true, ..Tour::default() };
        x.stop();
        assert_eq!(x.stage, Stage::Ending(End::Done));
    }

    #[test]
    fn stop_then_resume_at_the_same_task() {
        let mut t = Tour { stage: Stage::Task, task: Task::Spaces.index(), got: 1, ..Tour::default() };
        t.stop();
        assert_eq!(t.stage, Stage::Ending(End::Stopped));
        assert_eq!(t.saved(), Saved { state: "later", step: Task::Spaces.index(), done: false });
        let mut t = Tour::from_settings(&cfg("later", Task::Spaces.index(), false), true);
        assert_eq!(t.stage, Stage::Resume);
        assert!(t.card());
        assert_eq!(t.view()["cardText"], "Pick up where you left off: Windows and spaces.");
        t.resume();
        assert_eq!((t.stage, t.task_now(), t.got), (Stage::Intro, Task::Spaces, 0));
        // stopped while celebrating or on the tip: the next one waits
        let mut c = Tour { stage: Stage::Task, task: Task::Apps.index(), ..Tour::default() };
        c.event(Goal::SearchOpened);
        c.event(Goal::AppOpened);
        c.stop();
        assert_eq!((c.stage, c.saved().step), (Stage::Ending(End::Stopped), Task::Spaces.index()));
        // stopped on the last tip: that's done
        let mut d = Tour { stage: Stage::Tip, task: Task::Desk.index(), ..Tour::default() };
        d.stop();
        assert_eq!(d.stage, Stage::Ending(End::Done));
    }

    #[test]
    fn a_restart_carries_on_at_the_tasks_card() {
        let t = Tour::from_settings(&cfg("running", Task::Desk.index(), false), false);
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Desk));
        assert_eq!(Tour::from_settings(&cfg("running", 99, false), false).task_now(), Task::Sidebar, "out of range: the last");
        assert_eq!(Tour::from_settings(&cfg("running", 0, false), false).task_now(), Task::Apps, "the look is the card's");
    }

    #[test]
    fn nothing_brings_onboarding_back_at_every_login() {
        // a login: the tour as saved, offered or not, then what's saved while
        // the offer is up (the machine may go off right there)
        let login = |s: &Saved| {
            let t = Tour::from_settings(&cfg(s.state, s.step, s.done), true);
            (t.stage == Stage::Resume, t)
        };
        // left at any stage of any task: offered at one login at most
        for task in Task::Apps.index()..=Task::Desk.index() {
            for stage in [Stage::Intro, Stage::Task, Stage::Cheer, Stage::Tip] {
                for stopped in [false, true] {
                    let mut t = Tour { stage, task, ..Tour::default() };
                    if stopped {
                        t.stop();
                    }
                    let (_, first) = login(&t.saved());
                    let mut not_now = first.clone();
                    not_now.stop();
                    for after in [first.saved(), not_now.saved()] {
                        assert!(!login(&after).0, "{stage:?} of {task}, stopped {stopped}: offered again");
                    }
                }
            }
        }
        // taken again after finishing it, or its extras, and cut off: over
        for task in 0..TASKS.len() {
            for stage in [Stage::Intro, Stage::Task, Stage::Cheer, Stage::Tip] {
                let (offered, t) = login(&Tour { stage, task, done: true, ..Tour::default() }.saved());
                assert!(!offered && t.stage == Stage::Off && t.saved().state == "off", "{stage:?} of {task}, done before");
            }
        }
        // installs that were asked at every login: not once more
        assert!(!login(&Saved { state: "paused", step: 1, done: false }).0);
        // a restart in the session, waiting for the next login: still waiting
        let t = Tour::from_settings(&cfg("later", 2, false), false);
        assert!(t.paused);
    }

    #[test]
    fn start_using_is_a_no() {
        let mut t = Tour::default();
        t.start_using();
        assert_eq!(t.stage, Stage::Ending(End::Later));
        assert_eq!(t.saved(), Saved { state: "off", step: Task::Apps.index(), done: false });
    }

    fn keymap() -> Value {
        json!([
            {"id": "spotlight", "keys": "$MOD + Space", "action": {"shell": "spotlight", "release": "spotlightRelease"}},
            {"id": "sidebar", "keys": "$MOD + A", "action": {"shell": "sidebar"}},
            {"id": "sidebar-b", "keys": "$MOD + B", "action": {"shell": "sidebar"}},
            {"id": "ws-move-2", "keys": "$MOD + CTRL + ALT + 2", "action": {"space": "move", "n": 2}},
        ])
    }

    #[test]
    fn a_rebound_key_shows_in_the_guide_and_the_card() {
        let user = json!({"keybinds": {"spotlight": {"keys": "$MOD + ALT + K"}, "ws-move-2": {"keys": "$MOD + SHIFT + M"}}});
        let k = |id: &str| bound_keys(&keymap(), &user, id);
        let mut t = Tour { stage: Stage::Intro, task: Task::Apps.index(), ..Tour::default() };
        assert_eq!(t.view_with(&k, ["Files", "Terminal"])["preview"], json!(["Super", "Alt", "K"]));
        t.go();
        assert_eq!(t.view_with(&k, ["Files", "Terminal"])["keys"], json!(["Super", "Alt", "K"]));
        let t = Tour { stage: Stage::Task, task: Task::Spaces.index(), got: 1, ..Tour::default() };
        assert_eq!(t.view_with(&k, ["Files", "Terminal"])["keys"], json!(["Super", "Shift", "M"]));
    }

    #[test]
    fn unbound_the_guide_says_so_and_offers_a_button() {
        let user = json!({"keybinds": {"spotlight": {"disabled": true}}});
        assert_eq!(bound_keys(&keymap(), &user, "spotlight"), None);
        let t = Tour { stage: Stage::Task, task: Task::Apps.index(), ..Tour::default() };
        let v = t.view_with(&|id| bound_keys(&keymap(), &user, id), ["Files", "Terminal"]);
        assert_eq!(v["keys"], json!([]));
        assert_eq!(v["bind"], "", "nothing to take over");
        assert_eq!(v["line"], "Open Search. There's no shortcut for it now, so use the button.");
        assert_eq!(v["action"]["act"], "open:spotlight");
        let mine = json!({"keybinds": {"spotlight": {"disabled": true}}, "shortcuts": [{"id": "u1", "keys": "$MOD + F", "action": {"shell": "spotlight"}}]});
        assert_eq!(bound_keys(&keymap(), &mine, "spotlight").as_deref(), Some("$MOD + F"));
        let off = json!({"keybinds": {"sidebar": {"disabled": true}}});
        assert_eq!(bound_keys(&keymap(), &off, "sidebar").as_deref(), Some("$MOD + B"));
        let old = json!({"keybinds": {"ws-move-2": {"keys": "$MOD + SHIFT + 2"}}});
        assert_eq!(bound_keys(&keymap(), &old, "ws-move-2").as_deref(), Some("$MOD + CTRL + ALT + 2"));
        assert_eq!(bound_keys(&Value::Null, &json!({}), "overview").as_deref(), Some("$MOD + Tab"));
        assert_eq!(caps_of("SUPER+return"), vec!["Super", "Enter"]);
    }

    #[test]
    fn the_goals_by_name_and_panel() {
        assert_eq!(Goal::from_id("movedToSpace"), Some(Goal::MovedToSpace));
        assert_eq!(Goal::from_id("secondApp"), Some(Goal::SecondApp));
        assert_eq!(Goal::from_id("nope"), None);
        assert_eq!(Goal::of_panel("notificationCenter"), Some(Goal::NotificationsOpened));
        assert_eq!(Goal::of_panel("missionControl"), Some(Goal::OverviewOpened));
        assert_eq!(Goal::of_panel("launchpad"), None);
        for t in TASKS {
            for g in t.goals() {
                assert!(!t.words(*g).line.is_empty());
            }
        }
        assert_eq!(Tour { stage: Stage::Task, task: Task::Desk.index(), ..Tour::default() }.app_goal(), None);
    }
}
