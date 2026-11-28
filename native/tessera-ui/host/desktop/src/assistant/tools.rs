//! The assistant's tools (28 Nov evening): one compact set, always the
//! same, sent with every turn, the policy for each (what runs without
//! asking, what asks first, what never runs), and the chips the card shows.
//!
//! Why always the same set: Ollama's chat templates put the tools at the
//! very start of the prompt (in the system message), and Ollama reads again
//! everything after the first difference from what it read last. Offering
//! only "the tools the words call for" changed that start between requests,
//! so the whole prompt was read again (233–423 tokens, 3–8 s a turn on the
//! laptop) and small talk without tools broke it for the next request too.
//! One set of 19 short tools (~1,000 tokens) is read once, when the
//! assistant opens (mod.rs `warm`), and then never again.
//!
//! A tool's call becomes a `Tool`: voice commands' allow-listed actions
//! (screen/voice_intent.rs, checked by its `from_json`) and the assistant's
//! own (opening a link in a named browser, tiling, media, typing and keys,
//! read-only commands, looking at the screen: act.rs runs them). Names the
//! model may still use from before ("app_switch", "volume_set"…) are read
//! the old way.
//!
//! The policy (the user's, 28 Nov):
//!   - without asking: apps, links, windows and spaces (open, close,
//!     switch, tile), system controls (volume, brightness, Wi-Fi,
//!     Bluetooth, Focus, dark mode, media), timers and reminders, typing and
//!     keys into the app in front (never a private app or the lock screen:
//!     act.rs checks as it types), and read-only commands (shell.rs's
//!     allowlist);
//!   - asking first (Allow / Not now): everything else (quitting an app,
//!     locking, keep awake, night light, cancelling a timer, a look at the
//!     screen nobody asked for);
//!   - never: anything that deletes or changes files (shell.rs's blocklist).

use super::shell;
use crate::screen::voice_intent::{self as intent, describe, duration_words, sentence, site, web_link, Action, Kind, Reject, ACTIONS};
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

/// One thing the assistant may do
#[derive(Clone, Debug, PartialEq)]
pub enum Tool {
    /// one of voice commands' actions
    Act(Action),
    /// a link in a browser: `browser` as named ("" the default one)
    WebOpen { url: String, browser: String },
    /// the front window: left | right | top | bottom | fill | center | fullscreen
    Tile { to: String },
    /// play | pause | next | previous
    Media { cmd: String },
    /// typed into the app in front (pasted), Enter after it when asked
    Type { text: String, enter: bool },
    /// key presses ("ctrl+t", "enter", "paste"), checked by act::combos
    Keys { keys: String },
    /// a read-only command (shell.rs's allowlist)
    Shell { command: String },
    /// a look at the screen (or the front window) to answer `question`
    Look { question: String, window: bool },
}

pub const TILES: &[&str] = &["left", "right", "top", "bottom", "fill", "center", "fullscreen"];
pub const MEDIA: &[&str] = &["play", "pause", "next", "previous"];
const SETTINGS: &[&str] = &["volume", "mute", "brightness", "wifi", "bluetooth", "focus", "dark_mode", "night_light", "keep_awake", "lock"];

fn fun(name: &str, about: &str, props: Value, required: &[&str]) -> Value {
    json!({"type": "function", "function": {"name": name, "description": about, "parameters": {"type": "object", "properties": props, "required": required}}})
}

/// The tools as Ollama's /api/chat takes them: the same for every request
/// of every surface (bench: ~/tessera-verify/ai-best/ai-brain/bench/tools.py)
pub fn schema() -> &'static Value {
    static S: OnceLock<Value> = OnceLock::new();
    S.get_or_init(|| {
        let s = json!({"type": "string"});
        let i = json!({"type": "integer"});
        let b = json!({"type": "boolean"});
        let en = |v: &[&str]| json!({"type": "string", "enum": v});
        Value::Array(vec![
            fun("app_open", "Open an app, or switch to it if it's open", json!({"app": s}), &["app"]),
            fun("app_close", "Close an app's windows (no app: the front window)", json!({"app": s}), &[]),
            fun("web_open", "Open a website or link, in a named browser if asked", json!({"site": s, "browser": s}), &["site"]),
            fun("web_search", "Search the web and read the results", json!({"query": s}), &["query"]),
            fun("web_read", "Read a web page's text", json!({"url": s}), &["url"]),
            fun("window_tile", "Tile, resize or fullscreen the front window", json!({"to": en(TILES)}), &["to"]),
            fun("space_go", "Go to space (workspace) n; move: take the front window there", json!({"n": i, "move": b}), &["n"]),
            fun("system_set", "Change a setting. value: on, off, up, down or 0-100", json!({"setting": en(SETTINGS), "value": s}), &["setting"]),
            fun("media_control", "Control the music or video playing", json!({"do": en(MEDIA)}), &["do"]),
            fun("timer_start", "Start a timer", json!({"seconds": i, "label": s}), &["seconds"]),
            fun("reminder_set", "Remind at a time (at: HH:MM, 24-hour) or in some minutes", json!({"text": s, "at": s, "in_minutes": i}), &["text"]),
            fun("timer_cancel", "Cancel the next timer or reminder", json!({}), &[]),
            fun("weather_get", "The weather now and today's forecast", json!({}), &[]),
            fun("calendar_get", "Calendar events on a day (today, tomorrow or YYYY-MM-DD)", json!({"day": s}), &[]),
            fun("input_type", "Type text into the app in front; enter: press Enter after", json!({"text": s, "enter": b}), &["text"]),
            fun("input_keys", "Press keys in the app in front, like ctrl+t, enter or paste", json!({"keys": s}), &["keys"]),
            fun("shell_read", "Run a read-only command for system facts: df -h, free -h, uptime, ps, ls, cat, upower, ip addr, nmcli, lsblk, sensors", json!({"command": s}), &["command"]),
            fun("screen_look", "Look at the screen (or the front window) to answer about what's on it", json!({"question": s, "window": b}), &[]),
            fun("clipboard_read", "The clipboard's text (only when the user said to use the clipboard)", json!({}), &[]),
        ])
    })
}

