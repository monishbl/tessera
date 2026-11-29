//! The first-time tour, after the welcome's card (29 Nov, second design:
//! "one card, start to finish"). The card is the welcome's: hello, the look
//! and light or dark, a wallpaper, What Tessera offers, then Start using or
//! Take a tour. The tour goes on in the same card: each task is introduced
//! there, then the card shrinks up into the island, the blur lifts, and the
//! task is done on the real desktop with the island as the guide (the
//! task, its keys as they're bound, "2 of 4"); done, the island celebrates
//! and grows back into the card for the next one. The blur is up only while
//! the card is.
//!
//! The look picked in the card is the first task (done before the tour
//! starts). Then: Search and a sum; a window sent to another space and the
//! Overview; Control Center and Notification Center. The finale offers two
//! more, skippable: Circle to Search and the sidebar.
//!
//! Every goal is done only by what the shell says happened (host shell
//! tour.rs): never a timer. Plain logic here, every transition tested.
//! Settings:
//!   tour.state  "off" | "running" (a restart carries on, at the task's card)
//!               | "paused" (offered at the next login, at tour.step)
//!   tour.step   the task it's on (TASKS' index)
//!   tour.done   finished once

use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    Looks,
    Search,
    Windows,
    Desk,
    Finale,
    Circle,
    Sidebar,
}

pub const TASKS: [Task; 7] = [Task::Looks, Task::Search, Task::Windows, Task::Desk, Task::Finale, Task::Circle, Task::Sidebar];

/// The tasks counted in "2 of 4" (the extras aren't)
pub const MAIN: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Goal {
    LookPicked,
    SearchOpened,
    Calculated,
    MovedToSpace,
    OverviewOpened,
    ControlOpened,
    NotificationsOpened,
    Circled,
    SidebarOpened,
}

const ALL_GOALS: [Goal; 9] = [
    Goal::LookPicked,
    Goal::SearchOpened,
    Goal::Calculated,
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
            Goal::Calculated => "calculated",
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
    /// Goals this one can't happen without (a sum shows only in Search)
    fn implies(self) -> &'static [Goal] {
        match self {
            Goal::Calculated => &[Goal::SearchOpened],
            _ => &[],
        }
    }
}

/// A goal's words in the island: what to do, the shortcut's id in
/// hypr/tessera/keymap.json (shown as it's bound now: bound_keys), what to
/// type, the button when nothing is bound to it
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Words {
    pub line: &'static str,
    pub bind: &'static str,
    pub hint: &'static str,
    pub instead: Option<(&'static str, &'static str)>,
}

const fn w(line: &'static str, bind: &'static str, instead: (&'static str, &'static str)) -> Words {
    Words { line, bind, hint: "", instead: Some(instead) }
}

