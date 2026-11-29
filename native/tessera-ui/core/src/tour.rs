//! The first-time tour: one short story told by the island, on the real
//! desktop behind a blurred scene (the welcome surface draws it; the host's
//! Tour service, host/shell/src/tour.rs, runs it). Each task is a few goals,
//! and each goal is done only when the shell itself says so: a look
//! switched, Search open and a calculation shown, a window moved to another
//! space, Control Center open and something in it changed, a circle drawn,
//! Notification Center and the sidebar opened. Nothing here waits on a
//! timer, and there is no Skip: "Stop for now" puts it away until the next
//! login, at the same task.
//!
//! Plain logic only (the settings it keeps, the words it shows, what each
//! event does), so every transition is tested here. Settings:
//!   tour.state  "off" | "running" (on now; a shell restart, such as a look
//!               switch, carries straight on) | "paused" (offered again at
//!               the next login, at tour.step)
//!   tour.step   the task it's on (0 = Looks)
//!   tour.done   finished once (never offered again; Settings → About can
//!               still start it)
//!   tour.look   the look when the Looks task began (a restart into the
//!               other look completes it)

use serde_json::{json, Value};

/// The tasks, in the story's order
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    Looks,
    Search,
    Windows,
    Control,
    Circle,
    Notifications,
    Finale,
}

pub const TASKS: [Task; 7] = [Task::Looks, Task::Search, Task::Windows, Task::Control, Task::Circle, Task::Notifications, Task::Finale];

/// The tasks that are done by doing something (the finale is the last screen)
pub const DOING: usize = 6;

/// What the shell says happened (the events the Tour service hears)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Goal {
    LookSwitched,
    SearchOpened,
    Calculated,
    AppOpened,
    MovedToSpace,
    OverviewOpened,
    ControlOpened,
    ControlChanged,
    Circled,
    NotificationsOpened,
    SidebarOpened,
}