/// The names in `schema`, in order
pub fn names() -> Vec<&'static str> {
    schema().as_array().map(|l| l.iter().filter_map(|t| t["function"]["name"].as_str()).collect()).unwrap_or_default()
}

/// An old tool name: its action's with `_` for `.` ("app.open" → "app_open")
pub fn tool_name(action: &str) -> String {
    action.replace('.', "_")
}

// ── A call read back ────────────────────────────────────────────────────

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn int_of(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)).or_else(|| v.as_str().and_then(|s| s.trim().trim_end_matches('%').trim().parse::<i64>().ok()))
}

fn bool_of(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_f64() != Some(0.0)),
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "true" | "on" | "yes" | "1" | "enable" | "enabled" => Some(true),
            "false" | "off" | "no" | "0" | "disable" | "disabled" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Through voice_intent's checks (ranges, lengths, unknown fields)
fn checked(v: Value) -> Result<Tool, String> {
    intent::from_json(&v).map(Tool::Act).map_err(|r| match r {
        Reject::Nothing => "Nothing to do.".to_string(),
        Reject::Bad(why) => format!("That call was refused: {why}."),
    })
}

/// A site as said ("youtube", "github.com", "https://x.org/a") → its link
pub fn site_url(site: &str) -> Option<String> {
    let s = site.trim().trim_matches(['"', '\'', '<', '>']).trim();
    if s.is_empty() || s.chars().count() > 500 || s.chars().any(char::is_control) {
        return None;
    }
    if web_link(s) {
        return Some(s.to_string());
    }
    let low = s.to_lowercase();
    if low.contains("://") {
        // (file://, javascript:… are never opened)
        return None;
    }
    let mut w: Vec<&str> = low.split_whitespace().collect();
    while w.first().is_some_and(|x| ["the", "a", "my"].contains(x)) {
        w.remove(0);
    }
    while w.last().is_some_and(|x| ["website", "site", "page", "web", "homepage", "app"].contains(x)) {
        w.pop();
    }
    let joined = w.join(" ");
    if let Some(u) = super::intent::known_site(&joined) {
        return Some(u.to_string());
    }
    if w.len() == 1 {
        let one = w[0];
        // ("github.com", "news.ycombinator.com/item?id=1")
        let host = one.split(['/', '?', '#']).next().unwrap_or("");
        let tld = host.rsplit('.').next().unwrap_or("");
        if host.contains('.') && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()) && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            return Some(format!("https://{one}"));
        }
        // ("reddit": reddit.com)
        if one.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && one.len() >= 2 {
            return Some(format!("https://{one}.com"));
        }
    }
    None
}

/// system_set's setting and value as one of voice's actions
fn setting(name: &str, value: &Value) -> Result<Tool, String> {
    let v = text_of(value).to_lowercase();
    let on = bool_of(value).or(match v.as_str() {
        "" => None,
        "dark" => Some(true),
        "light" => Some(false),
        _ => None,
    });
    let level = int_of(value).filter(|n| (0..=100).contains(n));
    let step = match v.as_str() {
        "up" | "higher" | "louder" | "brighter" | "increase" | "more" => Some(true),
        "down" | "lower" | "quieter" | "dimmer" | "decrease" | "less" => Some(false),
        _ => None,
    };
    let need = || format!("Say a value for {name}: on, off, up, down or 0-100.");
    Ok(Tool::Act(match name.trim().to_lowercase().replace([' ', '-'], "_").as_str() {
        "volume" | "sound" => match (step, level, on) {
            (Some(up), _, _) => Action::VolumeStep { up },
            (_, Some(l), _) => Action::Volume { level: l as u32 },
            (_, _, Some(o)) => Action::Mute { on: !o },
            _ => return Err(need()),
        },
        "mute" => Action::Mute { on: on.unwrap_or(true) },
        "brightness" | "screen_brightness" => match (step, level) {
            (Some(up), _) => Action::BrightnessStep { up },
            (_, Some(l)) => Action::Brightness { level: l as u32 },
            _ => return Err(need()),
        },
        "wifi" | "wi_fi" => Action::Wifi { on: on.ok_or_else(need)? },
        "bluetooth" => Action::Bluetooth { on: on.ok_or_else(need)? },
        "focus" | "dnd" | "do_not_disturb" => Action::Dnd { on: on.unwrap_or(true), minutes: 0 },
        "dark_mode" | "dark" | "appearance" | "theme" => Action::Appearance { dark: on.unwrap_or(true) },
        "light_mode" => Action::Appearance { dark: !on.unwrap_or(true) },
        "night_light" => Action::NightLight { on: on.ok_or_else(need)? },
        "keep_awake" => Action::KeepAwake { on: on.ok_or_else(need)? },
        "lock" | "lock_screen" => Action::Lock,
        other => return Err(format!("There's no setting called {other}.")),
    }))
}