impl Task {
    pub fn index(self) -> usize {
        TASKS.iter().position(|t| *t == self).unwrap_or(0)
    }
    pub fn id(self) -> &'static str {
        match self {
            Task::Looks => "looks",
            Task::Search => "search",
            Task::Windows => "windows",
            Task::Desk => "desk",
            Task::Finale => "finale",
            Task::Circle => "circle",
            Task::Sidebar => "sidebar",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Task::Looks => "Make it yours",
            Task::Search => "Find anything",
            Task::Windows => "Windows and spaces",
            Task::Desk => "Control Center and notifications",
            Task::Finale => "You're all set",
            Task::Circle => "Circle to Search",
            Task::Sidebar => "The sidebar",
        }
    }
    /// What the card says before the task (it then shrinks into the island)
    pub fn intro(self) -> &'static str {
        match self {
            Task::Looks => "You picked your look. You can change it any time in Settings.",
            Task::Search => "Search finds apps, files and settings, and answers sums as you type. Try it on the real desktop: the island will guide you.",
            Task::Windows => "Spaces keep your windows apart, and come and go as you use them. Send a window to a space of its own, then see them all at once in the Overview.",
            Task::Desk => "Wi-Fi, sound and brightness live in Control Center; everything new lands in Notification Center. Open each once.",
            Task::Finale => "Search, spaces, Control Center and notifications: you know your way around.",
            Task::Circle => "Circle anything on your screen to look it up, copy its text or translate it.",
            Task::Sidebar => "Chats with the assistant, translation and more, one shortcut away.",
        }
    }
    pub fn goals(self) -> &'static [Goal] {
        match self {
            Task::Looks => &[Goal::LookPicked],
            Task::Search => &[Goal::SearchOpened, Goal::Calculated],
            Task::Windows => &[Goal::MovedToSpace, Goal::OverviewOpened],
            Task::Desk => &[Goal::ControlOpened, Goal::NotificationsOpened],
            Task::Finale => &[],
            Task::Circle => &[Goal::Circled],
            Task::Sidebar => &[Goal::SidebarOpened],
        }
    }
    pub fn words(self, g: Goal) -> Words {
        match g {
            Goal::LookPicked => Words { line: "Pick a look.", bind: "", hint: "", instead: None },
            Goal::SearchOpened => w("Open Search: press these together.", "spotlight", ("Open Search", "open:spotlight")),
            Goal::Calculated => Words { line: "Search does sums too. Type this:", bind: "", hint: "12*7+5", instead: None },
            Goal::MovedToSpace => w("Send a window to space 2 of its own (open an app first if none is open).", "ws-move-2", ("Send it to space 2", "move2")),
            Goal::OverviewOpened => w("Now see every space at once.", "overview", ("Open the Overview", "open:overview")),
            Goal::ControlOpened => w("Open Control Center.", "control-center", ("Open Control Center", "open:controlCenter")),
            Goal::NotificationsOpened => w("Open Notification Center.", "notifications", ("Open Notification Center", "open:notificationCenter")),
            Goal::Circled => w("Open Circle to Search, then circle anything.", "circle-search", ("Circle to Search", "circle")),
            Goal::SidebarOpened => w("Open the sidebar.", "sidebar", ("Open the sidebar", "open:sidebar")),
        }
    }
    /// The celebration's words, leading on
    pub fn cheer(self) -> &'static str {
        match self {
            Task::Looks => "Looking good.",
            Task::Search => "89. Apps, files and answers, one shortcut away.",
            Task::Windows => "Every space in one view.",
            Task::Desk => "That's the everyday switches and everything new.",
            Task::Finale => "",
            Task::Circle => "Nice circle.",
            Task::Sidebar => "That's the sidebar.",
        }
    }
    pub fn extra(self) -> bool {
        matches!(self, Task::Circle | Task::Sidebar)
    }
    /// Where the island's guide sits while the task runs: docked at the top
    /// centre, or out beside the panels at the top right (Control Center and
    /// Notification Center open there: never under or over them)
    pub fn place(self) -> &'static str {
        if self == Task::Desk { "right" } else { "dock" }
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
            End::Later => "Take the tour any time. We'll remind you next time.",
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
    /// the island celebrates, then grows back into the card
    Cheer,
    /// the card: all set (Show me more, Finish)
    Finale,
    /// the card shrinks and fades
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
    /// the extras were offered and done or skipped (the finale doesn't offer them again)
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
    /// At the shell's start: running carries on at the task's card; paused
    /// is offered (Resume, only at a login: the service decides)
    pub fn from_settings(cfg: &Value) -> Tour {
        let t = &cfg["tour"];
        let state = t["state"].as_str().unwrap_or("off");
        let task = clamp_task(t["step"].as_u64().unwrap_or(1) as usize);
        let done = t["done"].as_bool().unwrap_or(false);
        let mut tour = Tour { task, done, paused: state == "paused", ..Tour::default() };
        tour.stage = match state {
            "running" if TASKS[task] == Task::Finale => Stage::Finale,
            "running" => Stage::Intro,
            "paused" if !done => Stage::Resume,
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
        matches!(self.stage, Stage::Resume | Stage::Intro | Stage::Finale | Stage::Ending(_))
    }

    /// The island is the guide (no blur)
    pub fn guiding(&self) -> bool {
        matches!(self.stage, Stage::Task | Stage::Cheer)
    }

    /// Take a tour (the card's choice, Settings → About): the look was
    /// picked in the card, so the first task done, Search next
    pub fn start(&mut self) {
        *self = Tour { stage: Stage::Intro, task: Task::Search.index(), done: self.done, ..Tour::default() };
    }

    /// Try it, on a task's card: the card goes into the island
    pub fn go(&mut self) {
        if self.stage == Stage::Intro {
            self.got = 0;
            self.stage = Stage::Task;
        }
    }

    /// Something happened. Any goal of the task counts, in any order (and
    /// what it implies); the task is done when they all are
    pub fn event(&mut self, g: Goal) -> Outcome {
        if self.stage != Stage::Task {
            return Outcome::None;
        }
        let task = self.task_now();
        let goals = task.goals();
        let Some(at) = goals.iter().position(|x| *x == g) else { return Outcome::None };
        let before = self.got;
        self.got |= 1 << at;
        for i in g.implies() {
            if let Some(j) = goals.iter().position(|x| x == i) {
                self.got |= 1 << j;
            }
        }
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

    /// After the celebration: the next task's card, or the finale's
    pub fn advance(&mut self) {
        if self.stage != Stage::Cheer {
            return;
        }
        self.next_after(self.task_now());
    }

    fn next_after(&mut self, t: Task) {
        self.got = 0;
        match t {
            Task::Desk | Task::Sidebar => {
                if t == Task::Sidebar {
                    self.more_done = true;
                }
                self.task = Task::Finale.index();
                self.stage = Stage::Finale;
            }
            Task::Circle => {
                self.task = Task::Sidebar.index();
                self.stage = Stage::Intro;
            }
            _ => {
                self.task = clamp_task(self.task + 1);
                self.stage = if self.task_now() == Task::Finale { Stage::Finale } else { Stage::Intro };
            }
        }
    }

    /// Show me more, on the finale: the extras
    pub fn more(&mut self) {
        if self.stage == Stage::Finale && !self.more_done {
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
        if self.stage == Stage::Cheer {
            let t = self.task_now();
            self.next_after(t);
        }
        self.got = 0;
        // (stopped among the extras or at the finale: what's left is the finale)
        if self.task_now().extra() {
            self.task = Task::Finale.index();
        }
        self.paused = true;
        self.stage = Stage::Ending(End::Stopped);
    }

    pub fn resume(&mut self) {
        if self.stage == Stage::Resume {
            self.paused = false;
            self.got = 0;
            self.stage = if self.task_now() == Task::Finale { Stage::Finale } else { Stage::Intro };
        }
    }

    /// Start using, at the card's choice
    pub fn start_using(&mut self) {
        let done = self.done;
        *self = Tour { stage: Stage::Ending(End::Later), task: Task::Search.index(), done, paused: !done, ..Tour::default() };
    }

    pub fn finish(&mut self) {
        if self.stage == Stage::Finale {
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
            Stage::Intro | Stage::Task | Stage::Cheer | Stage::Finale => "running",
            _ if self.done => "off",
            Stage::Resume => "paused",
            _ if self.paused => "paused",
            _ => "off",
        };
        // (celebrating: what comes next is where a restart picks up)
        let step = if self.stage == Stage::Cheer {
            let mut t = self.clone();
            t.advance();
            t.task
        } else {
            self.task
        };
        Saved { state, step, done: self.done }
    }

    /// The main tasks done (the look always, then each one celebrated)
    pub fn progress(&self) -> usize {
        let t = self.task_now();
        if t.extra() || t == Task::Finale {
            return MAIN;
        }
        let before = t.index();
        (before + usize::from(self.stage == Stage::Cheer)).min(MAIN)
    }

    /// The view without settings (the shortcuts' defaults: tests)
    pub fn view(&self) -> Value {
        self.view_with(&|id| default_keys(id))
    }

    /// The state the card and the island draw (`tour` in the shell's state)
    pub fn view_with(&self, keys: &dyn Fn(&str) -> Option<String>) -> Value {
        let task = self.task_now();
        let stage = match self.stage {
            Stage::Off => "",
            Stage::Resume => "resume",
            Stage::Intro => "intro",
            Stage::Task => "task",
            Stage::Cheer => "cheer",
            Stage::Finale => "finale",
            Stage::Ending(_) => "ending",
        };
        // the island's words: the goal now, its keys as bound (or a button)
        let (mut line, mut caps, mut hint, mut action) = (String::new(), Vec::new(), "", Value::Null);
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
                }
                hint = wd.hint;
            }
        } else if self.stage == Stage::Cheer {
            line = task.cheer().to_string();
        }
        // the card's words
        let (card_title, card_text) = match self.stage {
            Stage::Resume => ("Welcome back".to_string(), format!("Pick up where you left off: {}.", task.title())),
            Stage::Intro | Stage::Finale => (task.title().to_string(), task.intro().to_string()),
            _ => (String::new(), String::new()),
        };
        // the card's preview of the task's first keys
        let preview: Vec<String> = if self.stage == Stage::Intro {
            task.goals().first().map(|g| task.words(*g)).and_then(|wd| if wd.bind.is_empty() { None } else { keys(wd.bind) }).map(|k| caps_of(&k)).unwrap_or_default()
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
            "place": task.place(),
            "title": task.title(),
            "line": line,
            "keys": caps,
            "hint": hint,
            "action": action,
            "progress": progress,
            "total": MAIN,
            "cardTitle": card_title,
            "cardText": card_text,
            "preview": preview,
            "more": self.stage == Stage::Finale && !self.more_done,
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
    keys.split('+')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| match k.to_uppercase().as_str() {
            "$MOD" | "SUPER" | "MOD4" | "WIN" => "Super".to_string(),
            "SHIFT" => "Shift".into(),
            "CTRL" | "CONTROL" => "Ctrl".into(),
            "ALT" | "MOD1" => "Alt".into(),
            "RETURN" | "ENTER" => "Enter".into(),
            "SPACE" => "Space".into(),
            "TAB" => "Tab".into(),
            "ESCAPE" => "Esc".into(),
            u if u.chars().count() == 1 => u.to_string(),
            _ => {
                let mut c = k.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        })
        .collect()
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
        assert_eq!(Tour::from_settings(&json!({})).stage, Stage::Off);
        assert_eq!(Tour::from_settings(&cfg("paused", 2, true)).stage, Stage::Off);
        assert!(!Tour::default().card() && !Tour::default().guiding());
    }

    #[test]
    fn the_card_then_the_island_task_by_task_counting_each() {
        let mut t = Tour::default();
        t.start();
        // (the look was picked in the card: 1 of 4 done, Search's card)
        assert_eq!((t.stage, t.task_now(), t.progress()), (Stage::Intro, Task::Search, 1));
        assert!(t.card() && !t.guiding());
        assert_eq!(t.view()["preview"], json!(["Super", "Space"]));
        // (nothing counts on a card)
        assert_eq!(t.event(Goal::SearchOpened), Outcome::None);
        t.go();
        assert!(t.guiding() && !t.card(), "the island guides, no blur");
        assert_eq!(t.view()["label"], "Tour, 2 of 4: Find anything. Open Search: press these together.");
        assert_eq!(t.event(Goal::SearchOpened), Outcome::Goal);
        assert_eq!(t.event(Goal::SearchOpened), Outcome::None, "once");
        assert_eq!(t.view()["hint"], "12*7+5");
        assert_eq!(t.event(Goal::Calculated), Outcome::Cheer(Task::Search));
        assert_eq!(t.progress(), 2);
        assert_eq!(t.saved().step, Task::Windows.index(), "a restart while celebrating goes on");
        t.advance();
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Windows));
        t.go();
        assert_eq!(t.view()["keys"], json!(["Super", "Ctrl", "Alt", "2"]));
        // (either order: the Overview first, then the window sent)
        assert_eq!(t.event(Goal::OverviewOpened), Outcome::Goal);
        assert_eq!(t.view()["line"], "Send a window to space 2 of its own (open an app first if none is open).");
        assert_eq!(t.event(Goal::MovedToSpace), Outcome::Cheer(Task::Windows));
        t.advance();
        t.go();
        assert_eq!(t.view()["place"], "right", "beside the panels at the top right");
        assert_eq!(t.event(Goal::NotificationsOpened), Outcome::Goal);
        assert_eq!(t.event(Goal::ControlOpened), Outcome::Cheer(Task::Desk));
        assert_eq!(t.progress(), 4);
        t.advance();
        assert_eq!(t.stage, Stage::Finale);
        assert!(t.view()["more"].as_bool().unwrap());
        t.finish();
        assert_eq!(t.stage, Stage::Ending(End::Done));
        assert!(t.done && t.card());
        assert_eq!(t.saved(), Saved { state: "off", step: Task::Finale.index(), done: true });
        t.ended();
        assert_eq!(t.stage, Stage::Off);
    }

    #[test]
    fn show_me_more_then_the_extras_skippable() {
        let mut t = Tour { stage: Stage::Finale, task: Task::Finale.index(), ..Tour::default() };
        t.more();
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Circle));
        assert_eq!(t.progress(), MAIN, "the extras aren't counted");
        t.go();
        assert_eq!(t.event(Goal::Circled), Outcome::Cheer(Task::Circle));
        t.advance();
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Sidebar));
        t.skip();
        assert_eq!(t.stage, Stage::Finale);
        assert!(!t.view()["more"].as_bool().unwrap(), "offered once");
        // (a main task can't be skipped)
        let mut m = Tour { stage: Stage::Task, task: Task::Search.index(), ..Tour::default() };
        m.skip();
        assert_eq!(m.stage, Stage::Task);
    }

    #[test]
    fn stop_then_resume_at_the_same_task() {
        let mut t = Tour { stage: Stage::Task, task: Task::Windows.index(), got: 1, ..Tour::default() };
        t.stop();
        assert_eq!(t.stage, Stage::Ending(End::Stopped));
        assert_eq!(t.saved(), Saved { state: "paused", step: Task::Windows.index(), done: false });
        let mut t = Tour::from_settings(&cfg("paused", Task::Windows.index(), false));
        assert_eq!(t.stage, Stage::Resume);
        assert!(t.card());
        assert_eq!(t.view()["cardText"], "Pick up where you left off: Windows and spaces.");
        t.resume();
        assert_eq!((t.stage, t.task_now(), t.got), (Stage::Intro, Task::Windows, 0));
        // stopped while celebrating: the next one waits
        let mut c = Tour { stage: Stage::Task, task: Task::Search.index(), ..Tour::default() };
        c.go();
        c.event(Goal::Calculated);
        c.stop();
        assert_eq!(c.saved().step, Task::Windows.index());
        // among the extras: the finale waits
        let mut x = Tour { stage: Stage::Intro, task: Task::Circle.index(), ..Tour::default() };
        x.stop();
        assert_eq!(x.saved().step, Task::Finale.index());
    }

    #[test]
    fn a_restart_carries_on_at_the_tasks_card() {
        let t = Tour::from_settings(&cfg("running", Task::Desk.index(), false));
        assert_eq!((t.stage, t.task_now()), (Stage::Intro, Task::Desk));
        let t = Tour::from_settings(&cfg("running", Task::Finale.index(), false));
        assert_eq!(t.stage, Stage::Finale);
        assert_eq!(Tour::from_settings(&cfg("running", 99, false)).task_now(), Task::Sidebar, "out of range: the last");
        assert_eq!(Tour::from_settings(&cfg("running", 0, false)).task_now(), Task::Search, "the look is the card's");
    }

    #[test]
    fn start_using_offers_it_next_time() {
        let mut t = Tour::default();
        t.start_using();
        assert_eq!(t.stage, Stage::Ending(End::Later));
        assert_eq!(t.saved(), Saved { state: "paused", step: Task::Search.index(), done: false });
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
        let mut t = Tour { stage: Stage::Intro, task: Task::Search.index(), ..Tour::default() };
        assert_eq!(t.view_with(&k)["preview"], json!(["Super", "Alt", "K"]));
        t.go();
        assert_eq!(t.view_with(&k)["keys"], json!(["Super", "Alt", "K"]));
        let t = Tour { stage: Stage::Task, task: Task::Windows.index(), ..Tour::default() };
        assert_eq!(t.view_with(&k)["keys"], json!(["Super", "Shift", "M"]));
    }

    #[test]
    fn unbound_the_guide_says_so_and_offers_a_button() {
        let user = json!({"keybinds": {"spotlight": {"disabled": true}}});
        assert_eq!(bound_keys(&keymap(), &user, "spotlight"), None);
        let t = Tour { stage: Stage::Task, task: Task::Search.index(), ..Tour::default() };
        let v = t.view_with(&|id| bound_keys(&keymap(), &user, id));
        assert_eq!(v["keys"], json!([]));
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
        assert_eq!(Goal::from_id("nope"), None);
        assert_eq!(Goal::of_panel("notificationCenter"), Some(Goal::NotificationsOpened));
        assert_eq!(Goal::of_panel("missionControl"), Some(Goal::OverviewOpened));
        assert_eq!(Goal::of_panel("launchpad"), None);
        for t in TASKS {
            for g in t.goals() {
                assert!(!t.words(*g).line.is_empty());
            }
        }
    }
}