impl Goal {
    pub fn id(self) -> &'static str {
        match self {
            Goal::LookSwitched => "lookSwitched",
            Goal::SearchOpened => "searchOpened",
            Goal::Calculated => "calculated",
            Goal::AppOpened => "appOpened",
            Goal::MovedToSpace => "movedToSpace",
            Goal::OverviewOpened => "overviewOpened",
            Goal::ControlOpened => "controlOpened",
            Goal::ControlChanged => "controlChanged",
            Goal::Circled => "circled",
            Goal::NotificationsOpened => "notificationsOpened",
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

const ALL_GOALS: [Goal; 11] = [
    Goal::LookSwitched,
    Goal::SearchOpened,
    Goal::Calculated,
    Goal::AppOpened,
    Goal::MovedToSpace,
    Goal::OverviewOpened,
    Goal::ControlOpened,
    Goal::ControlChanged,
    Goal::Circled,
    Goal::NotificationsOpened,
    Goal::SidebarOpened,
];

/// One goal's words: what to do, the keys to press (drawn as key caps),
/// something to type, a button that helps (its label and act)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Words {
    pub line: &'static str,
    /// the shortcut's id in hypr/tessera/keymap.json: the guide shows the
    /// keys it's bound to now (your changes in keybinds.json too), "" none
    pub bind: &'static str,
    pub hint: &'static str,
    pub action: Option<(&'static str, &'static str)>,
    /// the way without the keys, when nothing is bound to it (a button)
    pub instead: Option<(&'static str, &'static str)>,
}

const fn w(line: &'static str, bind: &'static str, instead: (&'static str, &'static str)) -> Words {
    Words { line, bind, hint: "", action: None, instead: Some(instead) }
}

/// The keys bound to a shortcut now, as Hyprland binds them
/// (keybinds.lua): your change in keybinds.json (`keybinds[id]`: other keys,
/// or `disabled`), else the default in keymap.json; if that one is off,
/// another default or a shortcut of your own with the same action. None:
/// nothing is bound to it. A saved change that still says a default's old
/// keys counts as no change (keybinds.lua OLD_DEFAULTS).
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
pub fn caps(keys: &str) -> Vec<String> {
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

impl Task {
    pub fn index(self) -> usize {
        TASKS.iter().position(|t| *t == self).unwrap_or(0)
    }
    pub fn id(self) -> &'static str {
        match self {
            Task::Looks => "looks",
            Task::Search => "search",
            Task::Windows => "windows",
            Task::Control => "control",
            Task::Circle => "circle",
            Task::Notifications => "notifications",
            Task::Finale => "finale",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Task::Looks => "Make it yours",
            Task::Search => "Find anything",
            Task::Windows => "Windows and spaces",
            Task::Control => "Control Center",
            Task::Circle => "Circle to Search",
            Task::Notifications => "Notifications and the sidebar",
            Task::Finale => "You're all set",
        }
    }
    pub fn goals(self) -> &'static [Goal] {
        match self {
            Task::Looks => &[Goal::LookSwitched],
            Task::Search => &[Goal::SearchOpened, Goal::Calculated],
            Task::Windows => &[Goal::AppOpened, Goal::MovedToSpace, Goal::OverviewOpened],
            Task::Control => &[Goal::ControlOpened, Goal::ControlChanged],
            Task::Circle => &[Goal::Circled],
            Task::Notifications => &[Goal::NotificationsOpened, Goal::SidebarOpened],
            Task::Finale => &[],
        }
    }
    /// The words for its goal `g` (the shortcuts are the defaults, hypr/tessera/keymap.json)
    pub fn words(self, g: usize) -> Words {
        match (self, g) {
            (Task::Looks, _) => Words { line: "Tessera comes in two looks. Open Appearance and try the other one.", bind: "", hint: "", action: Some(("Open Appearance", "appearance")), instead: None },
            (Task::Search, 0) => w("Open Search: press these together.", "spotlight", ("Open Search", "open:spotlight")),
            (Task::Search, _) => Words { line: "Search does maths too. Type this:", bind: "", hint: "12*7+5", action: None, instead: None },
            (Task::Windows, 0) => w("Open an app: a terminal.", "terminal", ("Open a terminal", "terminal")),
            (Task::Windows, 1) => w("Send it to space 2.", "ws-move-2", ("Send it to space 2", "move2")),
            (Task::Windows, _) => w("Now see every space at once.", "overview", ("Open the Overview", "open:overview")),
            (Task::Control, 0) => w("Open Control Center.", "control-center", ("Open Control Center", "open:controlCenter")),
            (Task::Control, _) => Words { line: "Change something: drag the brightness or flip a switch.", bind: "", hint: "", action: None, instead: None },
            (Task::Circle, _) => w("Open Circle to Search, then circle the picture.", "circle-search", ("Circle to Search", "circle")),
            (Task::Notifications, 0) => w("Open your notifications.", "notifications", ("Open notifications", "open:notificationCenter")),
            (Task::Notifications, _) => w("And the sidebar, for AI and tools.", "sidebar", ("Open the sidebar", "open:sidebar")),
            (Task::Finale, _) => Words { line: "Looks, Search, spaces, Control Center, Circle to Search and the sidebar. You know your way around.", bind: "", hint: "", action: Some(("Finish", "finish")), instead: None },
        }
    }
    /// The celebration's words, which lead into the next task
    pub fn cheer(self) -> &'static str {
        match self {
            Task::Looks => "Looking good. Now let's find things fast.",
            Task::Search => "89. Apps, files and answers, one shortcut away. Next, your windows.",
            Task::Windows => "Every space in one view. Now the switches you'll use every day.",
            Task::Control => "Done. Here's a trick for anything on your screen.",
            Task::Circle => "Nice circle. Last stop: where everything new lands.",
            Task::Notifications => "That's everything. One more thing…",
            Task::Finale => "",
        }
    }
    /// Shows the focused window through the blur (Settings, the app moved)
    pub fn shows_window(self) -> bool {
        matches!(self, Task::Looks | Task::Windows)
    }
}