/// A tool call checked into a `Tool` (Err: why not, said to the model).
/// Small models write numbers and switches as text ("10", "true"): those
/// are read as what's wanted before they're checked.
pub fn parse(tool: &str, args: &Value) -> Result<Tool, String> {
    let empty = Map::new();
    let a = args.as_object().unwrap_or(&empty);
    let g = |k: &str| a.get(k).cloned().unwrap_or(Value::Null);
    let st = |k: &str| text_of(&g(k));
    let short = |k: &str, most: usize| -> Result<String, String> {
        let t = st(k);
        if t.chars().count() > most || t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            return Err(format!("{k} isn't right"));
        }
        Ok(t)
    };
    match tool {
        "app_open" | "app_focus" | "app_switch" => checked(json!({"action": "app.open", "app": st("app")})),
        "app_close" => checked(json!({"action": "app.close", "app": st("app")})),
        "app_quit" => checked(json!({"action": "app.quit", "app": st("app")})),
        "web_open" => {
            let said = if st("site").is_empty() { st("url") } else { st("site") };
            let url = site_url(&said).ok_or_else(|| format!("“{said}” isn't a website I can open; give its address."))?;
            let browser = short("browser", 64)?;
            // ("browser": "default" is the default one)
            let browser = if ["default", "default browser", "the default browser", "browser", "web browser"].contains(&browser.to_lowercase().as_str()) { String::new() } else { browser };
            Ok(Tool::WebOpen { url, browser })
        }
        "web_search" => checked(json!({"action": "web.search", "query": st("query")})),
        "web_read" => checked(json!({"action": "web.read", "url": st("url")})),
        "window_tile" => {
            let to = st("to").to_lowercase().replace([' ', '_', '-'], "");
            let to = match to.as_str() {
                "fullscreen" | "full" => "fullscreen",
                "maximize" | "maximise" | "max" | "fill" => "fill",
                "centre" | "center" | "middle" => "center",
                "left" | "right" | "top" | "bottom" => TILES.iter().find(|t| **t == to).copied().unwrap_or("left"),
                _ => return Err("to should be left, right, top, bottom, fill, center or fullscreen".into()),
            };
            Ok(Tool::Tile { to: to.into() })
        }
        "space_go" => {
            let n = int_of(&g("n")).ok_or("n should be a space's number, 1-10")?;
            let moving = bool_of(&g("move")).unwrap_or(false);
            checked(json!({"action": if moving { "window.toSpace" } else { "space.go" }, "n": n}))
        }
        "window_toSpace" => checked(json!({"action": "window.toSpace", "n": int_of(&g("n")).unwrap_or(0)})),
        "system_set" => setting(&st("setting"), &g("value")),
        "media_control" => {
            let d = st("do").to_lowercase();
            let cmd = match d.as_str() {
                "play" | "resume" | "unpause" => "play",
                "pause" | "stop" => "pause",
                "next" | "skip" | "forward" => "next",
                "previous" | "prev" | "back" | "last" => "previous",
                "toggle" | "playpause" | "play_pause" => "toggle",
                _ => return Err("do should be play, pause, next or previous".into()),
            };
            Ok(Tool::Media { cmd: cmd.into() })
        }
        "timer_start" => {
            let mut o = json!({"action": "timer.start", "seconds": int_of(&g("seconds")).unwrap_or(0)});
            if !st("label").is_empty() {
                o["label"] = json!(st("label"));
            }
            checked(o)
        }
        "reminder_set" => {
            let mut o = json!({"action": "reminder.set", "text": st("text")});
            if !st("at").is_empty() {
                o["at"] = json!(st("at"));
            }
            if let Some(m) = int_of(&g("in_minutes")).or_else(|| int_of(&g("inMinutes"))).filter(|m| *m > 0) {
                o["inMinutes"] = json!(m);
            }
            checked(o)
        }
        "timer_cancel" => checked(json!({"action": "timer.cancel"})),
        "weather_get" => checked(json!({"action": "weather.get"})),
        "calendar_get" => {
            let d = st("day");
            checked(if d.is_empty() { json!({"action": "calendar.get"}) } else { json!({"action": "calendar.get", "day": d}) })
        }
        "clipboard_read" => checked(json!({"action": "clipboard.read"})),
        "input_type" | "input_paste" => {
            let text = short("text", 4000)?;
            if text.is_empty() {
                return Err("text is missing".into());
            }
            Ok(Tool::Type { text, enter: bool_of(&g("enter")).unwrap_or(false) })
        }
        "input_keys" => {
            let keys = short("keys", 120)?;
            super::act::combos(&keys)?;
            Ok(Tool::Keys { keys })
        }
        "shell_read" => {
            let command = short("command", 300)?;
            if command.is_empty() {
                return Err("command is missing".into());
            }
            Ok(Tool::Shell { command })
        }
        "screen_look" => Ok(Tool::Look { question: short("question", 400)?, window: bool_of(&g("window")).unwrap_or(false) }),
        // (the names from before: voice_intent's own schema)
        other => legacy(other, args),
    }
}

