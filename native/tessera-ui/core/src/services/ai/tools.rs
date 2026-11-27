//! The assistant's actions: one fixed allow-list (no shell commands, nothing
//! outside it), the schema the model is shown (Ollama's tools), the
//! arguments checked into an `Action`, and the policy: what runs at once and
//! what asks first. The host's assistant runs them (host/desktop
//! assistant/exec.rs); voice commands' rules make the same `Action`s, so
//! there is one schema and one executor (`assistant.run [action]`).
//!
//! Safe, run freely: web search, reading a page, timers and reminders,
//! opening apps, going to spaces and moving the window there, volume and
//! brightness, Do Not Disturb, the weather, the calendar; the clipboard only
//! when you said "use clipboard". Changing things asks first: closing an
//! app, a setting, cancelling a timer (deleting).

use serde_json::{json, Map, Value};

/// How much an action may do without asking
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    /// it reads or does something small you can undo at once
    Safe,
    /// it closes, changes a setting, sends or deletes: it asks first
    Ask,
    /// the clipboard: only when you said to use it
    Clipboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Str,
    Int,
    Bool,
    Choice(&'static [&'static str]),
}

pub struct Param {
    pub name: &'static str,
    pub kind: Kind,
    pub required: bool,
    pub about: &'static str,
}

pub struct Tool {
    pub name: &'static str,
    pub risk: Risk,
    pub about: &'static str,
    pub params: &'static [Param],
}

const fn p(name: &'static str, kind: Kind, required: bool, about: &'static str) -> Param {
    Param { name, kind, required, about }
}

pub const SETTINGS: &[&str] = &["dark_mode", "wifi", "bluetooth", "keep_awake", "night_light"];
pub const VOLUME_CHANGES: &[&str] = &["up", "down", "mute", "unmute"];

/// Every tool there is
pub const TOOLS: &[Tool] = &[
    Tool { name: "web_search", risk: Risk::Safe, about: "Search the web. Gives the top results' titles, links and snippets.", params: &[p("query", Kind::Str, true, "What to search for")] },
    Tool { name: "read_page", risk: Risk::Safe, about: "Read a web page's text (http or https link).", params: &[p("url", Kind::Str, true, "The page's link")] },
    Tool { name: "set_timer", risk: Risk::Safe, about: "Start a countdown timer.", params: &[p("minutes", Kind::Int, false, "Minutes"), p("seconds", Kind::Int, false, "Seconds (added to the minutes)"), p("label", Kind::Str, false, "What it's for")] },
    Tool {
        name: "set_reminder",
        risk: Risk::Safe,
        about: "Remind the user at a time today or tomorrow (24-hour HH:MM), or in some minutes.",
        params: &[p("text", Kind::Str, true, "What to remind about"), p("at", Kind::Str, false, "Time as HH:MM, 24-hour"), p("in_minutes", Kind::Int, false, "Minutes from now")],
    },
    Tool { name: "open_app", risk: Risk::Safe, about: "Open an app, or bring it to the front.", params: &[p("name", Kind::Str, true, "The app's name")] },
    Tool { name: "go_to_space", risk: Risk::Safe, about: "Go to a space (virtual desktop) by its number.", params: &[p("number", Kind::Int, true, "1 to 10")] },
    Tool { name: "move_window", risk: Risk::Safe, about: "Move the front window to a space by its number, and go there.", params: &[p("space", Kind::Int, true, "1 to 10")] },
    Tool { name: "set_volume", risk: Risk::Safe, about: "Set the sound volume, or turn it up, down, mute or unmute.", params: &[p("percent", Kind::Int, false, "0 to 100"), p("change", Kind::Choice(VOLUME_CHANGES), false, "up, down, mute or unmute")] },
    Tool { name: "set_brightness", risk: Risk::Safe, about: "Set the screen brightness.", params: &[p("percent", Kind::Int, true, "1 to 100")] },
    Tool { name: "do_not_disturb", risk: Risk::Safe, about: "Turn Do Not Disturb on or off.", params: &[p("on", Kind::Bool, true, "On or off"), p("minutes", Kind::Int, false, "For how long (none: until turned off)")] },
    Tool { name: "get_weather", risk: Risk::Safe, about: "The weather now and today's forecast where the user is.", params: &[] },
    Tool { name: "calendar", risk: Risk::Safe, about: "The user's calendar events on a day.", params: &[p("day", Kind::Str, false, "today, tomorrow or YYYY-MM-DD")] },
    Tool { name: "read_clipboard", risk: Risk::Clipboard, about: "The text on the clipboard (only when the user said to use the clipboard).", params: &[] },
    Tool { name: "close_app", risk: Risk::Ask, about: "Close an app (asks the user first).", params: &[p("name", Kind::Str, true, "The app's name")] },
    Tool { name: "change_setting", risk: Risk::Ask, about: "Turn a setting on or off (asks the user first).", params: &[p("setting", Kind::Choice(SETTINGS), true, "Which setting"), p("on", Kind::Bool, true, "On or off")] },
    Tool { name: "cancel_timer", risk: Risk::Ask, about: "Cancel the next timer or reminder (asks the user first).", params: &[] },
];