/// How the scene ends (the blur shrinks to a card with Start using Tessera)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    /// the finale's Finish
    Done,
    /// Stop for now, or Later on the resume prompt
    Stopped,
    /// Start using at the welcome's choice (the tour is offered at the next login)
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
    /// no tour now
    Off,
    /// at login, after a stop: "Welcome back" (Continue or Later)
    Resume,
    /// a task, on its goal
    Task,
    /// a task just done: the island pops, chimes, the edge light bursts
    Cheer,
    /// the last screen (Finish)
    Finale,
    /// the blur shrinking to its card, then gone
    Ending(End),
}

/// What an event did (the service celebrates by it)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// nothing (not the goal now, or no tour)
    None,
    /// a goal done, the next one of the same task now
    Goal,
    /// the task done: celebrate, then `advance`
    Cheer(Task),
}

/// The settings it keeps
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
    pub goal: usize,
    /// finished once
    pub done: bool,
    /// paused: offered at the next login (Stop for now, Start using, Later)
    pub paused: bool,
}

impl Default for Tour {
    fn default() -> Self {
        Tour { stage: Stage::Off, task: 0, goal: 0, done: false, paused: false }
    }
}

impl Tour {
    /// At the shell's start, from the settings: `look_then` the look when
    /// the Looks task began, `look_now` the look now (a switch restarted
    /// the shell: that task is done)
    pub fn from_settings(cfg: &Value, look_now: &str) -> Tour {
        let t = &cfg["tour"];
        let state = t["state"].as_str().unwrap_or("off");
        let step = (t["step"].as_u64().unwrap_or(0) as usize).min(TASKS.len() - 1);
        let done = t["done"].as_bool().unwrap_or(false);
        let look_then = t["look"].as_str().unwrap_or("");
        let mut tour = Tour { stage: Stage::Off, task: step, goal: 0, done, paused: state == "paused" };
        match state {
            "running" => {
                tour.stage = if TASKS[step] == Task::Finale { Stage::Finale } else { Stage::Task };
                if TASKS[step] == Task::Looks && !look_then.is_empty() && look_then != look_now {
                    tour.stage = Stage::Cheer;
                }
            }
            "paused" if !done => tour.stage = Stage::Resume,
            _ => {}
        }
        tour
    }

    pub fn task_now(&self) -> Task {
        TASKS[self.task.min(TASKS.len() - 1)]
    }

    /// On now (the island is the guide and the scene is up)
    pub fn on(&self) -> bool {
        !matches!(self.stage, Stage::Off)
    }

    /// The scene's blur stays up (everything but Off; the ending shrinks it)
    pub fn scene(&self) -> bool {
        self.on()
    }

    /// The island is the guide
    pub fn guiding(&self) -> bool {
        matches!(self.stage, Stage::Resume | Stage::Task | Stage::Cheer | Stage::Finale)
    }

    /// Take a tour (the welcome's choice, or Settings → About): from the start
    pub fn start(&mut self) {
        *self = Tour { stage: Stage::Task, task: 0, goal: 0, done: self.done, paused: false };
    }

    /// Something happened. A goal later in the same task counts too (and
    /// the ones before it: typing the sum straight into Search that was
    /// already open); anything else is ignored
    pub fn event(&mut self, g: Goal) -> Outcome {
        if self.stage != Stage::Task {
            return Outcome::None;
        }
        let task = self.task_now();
        let goals = task.goals();
        let Some(at) = goals.iter().position(|x| *x == g) else { return Outcome::None };
        if at < self.goal {
            return Outcome::None;
        }
        self.goal = at + 1;
        if self.goal >= goals.len() {
            self.stage = Stage::Cheer;
            Outcome::Cheer(task)
        } else {
            Outcome::Goal
        }
    }

    /// After the celebration: the next task (or the finale)
    pub fn advance(&mut self) {
        if self.stage != Stage::Cheer {
            return;
        }
        self.task = (self.task + 1).min(TASKS.len() - 1);
        self.goal = 0;
        self.stage = if self.task_now() == Task::Finale { Stage::Finale } else { Stage::Task };
    }