/// A call by an old name (`app_switch`, `volume_set`, `dnd_set`…)
fn legacy(tool: &str, args: &Value) -> Result<Tool, String> {
    const NOT: &[&str] = &["screen.screenshot"];
    let Some((name, fields, _)) = ACTIONS.iter().find(|(n, _, _)| tool_name(n) == tool && !NOT.contains(n)) else {
        return Err(format!("There is no tool called {tool}."));
    };
    let mut o = Map::new();
    o.insert("action".into(), json!(name));
    if let Some(a) = args.as_object() {
        for (k, v) in a {
            let kind = fields.iter().find(|f| f.0 == k.as_str()).map(|f| f.1);
            let v = match (kind, v) {
                (Some(Kind::Int(..)), Value::String(_)) => int_of(v).map(|n| json!(n)).unwrap_or_else(|| v.clone()),
                (Some(Kind::Bool), Value::String(_)) => bool_of(v).map(|b| json!(b)).unwrap_or_else(|| v.clone()),
                (Some(Kind::Str(_)), Value::Number(n)) => json!(n.to_string()),
                _ => v.clone(),
            };
            o.insert(k.clone(), v);
        }
    }
    checked(Value::Object(o))
}

// ── The policy ──────────────────────────────────────────────────────────

/// You said to use the clipboard ("use clipboard", "use the clipboard"…): only then may it be read
pub fn clipboard_allowed(request: &str) -> bool {
    let r = request.to_lowercase();
    ["use clipboard", "use the clipboard", "use my clipboard", "using the clipboard", "using my clipboard", "using clipboard"].iter().any(|k| r.contains(k))
}

/// You asked about the screen, so a look needs no question first
pub fn look_asked(request: &str) -> bool {
    let r = format!(" {} ", request.to_lowercase().replace(['?', '!', ',', '.'], " "));
    [" screen", "window", " see ", " look", "this page", "this app", "this error", "this message", " showing", "in front of me", "displayed", "on display"].iter().any(|k| r.contains(k))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Run,
    /// ask first: the question and the yes button's label
    Ask(String, &'static str),
    /// never: why (said to the model, and shown)
    Refuse(String),
}

/// The policy: `request` is what you asked, in your words; `private`: the
/// session began in, or went through, an app marked private
pub fn decide(t: &Tool, request: &str, private: bool) -> Decision {
    match t {
        Tool::Act(Action::ReadClipboard | Action::ReadPage { .. }) if private => Decision::Refuse("This was asked from an app marked private: the clipboard and web pages aren't read.".into()),
        Tool::Act(Action::ReadClipboard) if !clipboard_allowed(request) => Decision::Refuse("The clipboard is only read when the user says \"use clipboard\".".into()),
        Tool::Act(a @ (Action::QuitApp { .. } | Action::CancelTimer | Action::KeepAwake { .. } | Action::NightLight { .. } | Action::Lock | Action::Screenshot { .. })) => {
            let yes = match a {
                Action::QuitApp { .. } => "Quit",
                Action::CancelTimer => "Cancel it",
                Action::KeepAwake { on } | Action::NightLight { on } => {
                    if *on {
                        "Turn on"
                    } else {
                        "Turn off"
                    }
                }
                _ => "Allow",
            };
            Decision::Ask(format!("{}?", sentence(&describe(a))), yes)
        }
        Tool::Shell { command } => match shell::check(command) {
            shell::Verdict::Ok(_) => Decision::Run,
            shell::Verdict::Blocked(why) | shell::Verdict::NotAllowed(why) => Decision::Refuse(why),
        },
        Tool::Look { .. } if private => Decision::Refuse("This was asked from an app marked private: I don't look at the screen.".into()),
        Tool::Look { .. } if !look_asked(request) => Decision::Ask("Look at your screen?".into(), "Allow"),
        _ => Decision::Run,
    }
}

/// It acts on the desktop (an app, a window, a space, a link, typing,
/// keys, a look that needs the centre out of the way): the conversation
/// moves to the island, pinned (EVENTS.md "acted")
pub fn acts(t: &Tool) -> bool {
    match t {
        Tool::Act(a) => matches!(a, Action::OpenApp { .. } | Action::SwitchApp { .. } | Action::CloseApp { .. } | Action::QuitApp { .. } | Action::GoSpace { .. } | Action::MoveWindow { .. }),
        Tool::WebOpen { .. } | Tool::Tile { .. } | Tool::Type { .. } | Tool::Keys { .. } | Tool::Look { .. } => true,
        Tool::Media { .. } | Tool::Shell { .. } => false,
    }
}

/// Only reads (a search, a page, the weather, a command's output…): the
/// model says what it found in words
pub fn reads(t: &Tool) -> bool {
    matches!(t, Tool::Act(Action::WebSearch { .. } | Action::ReadPage { .. } | Action::Weather | Action::Calendar { .. } | Action::ReadClipboard) | Tool::Shell { .. })
}

/// The action's name (the log's, the acted event's)
pub fn action_name(t: &Tool) -> String {
    match t {
        Tool::Act(a) => intent::to_json(a)["action"].as_str().unwrap_or("").to_string(),
        Tool::WebOpen { .. } => "web.open".into(),
        Tool::Tile { to } if to == "fullscreen" => "window.fullscreen".into(),
        Tool::Tile { .. } => "window.tile".into(),
        Tool::Media { .. } => "media".into(),
        Tool::Type { .. } => "input.type".into(),
        Tool::Keys { .. } => "input.keys".into(),
        Tool::Shell { .. } => "shell.read".into(),
        Tool::Look { .. } => "screen.look".into(),
    }
}

/// A browser's name as the chip says it ("zen" → "Zen")
fn shown(name: &str) -> String {
    let n = name.trim();
    let n = n.strip_suffix(" browser").or_else(|| n.strip_suffix(" Browser")).unwrap_or(n);
    sentence(n)
}

/// A link's site for the chip, its known name when it has one ("YouTube")
pub fn site_name(url: &str) -> String {
    let s = site(url);
    super::intent::site_title(&s).map(String::from).unwrap_or(s)
}

fn first_words(s: &str, most: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= most {
        return t.to_string();
    }
    format!("{}…", t.chars().take(most - 1).collect::<String>())
}

/// The step's chip while it runs
pub fn chip(t: &Tool) -> String {
    match t {
        Tool::Act(a) => match a {
            Action::WebSearch { .. } => "Searching the web…".into(),
            Action::ReadPage { url } => format!("Reading {}", site(url)),
            Action::Timer { secs, .. } => {
                let w = duration_words(*secs);
                // ("10 minutes" → "a 10-minute timer")
                let short = if w.contains(' ') && !w.contains(" and ") && w.split(' ').count() == 2 { w.trim_end_matches('s').replacen(' ', "-", 1) } else { w };
                format!("Setting a {short} timer")
            }
            Action::Weather => "Checking the weather".into(),
            Action::Calendar { .. } => "Looking at your calendar".into(),
            Action::ReadClipboard => "Reading the clipboard".into(),
            other => sentence(&describe(other).replace("you ", "")),
        },
        Tool::WebOpen { url, browser } if browser.is_empty() => format!("Open {}", site_name(url)),
        Tool::WebOpen { url, browser } => format!("Open {} in {}", site_name(url), shown(browser)),
        Tool::Tile { to } => match to.as_str() {
            "fullscreen" => "Make the window full screen".into(),
            "fill" => "Make the window fill the screen".into(),
            "center" => "Tile the window in the centre".into(),
            side => format!("Tile the window {side}"),
        },
        Tool::Media { cmd } => match cmd.as_str() {
            "play" => "Play".into(),
            "pause" => "Pause".into(),
            "next" => "Skip to the next track".into(),
            "previous" => "Go back a track".into(),
            _ => "Play or pause".into(),
        },
        Tool::Type { text, .. } => format!("Type “{}”", first_words(text, 24)),
        Tool::Keys { keys } => format!("Press {}", first_words(keys, 24)),
        Tool::Shell { command } => format!("Run {}", first_words(command, 28)),
        Tool::Look { window: true, .. } => "Look at the window".into(),
        Tool::Look { .. } => "Look at the screen".into(),
    }
}

/// The chip's icon (a Phosphor name; EVENTS.md lists them)
pub fn icon(t: &Tool) -> &'static str {
    match t {
        Tool::Act(a) => match a {
            Action::WebSearch { .. } => "magnifying-glass",
            Action::ReadPage { .. } => "globe",
            Action::Timer { .. } | Action::CancelTimer => "timer",
            Action::Reminder { .. } => "alarm",
            Action::OpenApp { .. } | Action::SwitchApp { .. } | Action::CloseApp { .. } | Action::QuitApp { .. } => "app-window",
            Action::GoSpace { .. } | Action::MoveWindow { .. } => "squares-four",
            Action::Volume { .. } | Action::VolumeStep { .. } | Action::Mute { .. } => "speaker-high",
            Action::Brightness { .. } | Action::BrightnessStep { .. } | Action::NightLight { .. } => "sun",
            Action::Dnd { .. } | Action::Appearance { .. } => "moon",
            Action::Weather => "cloud-sun",
            Action::Calendar { .. } => "calendar-blank",
            Action::ReadClipboard => "clipboard-text",
            Action::Wifi { .. } => "wifi-high",
            Action::Bluetooth { .. } => "bluetooth",
            Action::Lock => "lock",
            Action::Screenshot { .. } => "camera",
            Action::KeepAwake { .. } => "coffee",
        },
        Tool::WebOpen { .. } => "browser",
        Tool::Tile { .. } => "squares-four",
        Tool::Media { .. } => "play",
        Tool::Type { .. } | Tool::Keys { .. } => "keyboard",
        Tool::Shell { .. } => "terminal-window",
        Tool::Look { .. } => "eye",
    }
}