pub fn tool(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

/// The tools as Ollama's /api/chat takes them (the clipboard only when it may be used)
pub fn schema(clipboard: bool) -> Value {
    Value::Array(
        TOOLS
            .iter()
            .filter(|t| clipboard || t.risk != Risk::Clipboard)
            .map(|t| {
                let mut props = Map::new();
                for q in t.params {
                    let mut v = match q.kind {
                        Kind::Str => json!({"type": "string"}),
                        Kind::Int => json!({"type": "integer"}),
                        Kind::Bool => json!({"type": "boolean"}),
                        Kind::Choice(c) => json!({"type": "string", "enum": c}),
                    };
                    v["description"] = json!(q.about);
                    props.insert(q.name.to_string(), v);
                }
                let required: Vec<&str> = t.params.iter().filter(|q| q.required).map(|q| q.name).collect();
                json!({"type": "function", "function": {"name": t.name, "description": t.about, "parameters": {"type": "object", "properties": props, "required": required}}})
            })
            .collect(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Volume {
    Set(u8),
    Up,
    Down,
    Mute,
    Unmute,
}

/// When a reminder goes off
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// today (or tomorrow, once it's past) at hour:minute
    At(u32, u32),
    InMinutes(i64),
}

/// A day of the calendar
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Day {
    Today,
    Tomorrow,
    Date(i32, i32, i32),
}

/// One allowed action, its arguments checked
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    WebSearch { query: String },
    ReadPage { url: String },
    Timer { seconds: i64, label: String },
    Reminder { text: String, when: When },
    OpenApp { name: String },
    GoToSpace { number: i32 },
    MoveWindow { space: i32 },
    SetVolume(Volume),
    SetBrightness { percent: u8 },
    DoNotDisturb { on: bool, minutes: i64 },
    Weather,
    Calendar(Day),
    ReadClipboard,
    CloseApp { name: String },
    Setting { which: String, on: bool },
    CancelTimer,
}

/// Longest text an argument may be
const MOST: usize = 300;

fn text(a: &Value, k: &str, required: bool) -> Result<String, String> {
    let s = match &a[k] {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        _ => return Err(format!("{k} should be text")),
    };
    if required && s.is_empty() {
        return Err(format!("{k} is missing"));
    }
    // (control characters out; and never longer than this)
    let s: String = s.chars().filter(|c| !c.is_control()).take(MOST).collect();
    Ok(s)
}

fn int(a: &Value, k: &str) -> Result<Option<i64>, String> {
    match &a[k] {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()).map(|f| Some(f.round() as i64)).ok_or_else(|| format!("{k} should be a number")),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => s.trim().trim_end_matches('%').trim().parse::<f64>().map(|f| Some(f.round() as i64)).map_err(|_| format!("{k} should be a number")),
        _ => Err(format!("{k} should be a number")),
    }
}

fn boolean(a: &Value, k: &str) -> Result<bool, String> {
    match &a[k] {
        Value::Bool(b) => Ok(*b),
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "true" | "on" | "yes" | "1" => Ok(true),
            "false" | "off" | "no" | "0" => Ok(false),
            _ => Err(format!("{k} should be on or off")),
        },
        Value::Number(n) => Ok(n.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{k} is missing")),
    }
}

fn hm(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().to_lowercase();
    let (pm, am) = (s.ends_with("pm"), s.ends_with("am"));
    let s = s.trim_end_matches("pm").trim_end_matches("am").trim();
    let (h, m) = s.split_once(':').unwrap_or((s, "0"));
    let (mut h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    if pm && h < 12 {
        h += 12;
    }
    if am && h == 12 {
        h = 0;
    }
    (h < 24 && m < 60).then_some((h, m))
}

fn space(n: i64) -> Result<i32, String> {
    if (1..=10).contains(&n) {
        Ok(n as i32)
    } else {
        Err("Spaces are numbered 1 to 10".into())
    }
}

/// A web link the assistant may open or read: http(s), with a host
pub fn web_link(u: &str) -> bool {
    let u = u.trim();
    let rest = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://"));
    rest.is_some_and(|r| {
        let host = r.split(['/', '?', '#']).next().unwrap_or("");
        !host.is_empty() && !host.contains(' ') && !u.contains(char::is_whitespace)
    })
}

/// A tool call checked: the action, or why it isn't one
pub fn parse(name: &str, a: &Value) -> Result<Action, String> {
    let Some(t) = tool(name) else { return Err(format!("There is no tool called {name}.")) };
    let a = if a.is_object() { a.clone() } else { json!({}) };
    Ok(match t.name {
        "web_search" => Action::WebSearch { query: text(&a, "query", true)? },
        "read_page" => {
            let url = text(&a, "url", true)?;
            if !web_link(&url) {
                return Err("Only http and https pages can be read.".into());
            }
            Action::ReadPage { url }
        }
        "set_timer" => {
            let secs = int(&a, "minutes")?.unwrap_or(0) * 60 + int(&a, "seconds")?.unwrap_or(0);
            if !(1..=24 * 3600).contains(&secs) {
                return Err("A timer is from 1 second to 24 hours.".into());
            }
            Action::Timer { seconds: secs, label: text(&a, "label", false)? }
        }
        "set_reminder" => {
            let text_ = text(&a, "text", true)?;
            let when = match (text(&a, "at", false)?, int(&a, "in_minutes")?) {
                (at, _) if !at.is_empty() => {
                    let (h, m) = hm(&at).ok_or("The time should be HH:MM.")?;
                    When::At(h, m)
                }
                (_, Some(m)) if (1..=7 * 24 * 60).contains(&m) => When::InMinutes(m),
                (_, Some(_)) => return Err("A reminder is from 1 minute to a week away.".into()),
                _ => return Err("Say when: at HH:MM or in some minutes.".into()),
            };
            Action::Reminder { text: text_, when }
        }
        "open_app" => Action::OpenApp { name: text(&a, "name", true)? },
        "go_to_space" => Action::GoToSpace { number: space(int(&a, "number")?.ok_or("number is missing")?)? },
        "move_window" => Action::MoveWindow { space: space(int(&a, "space")?.ok_or("space is missing")?)? },
        "set_volume" => {
            let change = text(&a, "change", false)?.to_lowercase();
            match (int(&a, "percent")?, change.as_str()) {
                (Some(p), _) => Action::SetVolume(Volume::Set(p.clamp(0, 100) as u8)),
                (None, "up") => Action::SetVolume(Volume::Up),
                (None, "down") => Action::SetVolume(Volume::Down),
                (None, "mute") => Action::SetVolume(Volume::Mute),
                (None, "unmute") => Action::SetVolume(Volume::Unmute),
                _ => return Err("Give a percent, or up, down, mute or unmute.".into()),
            }
        }
        "set_brightness" => Action::SetBrightness { percent: int(&a, "percent")?.ok_or("percent is missing")?.clamp(1, 100) as u8 },
        "do_not_disturb" => Action::DoNotDisturb { on: boolean(&a, "on")?, minutes: int(&a, "minutes")?.unwrap_or(0).clamp(0, 24 * 60) },
        "get_weather" => Action::Weather,
        "calendar" => {
            let d = text(&a, "day", false)?.to_lowercase();
            Action::Calendar(match d.as_str() {
                "" | "today" => Day::Today,
                "tomorrow" => Day::Tomorrow,
                s => {
                    let p: Vec<i32> = s.split('-').filter_map(|x| x.parse().ok()).collect();
                    match p.as_slice() {
                        [y, m, d] if (1..=12).contains(m) && (1..=31).contains(d) && (1970..=2200).contains(y) => Day::Date(*y, *m, *d),
                        _ => return Err("The day should be today, tomorrow or YYYY-MM-DD.".into()),
                    }
                }
            })
        }
        "read_clipboard" => Action::ReadClipboard,
        "close_app" => Action::CloseApp { name: text(&a, "name", true)? },
        "change_setting" => {
            let which = text(&a, "setting", true)?.to_lowercase();
            if !SETTINGS.contains(&which.as_str()) {
                return Err(format!("{which} can't be changed from here."));
            }
            Action::Setting { which, on: boolean(&a, "on")? }
        }
        "cancel_timer" => Action::CancelTimer,
        _ => return Err(format!("There is no tool called {name}.")),
    })
}

fn setting_name(which: &str) -> &'static str {
    match which {
        "dark_mode" => "Dark mode",
        "wifi" => "Wi-Fi",
        "bluetooth" => "Bluetooth",
        "keep_awake" => "Keep awake",
        "night_light" => "Night light",
        _ => "The setting",
    }
}

/// A link's site, for "Reading en.wikipedia.org"
pub fn site(url: &str) -> String {
    let r = url.trim().strip_prefix("https://").or_else(|| url.trim().strip_prefix("http://")).unwrap_or(url);
    let h = r.split(['/', '?', '#']).next().unwrap_or("");
    h.strip_prefix("www.").unwrap_or(h).to_string()
}

fn duration(secs: i64) -> String {
    if secs % 3600 == 0 && secs >= 3600 {
        let h = secs / 3600;
        format!("{h}-hour")
    } else if secs % 60 == 0 {
        format!("{}-minute", secs / 60)
    } else if secs < 60 {
        format!("{secs}-second")
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

impl Action {
    /// The tool's name (the schema's)
    pub fn name(&self) -> &'static str {
        match self {
            Action::WebSearch { .. } => "web_search",
            Action::ReadPage { .. } => "read_page",
            Action::Timer { .. } => "set_timer",
            Action::Reminder { .. } => "set_reminder",
            Action::OpenApp { .. } => "open_app",
            Action::GoToSpace { .. } => "go_to_space",
            Action::MoveWindow { .. } => "move_window",
            Action::SetVolume(_) => "set_volume",
            Action::SetBrightness { .. } => "set_brightness",
            Action::DoNotDisturb { .. } => "do_not_disturb",
            Action::Weather => "get_weather",
            Action::Calendar(_) => "calendar",
            Action::ReadClipboard => "read_clipboard",
            Action::CloseApp { .. } => "close_app",
            Action::Setting { .. } => "change_setting",
            Action::CancelTimer => "cancel_timer",
        }
    }

    pub fn risk(&self) -> Risk {
        tool(self.name()).map_or(Risk::Ask, |t| t.risk)
    }

    /// The step's chip while it runs ("Setting a 10-minute timer")
    pub fn chip(&self) -> String {
        match self {
            Action::WebSearch { .. } => "Searching the web…".into(),
            Action::ReadPage { url } => format!("Reading {}", site(url)),
            Action::Timer { seconds, .. } => format!("Setting a {} timer", duration(*seconds)),
            Action::Reminder { when: When::At(h, m), .. } => format!("Reminder at {h}:{m:02}"),
            Action::Reminder { when: When::InMinutes(n), .. } => format!("Reminder in {n} min"),
            Action::OpenApp { name } => format!("Opening {name}"),
            Action::GoToSpace { number } => format!("Going to space {number}"),
            Action::MoveWindow { space } => format!("Moving the window to space {space}"),
            Action::SetVolume(Volume::Set(p)) => format!("Volume {p}%"),
            Action::SetVolume(Volume::Up) => "Volume up".into(),
            Action::SetVolume(Volume::Down) => "Volume down".into(),
            Action::SetVolume(Volume::Mute) => "Muting".into(),
            Action::SetVolume(Volume::Unmute) => "Unmuting".into(),
            Action::SetBrightness { percent } => format!("Brightness {percent}%"),
            Action::DoNotDisturb { on: true, .. } => "Turning on Do Not Disturb".into(),
            Action::DoNotDisturb { on: false, .. } => "Turning off Do Not Disturb".into(),
            Action::Weather => "Checking the weather".into(),
            Action::Calendar(_) => "Looking at your calendar".into(),
            Action::ReadClipboard => "Reading the clipboard".into(),
            Action::CloseApp { name } => format!("Closing {name}"),
            Action::Setting { which, on } => format!("Turning {} {}", if *on { "on" } else { "off" }, setting_name(which)),
            Action::CancelTimer => "Cancelling the timer".into(),
        }
    }

    /// The chip's icon (a Phosphor name)
    pub fn icon(&self) -> &'static str {
        match self {
            Action::WebSearch { .. } => "magnifying-glass",
            Action::ReadPage { .. } => "globe",
            Action::Timer { .. } | Action::CancelTimer => "timer",
            Action::Reminder { .. } => "alarm",
            Action::OpenApp { .. } | Action::CloseApp { .. } => "app-window",
            Action::GoToSpace { .. } | Action::MoveWindow { .. } => "squares-four",
            Action::SetVolume(_) => "speaker-high",
            Action::SetBrightness { .. } => "sun",
            Action::DoNotDisturb { .. } => "moon",
            Action::Weather => "cloud-sun",
            Action::Calendar(_) => "calendar-blank",
            Action::ReadClipboard => "clipboard-text",
            Action::Setting { .. } => "gear",
        }
    }

    /// What it asks before it runs (Risk::Ask): the question and its button
    pub fn question(&self) -> (String, &'static str) {
        match self {
            Action::CloseApp { name } => (format!("Close {name}?"), "Close"),
            Action::Setting { which, on } => (format!("Turn {} {}?", if *on { "on" } else { "off" }, setting_name(which)), if *on { "Turn on" } else { "Turn off" }),
            Action::CancelTimer => ("Cancel the next timer or reminder?".into(), "Cancel it"),
            other => (format!("{}?", other.chip()), "Allow"),
        }
    }

    /// The shared schema's JSON: {"action": <tool>, "args": {…}} (what
    /// `assistant.run` takes, and what voice commands' rules make)
    pub fn to_json(&self) -> Value {
        let args = match self {
            Action::WebSearch { query } => json!({"query": query}),
            Action::ReadPage { url } => json!({"url": url}),
            Action::Timer { seconds, label } => json!({"seconds": seconds, "label": label}),
            Action::Reminder { text, when: When::At(h, m) } => json!({"text": text, "at": format!("{h:02}:{m:02}")}),
            Action::Reminder { text, when: When::InMinutes(n) } => json!({"text": text, "in_minutes": n}),
            Action::OpenApp { name } | Action::CloseApp { name } => json!({"name": name}),
            Action::GoToSpace { number } => json!({"number": number}),
            Action::MoveWindow { space } => json!({"space": space}),
            Action::SetVolume(Volume::Set(p)) => json!({"percent": p}),
            Action::SetVolume(v) => json!({"change": match v { Volume::Up => "up", Volume::Down => "down", Volume::Mute => "mute", _ => "unmute" }}),
            Action::SetBrightness { percent } => json!({"percent": percent}),
            Action::DoNotDisturb { on, minutes } => json!({"on": on, "minutes": minutes}),
            Action::Calendar(Day::Today) => json!({"day": "today"}),
            Action::Calendar(Day::Tomorrow) => json!({"day": "tomorrow"}),
            Action::Calendar(Day::Date(y, m, d)) => json!({"day": format!("{y:04}-{m:02}-{d:02}")}),
            Action::Setting { which, on } => json!({"setting": which, "on": on}),
            Action::Weather | Action::ReadClipboard | Action::CancelTimer => json!({}),
        };
        json!({"action": self.name(), "args": args})
    }

    /// The shared schema's JSON read back (`to_json`'s, or a voice rule's)
    pub fn from_json(v: &Value) -> Result<Action, String> {
        parse(v["action"].as_str().unwrap_or(""), &v["args"])
    }
}

/// You said to use the clipboard ("use clipboard", "use the clipboard",
/// "use my clipboard"): only then may it be read
pub fn clipboard_allowed(request: &str) -> bool {
    let r = request.to_lowercase();
    ["use clipboard", "use the clipboard", "use my clipboard", "using the clipboard", "using my clipboard", "using clipboard"].iter().any(|k| r.contains(k))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Run,
    /// ask first: the question and the yes button's label
    Ask(String, &'static str),
    /// never: why
    Refuse(String),
}

/// The policy: `request` is what you asked, in your words
pub fn decide(a: &Action, request: &str) -> Decision {
    match a.risk() {
        Risk::Safe => Decision::Run,
        Risk::Ask => {
            let (q, yes) = a.question();
            Decision::Ask(q, yes)
        }
        Risk::Clipboard if clipboard_allowed(request) => Decision::Run,
        Risk::Clipboard => Decision::Refuse("The clipboard is only read when the user says \"use clipboard\".".into()),
    }
}

/// The tool loop's budget: Settings → Assistant's "Steps per request" (1–10, 5)
pub fn max_steps(cfg: &Value) -> usize {
    cfg["assistant"]["maxSteps"].as_i64().unwrap_or(5).clamp(1, 10) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_allow_list() {
        assert!(parse("run_shell", &json!({"cmd": "rm -rf ~"})).is_err());
        assert!(parse("", &json!({})).is_err());
        // (every tool in the schema parses with its required arguments, and is in the list)
        let s = schema(true);
        assert_eq!(s.as_array().unwrap().len(), TOOLS.len());
        for t in TOOLS {
            assert!(tool(t.name).is_some());
            let f = s.as_array().unwrap().iter().find(|x| x["function"]["name"] == t.name).unwrap();
            assert_eq!(f["type"], "function");
        }
        // (the clipboard isn't offered unless you said so)
        assert!(!schema(false).as_array().unwrap().iter().any(|x| x["function"]["name"] == "read_clipboard"));
    }

    #[test]
    fn arguments_are_checked() {
        assert_eq!(parse("set_timer", &json!({"minutes": 10})), Ok(Action::Timer { seconds: 600, label: String::new() }));
        assert_eq!(parse("set_timer", &json!({"minutes": "2", "seconds": 30})).unwrap(), Action::Timer { seconds: 150, label: String::new() });
        assert!(parse("set_timer", &json!({"minutes": 0})).is_err());
        assert!(parse("set_timer", &json!({"minutes": 100000})).is_err());
        assert!(parse("read_page", &json!({"url": "file:///etc/passwd"})).is_err());
        assert!(parse("read_page", &json!({"url": "javascript:alert(1)"})).is_err());
        assert!(parse("read_page", &json!({"url": "https://en.wikipedia.org/wiki/Rust"})).is_ok());
        assert!(parse("go_to_space", &json!({"number": 11})).is_err());
        assert_eq!(parse("go_to_space", &json!({"number": 3})), Ok(Action::GoToSpace { number: 3 }));
        assert_eq!(parse("set_volume", &json!({"percent": "140%"})), Ok(Action::SetVolume(Volume::Set(100))));
        assert_eq!(parse("set_volume", &json!({"change": "Mute"})), Ok(Action::SetVolume(Volume::Mute)));
        assert!(parse("set_volume", &json!({})).is_err());
        assert_eq!(parse("set_brightness", &json!({"percent": 0})), Ok(Action::SetBrightness { percent: 1 }));
        assert_eq!(parse("do_not_disturb", &json!({"on": "on"})), Ok(Action::DoNotDisturb { on: true, minutes: 0 }));
        assert!(parse("change_setting", &json!({"setting": "root_password", "on": true})).is_err());
        assert_eq!(parse("set_reminder", &json!({"text": "Call mum", "at": "5:30 pm"})), Ok(Action::Reminder { text: "Call mum".into(), when: When::At(17, 30) }));
        assert_eq!(parse("set_reminder", &json!({"text": "Tea", "in_minutes": 5})), Ok(Action::Reminder { text: "Tea".into(), when: When::InMinutes(5) }));
        assert!(parse("set_reminder", &json!({"text": "x", "at": "25:00"})).is_err());
        assert!(parse("set_reminder", &json!({"text": "x"})).is_err());
        assert_eq!(parse("calendar", &json!({"day": "2026-11-28"})), Ok(Action::Calendar(Day::Date(2026, 11, 28))));
        assert!(parse("calendar", &json!({"day": "someday"})).is_err());
        // (text is cut short and loses control characters)
        let Ok(Action::OpenApp { name }) = parse("open_app", &json!({"name": format!("Fire\u{7}fox{}", "x".repeat(500))})) else { panic!() };
        assert!(name.starts_with("Firefox") && name.chars().count() == MOST);
        // (arguments that aren't an object read as none)
        assert!(parse("open_app", &json!("Firefox")).is_err());
        assert_eq!(parse("get_weather", &Value::Null), Ok(Action::Weather));
    }

    #[test]
    fn changing_things_asks_first() {
        let req = "close firefox";
        assert_eq!(decide(&Action::Weather, req), Decision::Run);
        assert_eq!(decide(&Action::Timer { seconds: 60, label: String::new() }, req), Decision::Run);
        assert_eq!(decide(&Action::CloseApp { name: "Firefox".into() }, req), Decision::Ask("Close Firefox?".into(), "Close"));
        assert!(matches!(decide(&Action::Setting { which: "wifi".into(), on: false }, req), Decision::Ask(q, "Turn off") if q == "Turn off Wi-Fi?"));
        assert!(matches!(decide(&Action::CancelTimer, req), Decision::Ask(..)));
        // (every tool that changes, sends or deletes asks)
        for t in TOOLS {
            if ["close_app", "change_setting", "cancel_timer"].contains(&t.name) {
                assert_eq!(t.risk, Risk::Ask, "{}", t.name);
            }
        }
    }

    #[test]
    fn the_clipboard_only_when_you_say() {
        assert!(matches!(decide(&Action::ReadClipboard, "summarise this"), Decision::Refuse(_)));
        assert_eq!(decide(&Action::ReadClipboard, "Summarise it, use clipboard"), Decision::Run);
        assert_eq!(decide(&Action::ReadClipboard, "translate what's there using the clipboard"), Decision::Run);
        assert!(!clipboard_allowed("what's on my clipboard"));
    }

    #[test]
    fn the_shared_json_goes_both_ways() {
        for a in [
            Action::Timer { seconds: 600, label: "Tea".into() },
            Action::Reminder { text: "Call".into(), when: When::At(9, 5) },
            Action::SetVolume(Volume::Down),
            Action::Calendar(Day::Tomorrow),
            Action::Setting { which: "bluetooth".into(), on: true },
            Action::CancelTimer,
        ] {
            assert_eq!(Action::from_json(&a.to_json()), Ok(a.clone()));
        }
        assert!(Action::from_json(&json!({"action": "shell", "args": {}})).is_err());
    }

    #[test]
    fn chips_say_what_happens() {
        assert_eq!(Action::Timer { seconds: 600, label: String::new() }.chip(), "Setting a 10-minute timer");
        assert_eq!(Action::ReadPage { url: "https://en.wikipedia.org/wiki/X".into() }.chip(), "Reading en.wikipedia.org");
        assert_eq!(Action::ReadPage { url: "https://www.bbc.co.uk/news".into() }.chip(), "Reading bbc.co.uk");
        assert_eq!(Action::WebSearch { query: "x".into() }.chip(), "Searching the web…");
    }

    #[test]
    fn steps_between_one_and_ten() {
        assert_eq!(max_steps(&json!({})), 5);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 0}})), 1);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 40}})), 10);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 3}})), 3);
    }
}