    /// Stop for now (any task, the celebration, the finale): the ending,
    /// and it's offered again at the next login, at this task
    pub fn stop(&mut self) {
        if !self.guiding() {
            return;
        }
        // (stopped while celebrating: that task is done, the next one waits)
        if self.stage == Stage::Cheer {
            self.task = (self.task + 1).min(TASKS.len() - 1);
        }
        self.goal = 0;
        self.paused = true;
        self.stage = Stage::Ending(End::Stopped);
    }

    /// Continue, on the resume prompt: the same task, from its first goal
    pub fn resume(&mut self) {
        if self.stage != Stage::Resume {
            return;
        }
        self.paused = false;
        self.goal = 0;
        self.stage = if self.task_now() == Task::Finale { Stage::Finale } else { Stage::Task };
    }

    /// Start using, at the welcome's choice: the ending, the tour offered
    /// at the next login from the start
    pub fn start_using(&mut self) {
        if self.done {
            *self = Tour { stage: Stage::Ending(End::Later), done: true, ..Tour::default() };
            return;
        }
        *self = Tour { stage: Stage::Ending(End::Later), task: 0, goal: 0, done: false, paused: true };
    }

    /// Finish, on the finale
    pub fn finish(&mut self) {
        if self.stage != Stage::Finale {
            return;
        }
        self.done = true;
        self.paused = false;
        self.stage = Stage::Ending(End::Done);
    }

    /// The ending's card was put away (Start using Tessera): off
    pub fn ended(&mut self) {
        if matches!(self.stage, Stage::Ending(_)) {
            self.stage = Stage::Off;
        }
    }

    /// The settings for where it is
    pub fn saved(&self) -> Saved {
        let state = match self.stage {
            Stage::Task | Stage::Cheer | Stage::Finale => "running",
            _ if self.done => "off",
            _ if self.paused => "paused",
            Stage::Resume => "paused",
            _ => "off",
        };
        // (celebrating: the next task is where a restart picks up)
        let step = if self.stage == Stage::Cheer { (self.task + 1).min(TASKS.len() - 1) } else { self.task };
        Saved { state, step, done: self.done }
    }

    /// Tasks done, of the six that are done by doing (the progress dots)
    pub fn progress(&self) -> usize {
        let n = self.task.min(DOING);
        if self.stage == Stage::Cheer { (n + 1).min(DOING) } else { n }
    }

    /// The island guide's state (`tour` in the shell's state)
    /// The view with the shortcuts as they're bound by default only (tests)
    pub fn view(&self) -> Value {
        self.view_with(&|id| default_keys(id))
    }

    /// The island guide's state: `keys` says what a shortcut is bound to now
    /// (bound_keys), None when nothing is: then the guide says so and its
    /// button does it instead
    pub fn view_with(&self, keys: &dyn Fn(&str) -> Option<String>) -> Value {
        let task = self.task_now();
        let stage = match self.stage {
            Stage::Off => "",
            Stage::Resume => "resume",
            Stage::Task => "task",
            Stage::Cheer => "cheer",
            Stage::Finale => "finale",
            Stage::Ending(_) => "ending",
        };
        let words = task.words(self.goal);
        let (title, line, keys, hint, action) = match self.stage {
            Stage::Resume => ("Welcome back", format!("Pick up where you left off: {}.", task.title().to_lowercase()), vec![], "", json!({"label": "Continue", "act": "resume"})),
            Stage::Cheer => (task.title(), task.cheer().to_string(), vec![], "", Value::Null),
            Stage::Task | Stage::Finale => {
                let bound = if words.bind.is_empty() { None } else { keys(words.bind) };
                let unbound = !words.bind.is_empty() && bound.is_none();
                (
                    task.title(),
                    if unbound { format!("{} There's no shortcut for it now, so use the button.", words.line.split(':').next().unwrap_or(words.line).trim_end_matches('.').to_string() + ".") } else { words.line.to_string() },
                    bound.map(|k| caps(&k)).unwrap_or_default(),
                    words.hint,
                    if unbound { words.instead } else { words.action }.map_or(Value::Null, |(l, a)| json!({"label": l, "act": a})),
                )
            }
            _ => ("", String::new(), vec![], "", Value::Null),
        };
        // (the accessible line: the task, where it is, what to do)
        let label = if self.guiding() { format!("Tour, {} of {}: {}. {}", self.progress().min(DOING) + usize::from(self.stage == Stage::Task), DOING, title, line) } else { String::new() };
        let end = match self.stage {
            Stage::Ending(e) => json!({"kind": e.id(), "line": e.line()}),
            _ => Value::Null,
        };
        json!({
            "on": self.guiding(),
            "scene": self.scene(),
            "stage": stage,
            "task": task.id(),
            "index": self.task,
            "goal": self.goal,
            "goals": task.goals().len(),
            "progress": self.progress(),
            "total": DOING,
            "title": title,
            "line": line,
            "keys": keys,
            "hint": hint,
            "action": action,
            "window": task.shows_window() && self.stage == Stage::Task,
            "subject": task == Task::Circle && self.stage == Stage::Task,
            "end": end,
            "label": label,
        })
    }
}