/// What a done step says as the answer when it ran without the model
/// (the fast path): "Opened YouTube in Zen.", "Volume set to 40%."
pub fn done_words(t: &Tool) -> String {
    let on = |b: &bool| if *b { "on" } else { "off" };
    match t {
        Tool::Act(a) => match a {
            Action::OpenApp { app } | Action::SwitchApp { app } => format!("Opened {app}."),
            Action::CloseApp { app } if app.is_empty() => "Closed the window.".into(),
            Action::CloseApp { app } => format!("Closed {app}."),
            Action::QuitApp { app } => format!("Quit {app}."),
            Action::GoSpace { n } => format!("On space {n}."),
            Action::MoveWindow { n } => format!("Moved the window to space {n}."),
            Action::Timer { secs, label } if label.is_empty() => format!("Timer set for {}.", duration_words(*secs)),
            Action::Timer { secs, label } => format!("{} timer set for {}.", sentence(label), duration_words(*secs)),
            Action::Dnd { on: true, .. } => "Do Not Disturb is on.".into(),
            Action::Dnd { on: false, .. } => "Do Not Disturb is off.".into(),
            Action::Wifi { on: o } => format!("Wi-Fi is {}.", on(o)),
            Action::Bluetooth { on: o } => format!("Bluetooth is {}.", on(o)),
            Action::Volume { level } => format!("Volume set to {level}%."),
            Action::VolumeStep { up } => format!("Volume {}.", if *up { "up" } else { "down" }),
            Action::Mute { on: true } => "Sound muted.".into(),
            Action::Mute { on: false } => "Sound unmuted.".into(),
            Action::Brightness { level } => format!("Brightness set to {level}%."),
            Action::BrightnessStep { up } => format!("Brightness {}.", if *up { "up" } else { "down" }),
            Action::Appearance { dark } => format!("{} mode is on.", if *dark { "Dark" } else { "Light" }),
            Action::Lock => "Locked.".into(),
            Action::NightLight { on: o } => format!("Night light is {}.", on(o)),
            Action::KeepAwake { on: o } => format!("Keep awake is {}.", on(o)),
            Action::CancelTimer => "Cancelled.".into(),
            other => format!("Done: {}.", describe(other)),
        },
        Tool::WebOpen { url, browser } if browser.is_empty() => format!("Opened {}.", site_name(url)),
        Tool::WebOpen { url, browser } => format!("Opened {} in {}.", site_name(url), shown(browser)),
        Tool::Tile { to } => match to.as_str() {
            "fullscreen" => "The window is full screen.".into(),
            "fill" => "The window fills the screen.".into(),
            "center" => "The window is in the centre.".into(),
            side => format!("Tiled the window {side}."),
        },
        Tool::Media { cmd } => match cmd.as_str() {
            "play" => "Playing.".into(),
            "pause" => "Paused.".into(),
            "next" => "Skipped to the next track.".into(),
            "previous" => "Back a track.".into(),
            _ => "Done.".into(),
        },
        Tool::Type { .. } => "Typed it.".into(),
        Tool::Keys { keys } => format!("Pressed {keys}."),
        Tool::Shell { .. } | Tool::Look { .. } => "Done.".into(),
    }
}

/// The tool loop's budget: Settings → AI & Sidebar → Assistant's "Most tool
/// calls per answer" (1–10, 5)
pub fn max_steps(cfg: &Value) -> usize {
    cfg["assistant"]["maxSteps"].as_i64().unwrap_or(5).clamp(1, 10) as usize
}

/// "Let the assistant use tools" (`assistant.useTools`, on): off, it only
/// chats: no tools go to the model and the fast path is off too
pub fn tools_on(cfg: &Value) -> bool {
    cfg["assistant"]["useTools"].as_bool().unwrap_or(true)
}

/// What a request may use, by the settings: the tools sent (the one set,
/// or none), the most tool calls, and whether the fast path runs
pub fn plan(cfg: &Value) -> (Value, usize, bool) {
    if tools_on(cfg) {
        (schema().clone(), max_steps(cfg), true)
    } else {
        (json!([]), max_steps(cfg), false)
    }
}

/// Said in the system prompt when tools are off (the model mustn't pretend)
pub const CHAT_ONLY: &str = " Tools are off in Settings: here you can only talk. You can't open, change or look up anything, nor look at the screen; when asked to, say so in a few words.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_compact_set_always_the_same() {
        let a = serde_json::to_string(schema()).unwrap();
        let b = serde_json::to_string(schema()).unwrap();
        assert_eq!(a, b);
        assert_eq!(names().len(), 19);
        // (short: ~1,000 tokens, read once a session)
        assert!(a.len() < 4600, "{}", a.len());
        // (every tool offered reads back: with its required fields, it parses)
        let sample = |n: &str| match n {
            "app_open" => json!({"app": "Firefox"}),
            "web_open" => json!({"site": "youtube"}),
            "web_search" => json!({"query": "rust"}),
            "web_read" => json!({"url": "https://example.com"}),
            "window_tile" => json!({"to": "left"}),
            "space_go" => json!({"n": 2}),
            "system_set" => json!({"setting": "volume", "value": "40"}),
            "media_control" => json!({"do": "pause"}),
            "timer_start" => json!({"seconds": 60}),
            "reminder_set" => json!({"text": "tea", "in_minutes": 5}),
            "input_type" => json!({"text": "hi"}),
            "input_keys" => json!({"keys": "ctrl+t"}),
            "shell_read" => json!({"command": "df -h"}),
            _ => json!({}),
        };
        for n in names() {
            assert!(parse(n, &sample(n)).is_ok(), "{n}: {:?}", parse(n, &sample(n)));
        }
    }

    #[test]
    fn calls_read_back_and_are_checked() {
        assert_eq!(parse("web_open", &json!({"site": "YouTube", "browser": "Zen"})), Ok(Tool::WebOpen { url: "https://www.youtube.com".into(), browser: "Zen".into() }));
        assert_eq!(parse("web_open", &json!({"site": "https://www.youtube.com", "browser": "default"})), Ok(Tool::WebOpen { url: "https://www.youtube.com".into(), browser: String::new() }));
        assert_eq!(parse("web_open", &json!({"site": "github.com"})), Ok(Tool::WebOpen { url: "https://github.com".into(), browser: String::new() }));
        assert!(parse("web_open", &json!({"site": "file:///etc/passwd"})).is_err());
        assert!(parse("web_open", &json!({"site": "javascript:alert(1)"})).is_err());
        assert_eq!(parse("system_set", &json!({"setting": "volume", "value": "30%"})), Ok(Tool::Act(Action::Volume { level: 30 })));
        assert_eq!(parse("system_set", &json!({"setting": "volume", "value": "up"})), Ok(Tool::Act(Action::VolumeStep { up: true })));
        assert_eq!(parse("system_set", &json!({"setting": "wifi", "value": "off"})), Ok(Tool::Act(Action::Wifi { on: false })));
        assert_eq!(parse("system_set", &json!({"setting": "wifi", "value": false})), Ok(Tool::Act(Action::Wifi { on: false })));
        assert_eq!(parse("system_set", &json!({"setting": "focus", "value": "on"})), Ok(Tool::Act(Action::Dnd { on: true, minutes: 0 })));
        assert_eq!(parse("system_set", &json!({"setting": "dark_mode", "value": "on"})), Ok(Tool::Act(Action::Appearance { dark: true })));
        assert_eq!(parse("system_set", &json!({"setting": "mute"})), Ok(Tool::Act(Action::Mute { on: true })));
        assert!(parse("system_set", &json!({"setting": "wifi"})).is_err());
        assert!(parse("system_set", &json!({"setting": "volume", "value": "140"})).is_err());
        assert!(parse("system_set", &json!({"setting": "root"})).is_err());
        assert_eq!(parse("space_go", &json!({"n": "3", "move": "true"})), Ok(Tool::Act(Action::MoveWindow { n: 3 })));
        assert!(parse("space_go", &json!({"n": 11})).is_err());
        assert_eq!(parse("window_tile", &json!({"to": "full screen"})), Ok(Tool::Tile { to: "fullscreen".into() }));
        assert!(parse("window_tile", &json!({"to": "sideways"})).is_err());
        assert_eq!(parse("media_control", &json!({"do": "skip"})), Ok(Tool::Media { cmd: "next".into() }));
        assert_eq!(parse("timer_start", &json!({"seconds": "600"})), Ok(Tool::Act(Action::Timer { secs: 600, label: String::new() })));
        assert_eq!(parse("reminder_set", &json!({"text": "call mum", "at": "18:00"})), Ok(Tool::Act(Action::Reminder { text: "call mum".into(), at: Some((18, 0)), in_minutes: 0 })));
        assert!(parse("input_keys", &json!({"keys": "super+l"})).is_err());
        assert!(parse("input_type", &json!({"text": ""})).is_err());
        // (the old names still read: a model that learnt them in the thread)
        assert_eq!(parse("volume_set", &json!({"level": "40%"})), Ok(Tool::Act(Action::Volume { level: 40 })));
        assert_eq!(parse("app_switch", &json!({"app": "Files"})), Ok(Tool::Act(Action::OpenApp { app: "Files".into() })));
        assert!(parse("shell_run", &json!({"cmd": "rm -rf ~"})).is_err());
        assert!(parse("screen_screenshot", &json!({})).is_err());
        assert!(parse("", &json!({})).is_err());
    }

    #[test]
    fn what_runs_what_asks_what_never() {
        let r = "do it";
        // (apps, links, windows, spaces, system controls, media, typing: no asking)
        for t in [
            Tool::Act(Action::OpenApp { app: "Firefox".into() }),
            Tool::Act(Action::CloseApp { app: "Firefox".into() }),
            Tool::Act(Action::GoSpace { n: 2 }),
            Tool::Act(Action::MoveWindow { n: 2 }),
            Tool::Act(Action::Wifi { on: false }),
            Tool::Act(Action::Bluetooth { on: false }),
            Tool::Act(Action::Volume { level: 10 }),
            Tool::Act(Action::Brightness { level: 10 }),
            Tool::Act(Action::Dnd { on: true, minutes: 0 }),
            Tool::Act(Action::Appearance { dark: true }),
            Tool::Act(Action::Timer { secs: 60, label: String::new() }),
            Tool::WebOpen { url: "https://www.youtube.com".into(), browser: "zen".into() },
            Tool::Tile { to: "left".into() },
            Tool::Media { cmd: "pause".into() },
            Tool::Type { text: "hi".into(), enter: false },
            Tool::Keys { keys: "ctrl+t".into() },
            Tool::Shell { command: "df -h".into() },
        ] {
            assert_eq!(decide(&t, r, false), Decision::Run, "{t:?}");
        }
        // (everything else asks first)
        assert_eq!(decide(&Tool::Act(Action::QuitApp { app: "Firefox".into() }), r, false), Decision::Ask("Quit Firefox?".into(), "Quit"));
        assert!(matches!(decide(&Tool::Act(Action::CancelTimer), r, false), Decision::Ask(_, "Cancel it")));
        assert!(matches!(decide(&Tool::Act(Action::NightLight { on: true }), r, false), Decision::Ask(_, "Turn on")));
        assert!(matches!(decide(&Tool::Act(Action::Lock), r, false), Decision::Ask(_, "Allow")));
        // (a look only when asked about the screen; otherwise asked first; never from a private app)
        let look = Tool::Look { question: String::new(), window: false };
        assert_eq!(decide(&look, "What's on my screen?", false), Decision::Run);
        assert_eq!(decide(&look, "Explain this error", false), Decision::Run);
        assert!(matches!(decide(&look, "Tell me a joke", false), Decision::Ask(..)));
        assert!(matches!(decide(&look, "What's on my screen?", true), Decision::Refuse(_)));
        // (never: what changes files, or isn't on the read-only list)
        assert!(matches!(decide(&Tool::Shell { command: "rm -rf ~/Downloads".into() }, r, false), Decision::Refuse(_)));
        assert!(matches!(decide(&Tool::Shell { command: "systemctl stop sshd".into() }, r, false), Decision::Refuse(_)));
        assert!(matches!(decide(&Tool::Shell { command: "cat ~/.ssh/id_ed25519".into() }, r, false), Decision::Refuse(_)));
    }

    #[test]
    fn the_clipboard_only_when_you_say() {
        let c = Tool::Act(Action::ReadClipboard);
        assert!(matches!(decide(&c, "summarise this", false), Decision::Refuse(_)));
        assert_eq!(decide(&c, "Summarise it, use clipboard", false), Decision::Run);
        assert_eq!(decide(&c, "translate it using the clipboard", false), Decision::Run);
        // (from an app marked private: no clipboard, no page, even when asked)
        assert!(matches!(decide(&c, "use clipboard", true), Decision::Refuse(_)));
        assert!(matches!(decide(&Tool::Act(Action::ReadPage { url: "https://example.com".into() }), "read it", true), Decision::Refuse(_)));
        assert_eq!(decide(&Tool::Act(Action::Weather), "weather?", true), Decision::Run);
        assert!(!clipboard_allowed("what's on my clipboard"));
    }

    #[test]
    fn what_moves_the_conversation_to_the_island() {
        assert!(acts(&Tool::WebOpen { url: "https://a.org".into(), browser: String::new() }));
        assert!(acts(&Tool::Act(Action::OpenApp { app: "Files".into() })));
        assert!(acts(&Tool::Act(Action::GoSpace { n: 1 })));
        assert!(acts(&Tool::Type { text: "x".into(), enter: false }));
        assert!(!acts(&Tool::Act(Action::Weather)));
        assert!(!acts(&Tool::Act(Action::Volume { level: 3 })));
        assert!(!acts(&Tool::Shell { command: "df".into() }));
        assert_eq!(action_name(&Tool::WebOpen { url: "https://a.org".into(), browser: String::new() }), "web.open");
        assert_eq!(action_name(&Tool::Act(Action::OpenApp { app: "x".into() })), "app.open");
    }

    #[test]
    fn chips_and_answers_say_what_happens() {
        let yt = Tool::WebOpen { url: "https://www.youtube.com".into(), browser: "Zen Browser".into() };
        assert_eq!(chip(&yt), "Open YouTube in Zen");
        assert_eq!(done_words(&yt), "Opened YouTube in Zen.");
        assert_eq!(tessera_core::services::ai::assist::running_label(&chip(&yt)), "Opening YouTube in Zen");
        assert_eq!(chip(&Tool::Act(Action::Timer { secs: 600, label: String::new() })), "Setting a 10-minute timer");
        assert_eq!(chip(&Tool::Act(Action::OpenApp { app: "Firefox".into() })), "Open Firefox");
        assert_eq!(done_words(&Tool::Act(Action::Volume { level: 40 })), "Volume set to 40%.");
        assert_eq!(done_words(&Tool::Act(Action::Wifi { on: false })), "Wi-Fi is off.");
        assert_eq!(icon(&yt), "browser");
        assert_eq!(icon(&Tool::Look { question: String::new(), window: false }), "eye");
        assert_eq!(chip(&Tool::Tile { to: "left".into() }), "Tile the window left");
    }

    #[test]
    fn sites_as_said() {
        assert_eq!(site_url("youtube").as_deref(), Some("https://www.youtube.com"));
        assert_eq!(site_url("the YouTube website").as_deref(), Some("https://www.youtube.com"));
        assert_eq!(site_url("reddit").as_deref(), Some("https://www.reddit.com"));
        assert_eq!(site_url("lwn").as_deref(), Some("https://lwn.com"));
        assert_eq!(site_url("news.ycombinator.com").as_deref(), Some("https://news.ycombinator.com"));
        assert_eq!(site_url("http://localhost:8080/x").as_deref(), Some("http://localhost:8080/x"));
        assert_eq!(site_url("something with many words"), None);
        assert_eq!(site_url(""), None);
        assert_eq!(site_url("ftp://x.org"), None);
    }

    #[test]
    fn the_settings_switch_tools_off_and_cap_them() {
        use super::super::turn::{Budget, Next};
        use tessera_core::services::ai::ollama::{Call, Reply};
        // (on by default: the one set, 5 calls, the fast path)
        let (t, most, fast) = plan(&json!({}));
        assert_eq!((t.as_array().unwrap().len(), most, fast), (19, 5, true));
        // (off: nothing sent, no fast path; it only chats)
        let (t, _, fast) = plan(&json!({"assistant": {"useTools": false}}));
        assert_eq!((t, fast), (json!([]), false));
        assert!(!tools_on(&json!({"assistant": {"useTools": false}})));
        // (the cap holds in the loop: 3 asked, at most 2 run, then the answer)
        let (_, most, _) = plan(&json!({"assistant": {"maxSteps": 2}}));
        let mut b = Budget::new(most);
        let call = |n: &str| Call { name: n.into(), args: json!({}) };
        let r = Reply { content: String::new(), calls: vec![call("a"), call("b"), call("c")] };
        assert_eq!(b.next(&r), Next::ToolsThenFinish(vec![call("a"), call("b")]));
        assert_eq!(b.next(&Reply { content: "Done.".into(), calls: vec![call("d")] }), Next::Answer("Done.".into()));
        assert_eq!(b.used, 2);
        // (never more than 10, never fewer than 1)
        assert_eq!(plan(&json!({"assistant": {"maxSteps": 99}})).1, 10);
        assert_eq!(plan(&json!({"assistant": {"maxSteps": 0}})).1, 1);
    }

    #[test]
    fn steps_between_one_and_ten() {
        assert_eq!(max_steps(&json!({})), 5);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 0}})), 1);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 40}})), 10);
    }
}