/// The default keys (keymap.json's, for the tests and the view without settings)
fn default_keys(id: &str) -> Option<String> {
    Some(
        match id {
            "spotlight" => "$MOD + Space",
            "terminal" => "$MOD + Return",
            "ws-move-2" => "$MOD + CTRL + ALT + 2",
            "overview" => "$MOD + Tab",
            "control-center" => "$MOD + ALT + C",
            "circle-search" => "$MOD + SHIFT + Space",
            "notifications" => "$MOD + N",
            "sidebar" => "$MOD + A",
            _ => return None,
        }
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(state: &str, step: usize, done: bool, look: &str) -> Value {
        json!({"tour": {"state": state, "step": step, "done": done, "look": look}})
    }

    #[test]
    fn off_by_default_and_once_done() {
        let t = Tour::from_settings(&json!({}), "glass");
        assert_eq!(t.stage, Stage::Off);
        assert!(!t.on() && !t.scene());
        assert_eq!(t.saved(), Saved { state: "off", step: 0, done: false });
        let t = Tour::from_settings(&cfg("paused", 3, true, ""), "glass");
        assert_eq!(t.stage, Stage::Off, "finished: never offered again");
    }

    #[test]
    fn start_then_every_task_in_order_then_finish() {
        let mut t = Tour::default();
        t.start();
        assert_eq!((t.stage, t.task_now(), t.goal), (Stage::Task, Task::Looks, 0));
        assert_eq!(t.saved(), Saved { state: "running", step: 0, done: false });
        // (the wrong thing, or out of order: nothing)
        assert_eq!(t.event(Goal::Calculated), Outcome::None);
        assert_eq!(t.event(Goal::LookSwitched), Outcome::Cheer(Task::Looks));
        assert_eq!(t.stage, Stage::Cheer);
        assert_eq!(t.saved().step, 1, "a restart while celebrating goes on to Search");
        assert_eq!(t.progress(), 1);
        // (no events count while celebrating)
        assert_eq!(t.event(Goal::SearchOpened), Outcome::None);
        t.advance();
        assert_eq!((t.stage, t.task_now()), (Stage::Task, Task::Search));
        assert_eq!(t.event(Goal::SearchOpened), Outcome::Goal);
        assert_eq!(t.view()["hint"], "12*7+5");
        assert_eq!(t.event(Goal::SearchOpened), Outcome::None, "already done");
        assert_eq!(t.event(Goal::Calculated), Outcome::Cheer(Task::Search));
        t.advance();
        assert_eq!(t.task_now(), Task::Windows);
        assert!(t.view()["window"].as_bool().unwrap());
        assert_eq!(t.event(Goal::AppOpened), Outcome::Goal);
        assert_eq!(t.event(Goal::MovedToSpace), Outcome::Goal);
        assert_eq!(t.event(Goal::OverviewOpened), Outcome::Cheer(Task::Windows));
        t.advance();
        assert_eq!(t.event(Goal::ControlOpened), Outcome::Goal);
        assert_eq!(t.event(Goal::ControlChanged), Outcome::Cheer(Task::Control));
        t.advance();
        assert!(t.view()["subject"].as_bool().unwrap(), "a picture to circle");
        assert_eq!(t.event(Goal::Circled), Outcome::Cheer(Task::Circle));
        t.advance();
        assert_eq!(t.event(Goal::NotificationsOpened), Outcome::Goal);
        assert_eq!(t.event(Goal::SidebarOpened), Outcome::Cheer(Task::Notifications));
        assert_eq!(t.progress(), DOING);
        t.advance();
        assert_eq!(t.stage, Stage::Finale);
        assert_eq!(t.view()["action"]["act"], "finish");
        // (advance only after a celebration)
        t.advance();
        assert_eq!(t.stage, Stage::Finale);
        t.finish();
        assert_eq!(t.stage, Stage::Ending(End::Done));
        assert!(t.done && t.scene() && !t.guiding());
        assert_eq!(t.saved(), Saved { state: "off", step: 6, done: true });
        t.ended();
        assert_eq!(t.stage, Stage::Off);
    }

    #[test]
    fn a_later_goal_counts_for_the_ones_before_it() {
        let mut t = Tour { stage: Stage::Task, task: 1, ..Tour::default() };
        assert_eq!(t.event(Goal::Calculated), Outcome::Cheer(Task::Search));
    }

    #[test]
    fn stop_then_resume_at_the_same_task() {
        let mut t = Tour { stage: Stage::Task, task: 3, goal: 1, ..Tour::default() };
        t.stop();
        assert_eq!(t.stage, Stage::Ending(End::Stopped));
        assert_eq!(t.view()["end"]["line"], "We'll continue next time.");
        assert_eq!(t.saved(), Saved { state: "paused", step: 3, done: false });
        t.ended();
        // the next login
        let mut t = Tour::from_settings(&cfg("paused", 3, false, ""), "glass");
        assert_eq!(t.stage, Stage::Resume);
        assert!(t.guiding() && t.scene());
        assert_eq!(t.view()["line"], "Pick up where you left off: control center.");
        // (nothing counts on the prompt)
        assert_eq!(t.event(Goal::ControlOpened), Outcome::None);
        t.resume();
        assert_eq!((t.stage, t.task_now(), t.goal), (Stage::Task, Task::Control, 0));
        assert_eq!(t.saved().state, "running");
        // Later on the prompt: away again, still offered
        let mut t = Tour::from_settings(&cfg("paused", 2, false, ""), "glass");
        t.stop();
        assert_eq!(t.saved(), Saved { state: "paused", step: 2, done: false });
    }

    #[test]
    fn stopped_while_celebrating_resumes_at_the_next() {
        let mut t = Tour { stage: Stage::Task, task: 4, ..Tour::default() };
        t.event(Goal::Circled);
        t.stop();
        assert_eq!(t.saved(), Saved { state: "paused", step: 5, done: false });
    }

    #[test]
    fn a_look_switch_restart_carries_on() {
        let t = Tour::from_settings(&cfg("running", 0, false, "glass"), "glass");
        assert_eq!(t.stage, Stage::Task);
        let mut t = Tour::from_settings(&cfg("running", 0, false, "glass"), "material");
        assert_eq!(t.stage, Stage::Cheer, "switched: done");
        t.advance();
        assert_eq!(t.task_now(), Task::Search);
        let t = Tour::from_settings(&cfg("running", 6, false, ""), "glass");
        assert_eq!(t.stage, Stage::Finale);
        let t = Tour::from_settings(&cfg("running", 99, false, ""), "glass");
        assert_eq!(t.task_now(), Task::Finale, "out of range: the last");
    }

    #[test]
    fn start_using_offers_it_next_time() {
        let mut t = Tour::default();
        t.start_using();
        assert_eq!(t.stage, Stage::Ending(End::Later));
        assert_eq!(t.saved(), Saved { state: "paused", step: 0, done: false });
        let mut t = Tour { done: true, ..Tour::default() };
        t.start_using();
        assert_eq!(t.saved().state, "off");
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
    fn a_rebound_spotlight_key_shows_in_the_guide() {
        let user = json!({"keybinds": {"spotlight": {"keys": "$MOD + ALT + K"}}});
        let t = Tour { stage: Stage::Task, task: 1, ..Tour::default() };
        let v = t.view_with(&|id| bound_keys(&keymap(), &user, id));
        assert_eq!(v["keys"], json!(["Super", "Alt", "K"]));
        assert_eq!(v["action"], Value::Null);
        // (untouched: the default)
        assert_eq!(bound_keys(&keymap(), &json!({}), "spotlight").as_deref(), Some("$MOD + Space"));
    }

    #[test]
    fn unbound_the_guide_says_so_and_offers_a_button() {
        let user = json!({"keybinds": {"spotlight": {"disabled": true}}});
        assert_eq!(bound_keys(&keymap(), &user, "spotlight"), None);
        let t = Tour { stage: Stage::Task, task: 1, ..Tour::default() };
        let v = t.view_with(&|id| bound_keys(&keymap(), &user, id));
        assert_eq!(v["keys"], json!([]));
        assert_eq!(v["line"], "Open Search. There's no shortcut for it now, so use the button.");
        assert_eq!(v["action"]["act"], "open:spotlight");
        // a shortcut of your own for it counts
        let mine = json!({"keybinds": {"spotlight": {"disabled": true}}, "shortcuts": [{"id": "u1", "keys": "$MOD + F", "action": {"shell": "spotlight"}}]});
        assert_eq!(bound_keys(&keymap(), &mine, "spotlight").as_deref(), Some("$MOD + F"));
        // the main one off, another default with the same action
        let off = json!({"keybinds": {"sidebar": {"disabled": true}}});
        assert_eq!(bound_keys(&keymap(), &off, "sidebar").as_deref(), Some("$MOD + B"));
        // a saved change with a default's old keys is no change
        let old = json!({"keybinds": {"ws-move-2": {"keys": "$MOD + SHIFT + 2"}}});
        assert_eq!(bound_keys(&keymap(), &old, "ws-move-2").as_deref(), Some("$MOD + CTRL + ALT + 2"));
        assert_eq!(bound_keys(&keymap(), &json!({}), "nope"), None);
        assert_eq!(bound_keys(&Value::Null, &json!({}), "overview").as_deref(), Some("$MOD + Tab"));
    }

    #[test]
    fn the_words_and_keys() {
        assert_eq!(Task::Search.words(0).bind, "spotlight");
        assert_eq!(caps("$MOD + CTRL + ALT + 2"), vec!["Super", "Ctrl", "Alt", "2"]);
        assert_eq!(caps("SUPER+return"), vec!["Super", "Enter"]);
        assert_eq!(Goal::from_id("movedToSpace"), Some(Goal::MovedToSpace));
        assert_eq!(Goal::from_id("nope"), None);
        assert_eq!(Goal::of_panel("notificationCenter"), Some(Goal::NotificationsOpened));
        assert_eq!(Goal::of_panel("launchpad"), None);
        // every task but the finale has goals and a cheer that leads on
        for t in &TASKS[..DOING] {
            assert!(!t.goals().is_empty() && !t.cheer().is_empty());
            for g in 0..t.goals().len() {
                assert!(!t.words(g).line.is_empty());
            }
        }
        let v = Tour { stage: Stage::Task, task: 1, ..Tour::default() }.view();
        assert_eq!(v["label"], "Tour, 2 of 6: Find anything. Open Search: press these together.");
        assert_eq!(v["keys"], json!(["Super", "Space"]));
        assert_eq!(Tour::default().view()["on"], false);
    }
}
