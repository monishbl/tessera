//! Shortcuts automations: small rules of the form "when this happens (and
//! these hold), do that". Kept in `~/.config/tessera/automations.json`
//! (0600), written by Settings → Automations and read by the host's engine
//! (host/shell/src/automations.rs), which watches the displays, Wi-Fi, power,
//! Bluetooth, the windows and the clock and runs the actions.
//!
//! This module is the shared, pure part: the rules and their schema (read
//! with validation: a bad rule is left out and said why, never half-run),
//! the sentences Settings shows ("When my monitor connects, open Code on
//! space 2"), trigger matching, condition checks, the loop guard, the IPC
//! allow-list and the templates. Nothing here runs anything.
//!
//! The file:
//! ```text
//! {"version": 1,
//!  "rules": [{"id": "r1a2b", "name": "Work layout", "enabled": true,
//!             "trigger": {"kind": "display", "event": "connected", "match": ""},
//!             "conditions": [{"kind": "time", "from": "08:00", "to": "18:00"}],
//!             "actions": [{"kind": "open", "app": "code", "space": 2}]}],
//!  "approved": ["the exact commands you allowed once"]}
//! ```
//! Triggers: time (at, days 0 = Sunday … 6), display (connected |
//! disconnected, match: name or description, "" any), wifi (joined | left,
//! ssid "" any), power (plugged | unplugged), battery (below N %),
//! bluetooth (device: name or address, "" any headphones), app (opened |
//! closed, app), login, manual (phrase for Search, keys for a hotkey).
//! Conditions: time (from, to), battery (on: on battery / plugged in),
//! displays (op atLeast | exactly | atMost, n), focus (on).
//! Actions: open (app, space), move (app, space), volume, brightness
//! (percent), focus (mode: a Focus mode's id, name: how it's said, on; off
//! with no mode: whichever is on; the older dnd (on) reads as focus "dnd"),
//! look (glass | material), appearance (light | dark |
//! auto), wallpaper (path), wifi, bluetooth (on), power (mode), url (http
//! or https), notify (title, body), ipc (target, func, args: only what
//! IPC_ALLOW lists) and command (advanced: off unless
//! `automations.allowCommands`, and each command only once you allowed it).

use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

pub const VERSION: i64 = 1;
pub const MAX_RULES: usize = 100;
pub const MAX_CONDITIONS: usize = 8;
pub const MAX_ACTIONS: usize = 12;
/// A name, an app, a network…
pub const MAX_TEXT: usize = 120;
/// A path, a link, a command
pub const MAX_LONG: usize = 1000;

/// Where the rules are
pub fn path() -> PathBuf {
    crate::theme::config_path().with_file_name("automations.json")
}

// ── The rules ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    /// minutes after midnight; days 0 (Sunday) … 6, empty: every day
    Time { at: u32, days: Vec<u8> },
    Display { connected: bool, pattern: String },
    Wifi { joined: bool, ssid: String },
    Power { plugged: bool },
    Battery { below: u8 },
    Bluetooth { device: String },
    App { opened: bool, app: String },
    Login,
    /// run by hand: from Search by its phrase (or name), or a hotkey
    Manual { phrase: String, keys: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Count {
    AtLeast,
    Exactly,
    AtMost,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    /// from..to in minutes after midnight (past midnight when to < from)
    Time { from: u32, to: u32 },
    /// true: on battery; false: plugged in
    Battery { on: bool },
    Displays { op: Count, n: u32 },
    Focus { on: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// an app (its name or desktop id), on space n (0: where it opens)
    Open { app: String, space: u32 },
    Move { app: String, space: u32 },
    Volume { percent: u8 },
    Brightness { percent: u8 },
    /// a Focus mode on or off (mode: its id; "" with off: whichever is
    /// on). name: how Settings said it when it was picked (the sentence)
    Focus { mode: String, name: String, on: bool },
    Look { look: String },
    Appearance { mode: String },
    Wallpaper { path: String },
    Wifi { on: bool },
    Bluetooth { on: bool },
    Power { mode: String },
    Url { url: String },
    Notify { title: String, body: String },
    Ipc { target: String, func: String, args: Vec<String> },
    Command { command: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
}

/// The whole file, as read
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Book {
    pub rules: Vec<Rule>,
    /// commands you allowed (each exactly as written)
    pub approved: Vec<String>,
    /// what was left out, and why (Settings shows it)
    pub errors: Vec<String>,
    /// the file isn't JSON: nothing runs, and Settings keeps a copy before writing
    pub broken: bool,
}

pub const POWER_MODES: &[&str] = &["power-saver", "balanced", "performance"];
pub const LOOKS: &[&str] = &["glass", "material"];
pub const MODES: &[&str] = &["light", "dark", "auto"];

// ── The IPC allow-list ──────────────────────────────────────────────────────

/// The panels an IPC action may open or close
pub const PANELS: &[&str] = &[
    "spotlight", "controlCenter", "notificationCenter", "missionControl", "sidebar", "wallpaper", "cheatsheet", "overlay", "keyboard", "clipboard", "launchpad", "quickNote",
    "overview", "emoji",
];

/// The shell shortcuts an IPC action may press (`shortcut <name>`): what a
/// person would press on purpose. Not the internal ones (the pointer, Super's
/// tap, dictation's hold, the switcher's steps, reset)
pub const SHORTCUTS: &[&str] = &[
    "darkMode", "caffeine", "showDesktop", "appExpose", "screenshotScreen", "screenshotRegion", "ocr", "record", "captions", "findPointer", "lock", "volumeMute", "micMute",
    "tabs", "pip", "snap-left", "snap-right", "snap-top", "snap-bottom", "snap-fill", "snap-center", "snap-restore", "spotlight", "controlCenter", "notificationCenter",
    "missionControl", "sidebar", "overview", "launchpad", "clipboard", "quickNote", "settings", "shelf",
];

/// (target, functions): what an IPC action may call, nothing else
pub const IPC_ALLOW: &[(&str, &[&str])] = &[
    ("panels", &["toggle", "show", "close", "openSettings"]),
    ("cooldown", &["on", "off", "toggle"]),
    ("caffeine", &["on", "off", "toggle"]),
    ("captions", &["on", "off", "toggle"]),
    ("lock", &["lock"]),
    ("shortcut", SHORTCUTS),
];

/// Is this IPC call on the allow-list (with arguments it may take)?
pub fn ipc_allowed(target: &str, func: &str, args: &[String]) -> Result<(), String> {
    let Some((_, funcs)) = IPC_ALLOW.iter().find(|(t, _)| *t == target) else {
        return Err(format!("“{target}” isn't one of the IPC targets automations may use"));
    };
    if !funcs.contains(&func) {
        return Err(format!("“{target} {func}” isn't allowed"));
    }
    match (target, func) {
        ("panels", "toggle" | "show") => match args {
            [p] if PANELS.contains(&p.as_str()) => Ok(()),
            [p] => Err(format!("“{p}” isn't a panel")),
            _ => Err("Name one panel".into()),
        },
        ("panels", "close") if args.is_empty() => Ok(()),
        ("panels", "openSettings") => match args {
            [] => Ok(()),
            [p] if !p.is_empty() && p.len() <= 40 && p.chars().all(|c| c.is_ascii_lowercase() || c == '/') => Ok(()),
            _ => Err("That isn't a settings page".into()),
        },
        _ if args.is_empty() => Ok(()),
        _ => Err(format!("“{target} {func}” takes no arguments")),
    }
}

// ── Reading (with validation) ───────────────────────────────────────────────

fn text(v: &Value, key: &str, max: usize) -> Result<String, String> {
    match &v[key] {
        Value::Null => Ok(String::new()),
        Value::String(s) => {
            let s = s.trim();
            if s.chars().count() > max {
                Err(format!("{key} is too long"))
            } else if s.chars().any(char::is_control) {
                Err(format!("{key} has control characters"))
            } else {
                Ok(s.to_string())
            }
        }
        _ => Err(format!("{key} should be text")),
    }
}

fn need(v: &Value, key: &str, max: usize) -> Result<String, String> {
    let s = text(v, key, max)?;
    if s.is_empty() {
        Err(format!("{key} is missing"))
    } else {
        Ok(s)
    }
}

fn flag(v: &Value, key: &str, default: bool) -> Result<bool, String> {
    match &v[key] {
        Value::Null => Ok(default),
        Value::Bool(b) => Ok(*b),
        _ => Err(format!("{key} should be true or false")),
    }
}

fn int(v: &Value, key: &str, lo: i64, hi: i64, default: Option<i64>) -> Result<i64, String> {
    match &v[key] {
        Value::Null => default.ok_or_else(|| format!("{key} is missing")),
        Value::Number(n) => {
            let x = n.as_f64().unwrap_or(f64::NAN);
            if x.fract() != 0.0 || x < lo as f64 || x > hi as f64 {
                Err(format!("{key} should be a whole number from {lo} to {hi}"))
            } else {
                Ok(x as i64)
            }
        }
        _ => Err(format!("{key} should be a number")),
    }
}

fn one_of(v: &Value, key: &str, options: &[&str]) -> Result<String, String> {
    let s = need(v, key, MAX_TEXT)?;
    if options.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(format!("{key} should be one of {}", options.join(", ")))
    }
}

/// "23:05" → 1385
pub fn parse_hm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60 && s.trim().len() <= 5).then_some(h * 60 + m)
}

pub fn hm(minutes: u32) -> String {
    format!("{:02}:{:02}", (minutes / 60) % 24, minutes % 60)
}

fn clock(v: &Value, key: &str) -> Result<u32, String> {
    parse_hm(&need(v, key, 5)?).ok_or_else(|| format!("{key} should be a time like 23:00"))
}

fn is_web(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    (l.starts_with("https://") || l.starts_with("http://")) && url.len() > 8 && !url.chars().any(char::is_whitespace)
}

pub fn trigger_from(v: &Value) -> Result<Trigger, String> {
    if !v.is_object() {
        return Err("the trigger is missing".into());
    }
    let ev = |a: &str, b: &str| -> Result<bool, String> { Ok(one_of(v, "event", &[a, b])? == a) };
    Ok(match v["kind"].as_str().unwrap_or("") {
        "time" => {
            let days: Vec<u8> = match &v["days"] {
                Value::Null => vec![],
                Value::Array(a) => {
                    let mut d = Vec::new();
                    for x in a {
                        match x.as_u64() {
                            Some(n) if n <= 6 => d.push(n as u8),
                            _ => return Err("days should be numbers from 0 (Sunday) to 6".into()),
                        }
                    }
                    d.sort_unstable();
                    d.dedup();
                    d
                }
                _ => return Err("days should be a list".into()),
            };
            Trigger::Time { at: clock(v, "at")?, days }
        }
        "display" => Trigger::Display { connected: ev("connected", "disconnected")?, pattern: text(v, "match", MAX_TEXT)? },
        "wifi" => Trigger::Wifi { joined: ev("joined", "left")?, ssid: text(v, "ssid", 64)? },
        "power" => Trigger::Power { plugged: ev("plugged", "unplugged")? },
        "battery" => Trigger::Battery { below: int(v, "below", 1, 99, None)? as u8 },
        "bluetooth" => Trigger::Bluetooth { device: text(v, "device", MAX_TEXT)? },
        "app" => Trigger::App { opened: ev("opened", "closed")?, app: need(v, "app", MAX_TEXT)? },
        "login" => Trigger::Login,
        "manual" => {
            let keys = text(v, "keys", 60)?;
            if !keys.is_empty() && !keys.chars().all(|c| c.is_ascii_alphanumeric() || " +_$".contains(c)) {
                return Err("keys should be like SUPER + ALT + W".into());
            }
            Trigger::Manual { phrase: text(v, "phrase", MAX_TEXT)?, keys }
        }
        "" => return Err("the trigger has no kind".into()),
        k => return Err(format!("there's no trigger “{k}”")),
    })
}

pub fn condition_from(v: &Value) -> Result<Condition, String> {
    Ok(match v["kind"].as_str().unwrap_or("") {
        "time" => Condition::Time { from: clock(v, "from")?, to: clock(v, "to")? },
        "battery" => Condition::Battery { on: flag(v, "on", true)? },
        "displays" => Condition::Displays {
            op: match one_of(v, "op", &["atLeast", "exactly", "atMost"])?.as_str() {
                "atLeast" => Count::AtLeast,
                "exactly" => Count::Exactly,
                _ => Count::AtMost,
            },
            n: int(v, "n", 0, 16, None)? as u32,
        },
        "focus" => Condition::Focus { on: flag(v, "on", true)? },
        "" => return Err("a condition has no kind".into()),
        k => return Err(format!("there's no condition “{k}”")),
    })
}

pub fn action_from(v: &Value) -> Result<Action, String> {
    let pct = |k: &str| int(v, k, 0, 100, None).map(|x| x as u8);
    Ok(match v["kind"].as_str().unwrap_or("") {
        "open" => Action::Open { app: need(v, "app", MAX_TEXT)?, space: int(v, "space", 0, 99, Some(0))? as u32 },
        "move" => Action::Move { app: need(v, "app", MAX_TEXT)?, space: int(v, "space", 1, 99, None)? as u32 },
        "volume" => Action::Volume { percent: pct("percent")? },
        "brightness" => Action::Brightness { percent: pct("percent")? },
        // (the older action: Do Not Disturb on, or Focus off whatever the mode)
        "dnd" => {
            let on = flag(v, "on", true)?;
            Action::Focus { mode: if on { "dnd".into() } else { String::new() }, name: if on { "Do Not Disturb".into() } else { String::new() }, on }
        }
        "focus" => {
            let on = flag(v, "on", true)?;
            let mode = text(v, "mode", MAX_TEXT)?;
            if !mode.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
                return Err("mode should be a Focus mode's id".into());
            }
            // (on with no mode: Do Not Disturb, the one every install has)
            let mode = if on && mode.is_empty() { "dnd".to_string() } else { mode };
            Action::Focus { mode, name: text(v, "name", MAX_TEXT)?, on }
        }
        "look" => Action::Look { look: one_of(v, "look", LOOKS)? },
        "appearance" => Action::Appearance { mode: one_of(v, "mode", MODES)? },
        "wallpaper" => {
            let p = need(v, "path", MAX_LONG)?;
            if !p.starts_with('/') {
                return Err("the wallpaper should be a full path".into());
            }
            Action::Wallpaper { path: p }
        }
        "wifi" => Action::Wifi { on: flag(v, "on", true)? },
        "bluetooth" => Action::Bluetooth { on: flag(v, "on", true)? },
        "power" => Action::Power { mode: one_of(v, "mode", POWER_MODES)? },
        "url" => {
            let u = need(v, "url", MAX_LONG)?;
            if !is_web(&u) {
                return Err("the link should start with https:// or http://".into());
            }
            Action::Url { url: u }
        }
        "notify" => Action::Notify { title: need(v, "title", MAX_TEXT)?, body: text(v, "body", 400)? },
        "ipc" => {
            let (target, func) = (need(v, "target", 40)?, need(v, "func", 40)?);
            let args: Vec<String> = match &v["args"] {
                Value::Null => vec![],
                Value::Array(a) if a.len() <= 3 => a.iter().map(|x| x.as_str().map(|s| s.trim().to_string()).ok_or("args should be text")).collect::<Result<_, _>>()?,
                _ => return Err("args should be a short list of text".into()),
            };
            ipc_allowed(&target, &func, &args)?;
            Action::Ipc { target, func, args }
        }
        "command" => {
            let c = need(v, "command", MAX_LONG)?;
            if c.contains('\n') || c.contains('\0') {
                return Err("a command is one line".into());
            }
            Action::Command { command: c }
        }
        "" => return Err("an action has no kind".into()),
        k => return Err(format!("there's no action “{k}”")),
    })
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 24 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// One rule from the file, or why not
pub fn rule_from(v: &Value) -> Result<Rule, String> {
    if !v.is_object() {
        return Err("not a rule".into());
    }
    let id = need(v, "id", 24)?;
    if !valid_id(&id) {
        return Err("its id should be letters a–z and digits".into());
    }
    let name = need(v, "name", MAX_TEXT)?;
    let list = |k: &str, max: usize| -> Result<Vec<Value>, String> {
        match &v[k] {
            Value::Null => Ok(vec![]),
            Value::Array(a) if a.len() <= max => Ok(a.clone()),
            Value::Array(_) => Err(format!("at most {max} {k}")),
            _ => Err(format!("{k} should be a list")),
        }
    };
    let conditions = list("conditions", MAX_CONDITIONS)?.iter().map(condition_from).collect::<Result<Vec<_>, _>>()?;
    let actions = list("actions", MAX_ACTIONS)?.iter().map(action_from).collect::<Result<Vec<_>, _>>()?;
    if actions.is_empty() {
        return Err("it has nothing to do".into());
    }
    Ok(Rule { id, name, enabled: flag(v, "enabled", true)?, trigger: trigger_from(&v["trigger"])?, conditions, actions })
}

/// The file's contents, checked: the rules that are fine, and what was left out
pub fn parse(v: &Value) -> Book {
    let mut b = Book::default();
    if v.is_null() {
        return b;
    }
    if !v.is_object() {
        b.broken = true;
        b.errors.push("The automations file isn't a set of rules.".into());
        return b;
    }
    if let Some(n) = v["version"].as_i64() {
        if n > VERSION {
            b.errors.push(format!("The file is from a newer Tessera (version {n}); rules it doesn't know are left out."));
        }
    }
    let rules = v["rules"].as_array().cloned().unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    for (i, r) in rules.iter().enumerate() {
        if b.rules.len() >= MAX_RULES {
            b.errors.push(format!("Only the first {MAX_RULES} rules are used."));
            break;
        }
        let label = r["name"].as_str().filter(|s| !s.trim().is_empty()).map(|s| format!("“{}”", s.trim())).unwrap_or_else(|| format!("Rule {}", i + 1));
        match rule_from(r) {
            Ok(rule) if !seen.insert(rule.id.clone()) => b.errors.push(format!("{label} has the same id as another rule, so it's left out.")),
            Ok(rule) => b.rules.push(rule),
            Err(why) => b.errors.push(format!("{label} is left out: {why}.")),
        }
    }
    b.approved = v["approved"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).take(200).collect()).unwrap_or_default();
    b
}

/// Read the file (missing: no rules)
pub fn load_from(p: &Path) -> Book {
    match std::fs::read_to_string(p) {
        Err(_) => Book::default(),
        Ok(t) if t.trim().is_empty() => Book::default(),
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(v) => parse(&v),
            Err(e) => Book { broken: true, errors: vec![format!("The automations file can't be read ({e}); no rule runs until it's fixed or replaced.")], ..Default::default() },
        },
    }
}

pub fn load() -> Book {
    load_from(&path())
}

// ── Writing ────────────────────────────────────────────────────────────────

pub fn trigger_value(t: &Trigger) -> Value {
    match t {
        Trigger::Time { at, days } => json!({"kind": "time", "at": hm(*at), "days": days}),
        Trigger::Display { connected, pattern } => json!({"kind": "display", "event": if *connected { "connected" } else { "disconnected" }, "match": pattern}),
        Trigger::Wifi { joined, ssid } => json!({"kind": "wifi", "event": if *joined { "joined" } else { "left" }, "ssid": ssid}),
        Trigger::Power { plugged } => json!({"kind": "power", "event": if *plugged { "plugged" } else { "unplugged" }}),
        Trigger::Battery { below } => json!({"kind": "battery", "below": below}),
        Trigger::Bluetooth { device } => json!({"kind": "bluetooth", "device": device}),
        Trigger::App { opened, app } => json!({"kind": "app", "event": if *opened { "opened" } else { "closed" }, "app": app}),
        Trigger::Login => json!({"kind": "login"}),
        Trigger::Manual { phrase, keys } => json!({"kind": "manual", "phrase": phrase, "keys": keys}),
    }
}

pub fn condition_value(c: &Condition) -> Value {
    match c {
        Condition::Time { from, to } => json!({"kind": "time", "from": hm(*from), "to": hm(*to)}),
        Condition::Battery { on } => json!({"kind": "battery", "on": on}),
        Condition::Displays { op, n } => json!({"kind": "displays", "op": match op { Count::AtLeast => "atLeast", Count::Exactly => "exactly", Count::AtMost => "atMost" }, "n": n}),
        Condition::Focus { on } => json!({"kind": "focus", "on": on}),
    }
}

pub fn action_value(a: &Action) -> Value {
    match a {
        Action::Open { app, space } => json!({"kind": "open", "app": app, "space": space}),
        Action::Move { app, space } => json!({"kind": "move", "app": app, "space": space}),
        Action::Volume { percent } => json!({"kind": "volume", "percent": percent}),
        Action::Brightness { percent } => json!({"kind": "brightness", "percent": percent}),
        Action::Focus { mode, name, on } => json!({"kind": "focus", "mode": mode, "name": name, "on": on}),
        Action::Look { look } => json!({"kind": "look", "look": look}),
        Action::Appearance { mode } => json!({"kind": "appearance", "mode": mode}),
        Action::Wallpaper { path } => json!({"kind": "wallpaper", "path": path}),
        Action::Wifi { on } => json!({"kind": "wifi", "on": on}),
        Action::Bluetooth { on } => json!({"kind": "bluetooth", "on": on}),
        Action::Power { mode } => json!({"kind": "power", "mode": mode}),
        Action::Url { url } => json!({"kind": "url", "url": url}),
        Action::Notify { title, body } => json!({"kind": "notify", "title": title, "body": body}),
        Action::Ipc { target, func, args } => json!({"kind": "ipc", "target": target, "func": func, "args": args}),
        Action::Command { command } => json!({"kind": "command", "command": command}),
    }
}

pub fn rule_value(r: &Rule) -> Value {
    json!({
        "id": r.id, "name": r.name, "enabled": r.enabled, "trigger": trigger_value(&r.trigger),
        "conditions": r.conditions.iter().map(condition_value).collect::<Vec<_>>(),
        "actions": r.actions.iter().map(action_value).collect::<Vec<_>>(),
    })
}

pub fn book_value(b: &Book) -> Value {
    json!({"version": VERSION, "rules": b.rules.iter().map(rule_value).collect::<Vec<_>>(), "approved": b.approved})
}

/// Write the rules (0600, whole or not at all). A file that couldn't be
/// read is kept beside it first (`automations.json.broken`)
pub fn save_to(p: &Path, b: &Book) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    if load_from(p).broken {
        let _ = std::fs::copy(p, p.with_extension("json.broken"));
    }
    let tmp = p.with_extension(format!("json.{}.tmp", std::process::id()));
    let text = format!("{}\n", serde_json::to_string_pretty(&book_value(b)).unwrap_or_default());
    {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&tmp, p)
}

pub fn save(b: &Book) -> std::io::Result<()> {
    save_to(&path(), b)
}

/// A new rule's id: short, unlike the others
pub fn new_id(taken: &[Rule]) -> String {
    let mut n = (crate::util::now_ms() as u64) % 2_176_782_336; // (36^6)
    loop {
        let mut s = String::new();
        let mut x = n;
        for _ in 0..6 {
            let d = (x % 36) as u32;
            s.insert(0, std::char::from_digit(d, 36).unwrap_or('0'));
            x /= 36;
        }
        let id = format!("r{s}");
        if !taken.iter().any(|r| r.id == id) {
            return id;
        }
        n = n.wrapping_add(7919);
    }
}

// ── In words ────────────────────────────────────────────────────────────────

/// "10:30 PM" or "22:30"
pub fn clock_text(minutes: u32, h24: bool) -> String {
    let (h, m) = ((minutes / 60) % 24, minutes % 60);
    if h24 {
        format!("{h:02}:{m:02}")
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12}:{m:02} {}", if h < 12 { "AM" } else { "PM" })
    }
}

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

pub fn days_text(days: &[u8]) -> String {
    match days {
        [] | [0, 1, 2, 3, 4, 5, 6] => "every day".into(),
        [1, 2, 3, 4, 5] => "on weekdays".into(),
        [0, 6] => "at weekends".into(),
        d => format!("on {}", and_list(&d.iter().map(|x| DAY_NAMES[*x as usize % 7].to_string()).collect::<Vec<_>>())),
    }
}

fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn quoted(s: &str) -> String {
    format!("“{s}”")
}

pub fn trigger_text(t: &Trigger, h24: bool) -> String {
    match t {
        Trigger::Time { at, days } => format!("At {} {}", clock_text(*at, h24), days_text(days)),
        Trigger::Display { connected, pattern } => {
            let who = if pattern.is_empty() { "my monitor".to_string() } else { quoted(pattern) };
            format!("When {who} {}", if *connected { "connects" } else { "disconnects" })
        }
        Trigger::Wifi { joined, ssid } => match (joined, ssid.is_empty()) {
            (true, true) => "When I join a Wi-Fi network".into(),
            (true, false) => format!("When I join {}", quoted(ssid)),
            (false, true) => "When I leave a Wi-Fi network".into(),
            (false, false) => format!("When I leave {}", quoted(ssid)),
        },
        Trigger::Power { plugged: true } => "When I plug in the charger".into(),
        Trigger::Power { plugged: false } => "When I unplug the charger".into(),
        Trigger::Battery { below } => format!("When the battery drops below {below}%"),
        Trigger::Bluetooth { device } if device.is_empty() => "When my headphones connect".into(),
        Trigger::Bluetooth { device } => format!("When {} connects", quoted(device)),
        Trigger::App { opened, app } => format!("When {app} {}", if *opened { "opens" } else { "closes" }),
        Trigger::Login => "When I log in".into(),
        Trigger::Manual { keys, .. } if !keys.is_empty() => format!("When I run it or press {}", keys.replace("$MOD", "Super").replace("SUPER", "Super").replace("ALT", "Alt").replace("CTRL", "Ctrl").replace("SHIFT", "Shift")),
        Trigger::Manual { .. } => "When I run it".into(),
    }
}

pub fn condition_text(c: &Condition, h24: bool) -> String {
    match c {
        Condition::Time { from, to } => format!("it's between {} and {}", clock_text(*from, h24), clock_text(*to, h24)),
        Condition::Battery { on: true } => "on battery".into(),
        Condition::Battery { on: false } => "plugged in".into(),
        Condition::Displays { op, n } => {
            let d = if *n == 1 { "display" } else { "displays" };
            match op {
                Count::AtLeast => format!("at least {n} {d} are connected"),
                Count::Exactly => format!("exactly {n} {d} are connected"),
                Count::AtMost => format!("at most {n} {d} are connected"),
            }
        }
        Condition::Focus { on: true } => "Focus is on".into(),
        Condition::Focus { on: false } => "Focus is off".into(),
    }
}

pub fn power_name(mode: &str) -> &'static str {
    match mode {
        "power-saver" => "Low Power",
        "performance" => "Performance",
        _ => "Balanced",
    }
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

pub fn action_text(a: &Action) -> String {
    let on = |b: &bool| if *b { "on" } else { "off" };
    match a {
        Action::Open { app, space: 0 } => format!("open {app}"),
        Action::Open { app, space } => format!("open {app} on space {space}"),
        Action::Move { app, space } => format!("move {app} to space {space}"),
        Action::Volume { percent } => format!("set the volume to {percent}%"),
        Action::Brightness { percent } => format!("set the brightness to {percent}%"),
        Action::Focus { mode, name, on: b } => format!("turn {} {}", focus_name(mode, name), on(b)),
        Action::Look { look } => format!("switch to {}", if look == "material" { "Material" } else { "Glass" }),
        Action::Appearance { mode } => match mode.as_str() {
            "auto" => "set the appearance to Auto".into(),
            m => format!("switch to {m}"),
        },
        Action::Wallpaper { path } => format!("set the wallpaper to {}", path.rsplit('/').next().unwrap_or(path)),
        Action::Wifi { on: b } => format!("turn Wi-Fi {}", on(b)),
        Action::Bluetooth { on: b } => format!("turn Bluetooth {}", on(b)),
        Action::Power { mode } => format!("set the power mode to {}", power_name(mode)),
        Action::Url { url } => format!("open {}", host_of(url)),
        Action::Notify { title, .. } => format!("show {}", quoted(title)),
        Action::Ipc { target, func, args } => format!("run {}", quoted(&std::iter::once(target.as_str()).chain(std::iter::once(func.as_str())).chain(args.iter().map(String::as_str)).collect::<Vec<_>>().join(" "))),
        Action::Command { command } => format!("run the command {}", quoted(&command.chars().take(40).collect::<String>())),
    }
}

/// How a Focus mode is said: the name it was picked by, else the built-in
/// four's own, else its id; no mode at all is whichever is on ("Focus")
pub fn focus_name(mode: &str, name: &str) -> String {
    if !name.is_empty() {
        return name.to_string();
    }
    match mode {
        "" => "Focus".into(),
        "dnd" => "Do Not Disturb".into(),
        "work" => "Work".into(),
        "personal" => "Personal".into(),
        "sleep" => "Sleep".into(),
        m => m.into(),
    }
}

/// "When my monitor connects, open Code on space 2"
pub fn describe(r: &Rule, h24: bool) -> String {
    let mut s = trigger_text(&r.trigger, h24);
    if !r.conditions.is_empty() {
        s += &format!(", if {}", and_list(&r.conditions.iter().map(|c| condition_text(c, h24)).collect::<Vec<_>>()));
    }
    let acts: Vec<String> = r.actions.iter().map(action_text).collect();
    if !acts.is_empty() {
        s += &format!(", {}", and_list(&acts));
    }
    s
}

// ── What happened, and does a rule care ────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// a new minute: minutes after midnight, the weekday (0 Sunday)
    Time { at: u32, weekday: u8 },
    Display { connected: bool, name: String, description: String },
    Wifi { joined: bool, ssid: String },
    Power { plugged: bool },
    /// the charge went from one reading to the next (%)
    Battery { from: f64, to: f64 },
    Bluetooth { name: String, address: String, icon: String },
    /// an app's first window came, or its last went
    App { opened: bool, id: String, class: String, name: String },
    Login,
}

fn has(pattern: &str, text: &str) -> bool {
    let p = pattern.trim().to_lowercase();
    p.is_empty() || text.to_lowercase().contains(&p)
}

/// Is this the app the rule names? Its desktop id, window class or name,
/// in any case; "code" also names "com.visualstudio.code"
pub fn app_matches(pattern: &str, id: &str, class: &str, name: &str) -> bool {
    let p = pattern.trim().to_lowercase();
    if p.is_empty() {
        return false;
    }
    let last = |s: &str| s.rsplit('.').next().unwrap_or(s).to_lowercase();
    [id, class, name].iter().any(|x| !x.is_empty() && (x.to_lowercase() == p || last(x) == p))
}

/// A Bluetooth device that plays sound (BlueZ's icon: audio-headphones, audio-headset, audio-card)
pub fn is_audio(icon: &str) -> bool {
    icon.starts_with("audio")
}

pub fn matches(t: &Trigger, e: &Event) -> bool {
    match (t, e) {
        (Trigger::Time { at, days }, Event::Time { at: now, weekday }) => at == now && (days.is_empty() || days.contains(weekday)),
        (Trigger::Display { connected, pattern }, Event::Display { connected: c, name, description }) => connected == c && (has(pattern, name) || has(pattern, description)),
        (Trigger::Wifi { joined, ssid }, Event::Wifi { joined: j, ssid: s }) => joined == j && (ssid.is_empty() || ssid == s),
        (Trigger::Power { plugged }, Event::Power { plugged: p }) => plugged == p,
        (Trigger::Battery { below }, Event::Battery { from, to }) => *from >= *below as f64 && *to < *below as f64,
        (Trigger::Bluetooth { device }, Event::Bluetooth { name, address, icon }) => {
            if device.trim().is_empty() {
                is_audio(icon)
            } else {
                has(device, name) || address.eq_ignore_ascii_case(device.trim())
            }
        }
        (Trigger::App { opened, app }, Event::App { opened: o, id, class, name }) => opened == o && app_matches(app, id, class, name),
        (Trigger::Login, Event::Login) => true,
        _ => false,
    }
}

/// What the conditions look at, now
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// minutes after midnight
    pub at: u32,
    pub on_battery: bool,
    pub displays: u32,
    pub focus: bool,
}

pub fn holds(c: &Condition, f: &Facts) -> bool {
    match c {
        Condition::Time { from, to } if from <= to => f.at >= *from && f.at < *to,
        // (past midnight: 22:00–07:00)
        Condition::Time { from, to } => f.at >= *from || f.at < *to,
        Condition::Battery { on } => f.on_battery == *on,
        Condition::Displays { op: Count::AtLeast, n } => f.displays >= *n,
        Condition::Displays { op: Count::Exactly, n } => f.displays == *n,
        Condition::Displays { op: Count::AtMost, n } => f.displays <= *n,
        Condition::Focus { on } => f.focus == *on,
    }
}

pub fn all_hold(r: &Rule, f: &Facts) -> bool {
    r.conditions.iter().all(|c| holds(c, f))
}

/// The rules an event starts: on, matching, their conditions holding
pub fn due<'a>(rules: &'a [Rule], e: &Event, f: &Facts) -> Vec<&'a Rule> {
    rules.iter().filter(|r| r.enabled && matches(&r.trigger, e) && all_hold(r, f)).collect()
}

/// Search's matches among the manual rules: their phrase or name holds the
/// words typed ("run" before them is fine), two letters at least
pub fn search<'a>(rules: &'a [Rule], query: &str) -> Vec<&'a Rule> {
    let q = query.trim().to_lowercase();
    let q = q.strip_prefix("run ").map(str::trim).unwrap_or(&q).to_string();
    if q.chars().count() < 2 {
        return vec![];
    }
    rules
        .iter()
        .filter(|r| r.enabled)
        .filter(|r| match &r.trigger {
            Trigger::Manual { phrase, .. } => phrase.to_lowercase().contains(&q) || r.name.to_lowercase().contains(&q),
            _ => false,
        })
        .take(5)
        .collect()
}

/// The hotkeys the manual rules want: (rule id, keys, label)
pub fn hotkeys(rules: &[Rule]) -> Vec<(String, String, String)> {
    rules
        .iter()
        .filter(|r| r.enabled)
        .filter_map(|r| match &r.trigger {
            Trigger::Manual { keys, .. } if !keys.trim().is_empty() => Some((r.id.clone(), keys.trim().to_string(), r.name.clone())),
            _ => None,
        })
        .collect()
}

// ── Never a loop ───────────────────────────────────────────────────────────

/// After a rule runs, its own trigger is let go by this long: what its
/// actions changed (a display it turned, an app it opened) can't start it again
pub const QUIET_MS: i64 = 20_000;
/// One rule starts on its own at most this often in RULE_MS: two rules
/// that undo each other (Wi-Fi off when joined, on when left) stop flapping
pub const RULE_MAX: usize = 6;
pub const RULE_MS: i64 = 10 * 60_000;
/// More runs than this in BURST_MS (every rule together) and the automatic
/// ones stop for PAUSE_MS: rules that set each other off can't run away
pub const BURST: usize = 20;
pub const BURST_MS: i64 = 60_000;
pub const PAUSE_MS: i64 = 5 * 60_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Run,
    /// it ran a moment ago
    Quiet,
    /// it started on its own too often lately
    TooOften,
    /// automations are paused (too many runs)
    Paused,
    /// this run would be one too many: paused from now
    Burst,
}

#[derive(Clone, Debug, Default)]
pub struct Guard {
    runs: HashMap<String, VecDeque<i64>>,
    recent: VecDeque<i64>,
    paused_until: i64,
}

impl Guard {
    /// May this rule run now? `by_hand`: Run now, Search or its hotkey (a
    /// person asked: never held, but counted)
    pub fn check(&mut self, id: &str, now: i64, by_hand: bool) -> Verdict {
        while self.recent.front().is_some_and(|t| now - *t >= BURST_MS) {
            self.recent.pop_front();
        }
        if by_hand {
            return Verdict::Run;
        }
        if now < self.paused_until {
            return Verdict::Paused;
        }
        if let Some(r) = self.runs.get_mut(id) {
            while r.front().is_some_and(|t| now - *t >= RULE_MS) {
                r.pop_front();
            }
            if r.back().is_some_and(|t| now - *t < QUIET_MS) {
                return Verdict::Quiet;
            }
            if r.len() >= RULE_MAX {
                return Verdict::TooOften;
            }
        }
        if self.recent.len() >= BURST {
            self.paused_until = now + PAUSE_MS;
            return Verdict::Burst;
        }
        Verdict::Run
    }
    /// It ran (or is running) now
    pub fn ran(&mut self, id: &str, now: i64) {
        self.runs.entry(id.to_string()).or_default().push_back(now);
        self.recent.push_back(now);
    }
    pub fn paused(&self, now: i64) -> bool {
        now < self.paused_until
    }
}

// ── Templates ──────────────────────────────────────────────────────────────

/// Settings' starting points: (title, the rule without its id)
pub fn templates() -> Vec<(&'static str, Value)> {
    vec![
        (
            "Monitor connected → work layout",
            json!({"name": "Work layout", "enabled": true, "trigger": {"kind": "display", "event": "connected", "match": ""}, "conditions": [],
                   "actions": [{"kind": "open", "app": "code", "space": 2}, {"kind": "open", "app": "firefox", "space": 1}]}),
        ),
        (
            "11 pm → Do Not Disturb + dark",
            json!({"name": "Night", "enabled": true, "trigger": {"kind": "time", "at": "23:00", "days": []}, "conditions": [],
                   "actions": [{"kind": "focus", "mode": "dnd", "name": "Do Not Disturb", "on": true}, {"kind": "appearance", "mode": "dark"}]}),
        ),
        (
            "Headphones connected → volume 40%",
            json!({"name": "Headphones", "enabled": true, "trigger": {"kind": "bluetooth", "device": ""}, "conditions": [],
                   "actions": [{"kind": "volume", "percent": 40}]}),
        ),
    ]
}

/// A template as a rule of its own (a new id)
pub fn from_template(i: usize, taken: &[Rule]) -> Option<Rule> {
    let (_, mut v) = templates().into_iter().nth(i)?;
    v["id"] = json!(new_id(taken));
    rule_from(&v).ok()
}

// ── The kinds Settings offers ──────────────────────────────────────────────

/// (kind, label) of each trigger, in the builder's order
pub const TRIGGER_KINDS: &[(&str, &str)] = &[
    ("time", "At a time of day"),
    ("display", "A display connects or disconnects"),
    ("wifi", "I join or leave a Wi-Fi network"),
    ("power", "The charger is plugged in or out"),
    ("battery", "The battery drops below a level"),
    ("bluetooth", "A Bluetooth device connects"),
    ("app", "An app opens or closes"),
    ("login", "I log in"),
    ("manual", "I run it (Search or a hotkey)"),
];

pub const CONDITION_KINDS: &[(&str, &str)] = &[("time", "Time of day"), ("battery", "On battery or plugged in"), ("displays", "Number of displays"), ("focus", "Focus")];

pub const ACTION_KINDS: &[(&str, &str)] = &[
    ("open", "Open an app"),
    ("move", "Move an app's windows"),
    ("volume", "Set the volume"),
    ("brightness", "Set the brightness"),
    ("focus", "Focus mode"),
    ("look", "Switch the look"),
    ("appearance", "Light or dark"),
    ("wallpaper", "Set the wallpaper"),
    ("wifi", "Wi-Fi on or off"),
    ("bluetooth", "Bluetooth on or off"),
    ("power", "Power mode"),
    ("url", "Open a link"),
    ("notify", "Show a notification"),
    ("ipc", "Run a Tessera command"),
    ("command", "Run a shell command (advanced)"),
];

/// A trigger, condition or action of a kind with its first values
pub fn default_trigger(kind: &str) -> Value {
    match kind {
        "time" => json!({"kind": "time", "at": "09:00", "days": []}),
        "display" => json!({"kind": "display", "event": "connected", "match": ""}),
        "wifi" => json!({"kind": "wifi", "event": "joined", "ssid": ""}),
        "power" => json!({"kind": "power", "event": "plugged"}),
        "battery" => json!({"kind": "battery", "below": 20}),
        "bluetooth" => json!({"kind": "bluetooth", "device": ""}),
        "app" => json!({"kind": "app", "event": "opened", "app": ""}),
        "login" => json!({"kind": "login"}),
        _ => json!({"kind": "manual", "phrase": "", "keys": ""}),
    }
}

pub fn default_condition(kind: &str) -> Value {
    match kind {
        "time" => json!({"kind": "time", "from": "09:00", "to": "17:00"}),
        "battery" => json!({"kind": "battery", "on": true}),
        "displays" => json!({"kind": "displays", "op": "atLeast", "n": 2}),
        _ => json!({"kind": "focus", "on": false}),
    }
}

pub fn default_action(kind: &str) -> Value {
    match kind {
        "open" => json!({"kind": "open", "app": "", "space": 0}),
        "move" => json!({"kind": "move", "app": "", "space": 2}),
        "volume" => json!({"kind": "volume", "percent": 40}),
        "brightness" => json!({"kind": "brightness", "percent": 70}),
        "focus" | "dnd" => json!({"kind": "focus", "mode": "dnd", "name": "Do Not Disturb", "on": true}),
        "look" => json!({"kind": "look", "look": "glass"}),
        "appearance" => json!({"kind": "appearance", "mode": "dark"}),
        "wallpaper" => json!({"kind": "wallpaper", "path": ""}),
        "wifi" => json!({"kind": "wifi", "on": true}),
        "bluetooth" => json!({"kind": "bluetooth", "on": true}),
        "power" => json!({"kind": "power", "mode": "balanced"}),
        "url" => json!({"kind": "url", "url": "https://"}),
        "notify" => json!({"kind": "notify", "title": "", "body": ""}),
        "ipc" => json!({"kind": "ipc", "target": "panels", "func": "toggle", "args": ["controlCenter"]}),
        _ => json!({"kind": "command", "command": ""}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(v: Value) -> Rule {
        rule_from(&v).unwrap()
    }

    fn base(trigger: Value, actions: Value) -> Value {
        json!({"id": "r1", "name": "Test", "trigger": trigger, "actions": actions})
    }

    #[test]
    fn schema_reads_good_rules_and_says_why_bad_ones_are_left_out() {
        let r = rule(base(json!({"kind": "time", "at": "23:00", "days": [5, 1, 1]}), json!([{"kind": "dnd", "on": true}])));
        assert_eq!(r.trigger, Trigger::Time { at: 23 * 60, days: vec![1, 5] });
        assert!(r.enabled);
        // (written back and read again: the same rule)
        assert_eq!(rule_from(&rule_value(&r)).unwrap(), r);

        let bad = [
            (base(json!({"kind": "time", "at": "25:00"}), json!([{"kind": "dnd"}])), "at"),
            (base(json!({"kind": "time", "at": "9:00", "days": [7]}), json!([{"kind": "dnd"}])), "days"),
            (base(json!({"kind": "teleport"}), json!([{"kind": "dnd"}])), "trigger"),
            (base(json!({"kind": "login"}), json!([])), "nothing to do"),
            (base(json!({"kind": "login"}), json!([{"kind": "volume", "percent": 140}])), "percent"),
            (base(json!({"kind": "login"}), json!([{"kind": "volume", "percent": 40.5}])), "percent"),
            (base(json!({"kind": "login"}), json!([{"kind": "url", "url": "file:///etc/passwd"}])), "link"),
            (base(json!({"kind": "login"}), json!([{"kind": "url", "url": "javascript:alert(1)"}])), "link"),
            (base(json!({"kind": "login"}), json!([{"kind": "wallpaper", "path": "relative.png"}])), "full path"),
            (base(json!({"kind": "login"}), json!([{"kind": "power", "mode": "turbo"}])), "mode"),
            (base(json!({"kind": "login"}), json!([{"kind": "open", "app": ""}])), "app"),
            (base(json!({"kind": "login"}), json!([{"kind": "shell", "command": "rm -rf ~"}])), "no action"),
            (base(json!({"kind": "login"}), json!([{"kind": "command", "command": "a\nb"}])), "control characters"),
            (base(json!({"kind": "app", "event": "opened"}), json!([{"kind": "dnd"}])), "app"),
            (base(json!({"kind": "manual", "keys": "SUPER + `rm`"}), json!([{"kind": "dnd"}])), "keys"),
        ];
        for (v, why) in bad {
            let e = rule_from(&v).unwrap_err();
            assert!(e.contains(why), "{e} (wanted {why})");
        }
        assert!(rule_from(&json!({"id": "R1!", "name": "x", "trigger": {"kind": "login"}, "actions": [{"kind": "dnd"}]})).unwrap_err().contains("id"));
        assert!(rule_from(&json!({"id": "r1", "trigger": {"kind": "login"}, "actions": [{"kind": "dnd"}]})).unwrap_err().contains("name"));
        let many: Vec<Value> = (0..MAX_ACTIONS + 1).map(|_| json!({"kind": "dnd"})).collect();
        assert!(rule_from(&base(json!({"kind": "login"}), json!(many))).unwrap_err().contains("at most"));
    }

    #[test]
    fn a_file_keeps_its_good_rules() {
        let v = json!({"version": 1, "approved": ["echo hi"], "rules": [
            {"id": "a1", "name": "Good", "trigger": {"kind": "login"}, "actions": [{"kind": "dnd", "on": true}]},
            {"id": "a2", "name": "Bad", "trigger": {"kind": "login"}, "actions": [{"kind": "volume", "percent": "loud"}]},
            {"id": "a1", "name": "Twin", "trigger": {"kind": "login"}, "actions": [{"kind": "dnd"}]},
        ]});
        let b = parse(&v);
        assert_eq!(b.rules.len(), 1);
        assert_eq!(b.errors.len(), 2);
        assert!(b.errors[0].starts_with("“Bad” is left out"));
        assert!(b.errors[1].contains("same id"));
        assert_eq!(b.approved, vec!["echo hi"]);
        assert!(!b.broken);
        assert!(parse(&json!([1, 2])).broken);
        assert_eq!(parse(&Value::Null), Book::default());
    }

    #[test]
    fn the_file_is_written_private_and_whole() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("tessera-automations-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("automations.json");
        let b = Book { rules: vec![from_template(1, &[]).unwrap()], ..Default::default() };
        save_to(&p, &b).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(load_from(&p).rules, b.rules);
        // a broken file is kept aside before it's written over
        std::fs::write(&p, "{ nope").unwrap();
        assert!(load_from(&p).broken);
        save_to(&p, &b).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("automations.json.broken")).unwrap(), "{ nope");
        assert!(load_from(&d.join("missing.json")).rules.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn triggers_match_their_events() {
        let t = |v: Value| trigger_from(&v).unwrap();
        let night = t(json!({"kind": "time", "at": "23:00", "days": [1, 2, 3, 4, 5]}));
        assert!(matches(&night, &Event::Time { at: 23 * 60, weekday: 3 }));
        assert!(!matches(&night, &Event::Time { at: 23 * 60, weekday: 6 }));
        assert!(!matches(&night, &Event::Time { at: 23 * 60 + 1, weekday: 3 }));
        assert!(matches(&t(json!({"kind": "time", "at": "07:30"})), &Event::Time { at: 450, weekday: 0 }));

        let mon = t(json!({"kind": "display", "event": "connected", "match": "dell"}));
        let plug = |n: &str, d: &str, c: bool| Event::Display { connected: c, name: n.into(), description: d.into() };
        assert!(matches(&mon, &plug("DP-1", "Dell Inc. DELL U2720Q 7ABC", true)));
        assert!(!matches(&mon, &plug("DP-1", "LG Electronics 27GL850", true)));
        assert!(!matches(&mon, &plug("DP-1", "Dell Inc. DELL U2720Q", false)));
        assert!(matches(&t(json!({"kind": "display", "event": "disconnected", "match": ""})), &plug("HDMI-A-1", "", false)));
        assert!(matches(&t(json!({"kind": "display", "event": "connected", "match": "HDMI"})), &plug("HDMI-A-1", "", true)));

        let home = t(json!({"kind": "wifi", "event": "joined", "ssid": "Home"}));
        assert!(matches(&home, &Event::Wifi { joined: true, ssid: "Home".into() }));
        assert!(!matches(&home, &Event::Wifi { joined: true, ssid: "Home-5G".into() }));
        assert!(!matches(&home, &Event::Wifi { joined: false, ssid: "Home".into() }));
        assert!(matches(&t(json!({"kind": "wifi", "event": "left", "ssid": ""})), &Event::Wifi { joined: false, ssid: "Cafe".into() }));

        assert!(matches(&t(json!({"kind": "power", "event": "unplugged"})), &Event::Power { plugged: false }));
        assert!(!matches(&t(json!({"kind": "power", "event": "unplugged"})), &Event::Power { plugged: true }));

        // the battery: only on the way down past the level
        let low = t(json!({"kind": "battery", "below": 20}));
        assert!(matches(&low, &Event::Battery { from: 20.0, to: 19.0 }));
        assert!(!matches(&low, &Event::Battery { from: 19.0, to: 18.0 }));
        assert!(!matches(&low, &Event::Battery { from: 18.0, to: 25.0 }));

        let any = t(json!({"kind": "bluetooth", "device": ""}));
        let bt = |n: &str, a: &str, i: &str| Event::Bluetooth { name: n.into(), address: a.into(), icon: i.into() };
        assert!(matches(&any, &bt("WH-1000XM4", "AA:BB", "audio-headphones")));
        assert!(matches(&any, &bt("Buds", "AA:BC", "audio-headset")));
        assert!(!matches(&any, &bt("MX Master", "AA:BD", "input-mouse")));
        let sony = t(json!({"kind": "bluetooth", "device": "aa:bb"}));
        assert!(matches(&sony, &bt("WH-1000XM4", "AA:BB", "audio-headphones")));
        assert!(matches(&t(json!({"kind": "bluetooth", "device": "xm4"})), &bt("WH-1000XM4", "AA:BB", "")));

        let code = t(json!({"kind": "app", "event": "opened", "app": "code"}));
        let app = |o: bool, id: &str, c: &str, n: &str| Event::App { opened: o, id: id.into(), class: c.into(), name: n.into() };
        assert!(matches(&code, &app(true, "com.visualstudio.code", "Code", "Visual Studio Code")));
        assert!(matches(&code, &app(true, "code-oss", "code", "Code - OSS")));
        assert!(!matches(&code, &app(false, "code", "code", "Code")));
        assert!(!matches(&code, &app(true, "vscodium", "VSCodium", "VSCodium")));

        assert!(matches(&Trigger::Login, &Event::Login));
        // manual rules never start on their own
        let by_hand = t(json!({"kind": "manual", "phrase": "work"}));
        for e in [Event::Login, Event::Power { plugged: true }, Event::Time { at: 0, weekday: 0 }] {
            assert!(!matches(&by_hand, &e));
        }
    }

    #[test]
    fn conditions_hold_or_not() {
        let f = Facts { at: 23 * 60, on_battery: true, displays: 2, focus: false };
        let c = |v: Value| condition_from(&v).unwrap();
        assert!(holds(&c(json!({"kind": "time", "from": "22:00", "to": "07:00"})), &f));
        assert!(holds(&c(json!({"kind": "time", "from": "22:00", "to": "07:00"})), &Facts { at: 6 * 60, ..f.clone() }));
        assert!(!holds(&c(json!({"kind": "time", "from": "22:00", "to": "07:00"})), &Facts { at: 12 * 60, ..f.clone() }));
        assert!(!holds(&c(json!({"kind": "time", "from": "09:00", "to": "17:00"})), &f));
        assert!(holds(&c(json!({"kind": "time", "from": "09:00", "to": "17:00"})), &Facts { at: 9 * 60, ..f.clone() }));
        assert!(!holds(&c(json!({"kind": "time", "from": "09:00", "to": "17:00"})), &Facts { at: 17 * 60, ..f.clone() }));
        assert!(holds(&c(json!({"kind": "battery", "on": true})), &f));
        assert!(!holds(&c(json!({"kind": "battery", "on": false})), &f));
        assert!(holds(&c(json!({"kind": "displays", "op": "atLeast", "n": 2})), &f));
        assert!(!holds(&c(json!({"kind": "displays", "op": "atLeast", "n": 3})), &f));
        assert!(holds(&c(json!({"kind": "displays", "op": "exactly", "n": 2})), &f));
        assert!(holds(&c(json!({"kind": "displays", "op": "atMost", "n": 2})), &f));
        assert!(!holds(&c(json!({"kind": "displays", "op": "atMost", "n": 1})), &f));
        assert!(holds(&c(json!({"kind": "focus", "on": false})), &f));
        assert!(!holds(&c(json!({"kind": "focus", "on": true})), &f));
        assert!(condition_from(&json!({"kind": "displays", "op": "lots", "n": 2})).is_err());

        // due: on, matching, every condition holding
        let mut r = rule(json!({"id": "r1", "name": "x", "trigger": {"kind": "power", "event": "plugged"}, "conditions": [{"kind": "displays", "op": "atLeast", "n": 2}], "actions": [{"kind": "dnd"}]}));
        let rules = vec![r.clone()];
        assert_eq!(due(&rules, &Event::Power { plugged: true }, &f).len(), 1);
        assert!(due(&rules, &Event::Power { plugged: true }, &Facts { displays: 1, ..f.clone() }).is_empty());
        r.enabled = false;
        assert!(due(&[r], &Event::Power { plugged: true }, &f).is_empty());
    }

    #[test]
    fn the_guard_never_lets_a_rule_loop() {
        let mut g = Guard::default();
        let t0 = 1_000_000;
        assert_eq!(g.check("a", t0, false), Verdict::Run);
        g.ran("a", t0);
        // what its own actions set off comes back within the quiet time: let go
        assert_eq!(g.check("a", t0 + 500, false), Verdict::Quiet);
        assert_eq!(g.check("a", t0 + QUIET_MS - 1, false), Verdict::Quiet);
        // another rule may run; Run now always may
        assert_eq!(g.check("b", t0 + 500, false), Verdict::Run);
        assert_eq!(g.check("a", t0 + 500, true), Verdict::Run);
        assert_eq!(g.check("a", t0 + QUIET_MS, false), Verdict::Run);

        // two rules undoing each other, slower than the quiet time: each is
        // held once it has started on its own RULE_MAX times
        let mut g = Guard::default();
        let mut now = t0;
        let mut ran = 0;
        let held = loop {
            let id = if ran % 2 == 0 { "ping" } else { "pong" };
            now += QUIET_MS / 2 + 1_000;
            match g.check(id, now, false) {
                Verdict::Run => {
                    g.ran(id, now);
                    ran += 1;
                }
                Verdict::TooOften => break now,
                v => panic!("{v:?}"),
            }
            assert!(ran < 100, "never held");
        };
        assert_eq!(ran, RULE_MAX * 2);
        // (a while later it may run again)
        assert_eq!(g.check("ping", held + RULE_MS, false), Verdict::Run);

        // many rules setting each other off: the burst stops them all for a while
        let mut g = Guard::default();
        let mut now = t0;
        let mut stopped = None;
        for i in 0..100 {
            let id = format!("r{i}");
            now += 1_000;
            match g.check(&id, now, false) {
                Verdict::Run => g.ran(&id, now),
                Verdict::Burst => {
                    stopped = Some((i, now));
                    break;
                }
                v => panic!("{v:?}"),
            }
        }
        let (n, at) = stopped.expect("the burst stops it");
        assert_eq!(n, BURST);
        assert!(g.paused(at + 1));
        assert_eq!(g.check("other", at + 1, false), Verdict::Paused);
        assert_eq!(g.check("other", at + 1, true), Verdict::Run);
        assert_eq!(g.check("other", at + PAUSE_MS, false), Verdict::Run);
    }

    #[test]
    fn the_ipc_allow_list_is_all_there_is() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(ipc_allowed("panels", "toggle", &s(&["controlCenter"])).is_ok());
        assert!(ipc_allowed("panels", "toggle", &s(&["nope"])).is_err());
        assert!(ipc_allowed("panels", "toggle", &s(&[])).is_err());
        assert!(ipc_allowed("panels", "openSettings", &s(&["automations"])).is_ok());
        assert!(ipc_allowed("panels", "openSettings", &s(&["../../etc"])).is_err());
        assert!(ipc_allowed("cooldown", "on", &s(&[])).is_ok());
        assert!(ipc_allowed("cooldown", "on", &s(&["x"])).is_err());
        assert!(ipc_allowed("shortcut", "darkMode", &s(&[])).is_ok());
        assert!(ipc_allowed("lock", "lock", &s(&[])).is_ok());
        // nothing off the list: not the system's, not the shell's internals
        for (t, f) in [("system", "repairShell"), ("shortcut", "reset"), ("shortcut", "pointerDown"), ("rustui", "act"), ("lock", "unlock"), ("polkit", "preview"), ("launch", "run"), ("shell", "ready")] {
            assert!(ipc_allowed(t, f, &[]).is_err(), "{t} {f}");
        }
        // and the schema holds to it
        assert!(action_from(&json!({"kind": "ipc", "target": "launch", "func": "terminal", "args": ["sh"]})).is_err());
        assert!(action_from(&json!({"kind": "ipc", "target": "panels", "func": "show", "args": ["sidebar"]})).is_ok());
        assert!(action_from(&json!({"kind": "ipc", "target": "panels", "func": "show", "args": [1]})).is_err());
    }

    #[test]
    fn rules_read_as_sentences() {
        let r = rule(base(json!({"kind": "display", "event": "connected", "match": ""}), json!([{"kind": "open", "app": "Code", "space": 2}])));
        assert_eq!(describe(&r, true), "When my monitor connects, open Code on space 2");
        let n = from_template(1, &[]).unwrap();
        assert_eq!(describe(&n, true), "At 23:00 every day, turn Do Not Disturb on and switch to dark");
        assert_eq!(describe(&n, false), "At 11:00 PM every day, turn Do Not Disturb on and switch to dark");
        let h = from_template(2, &[]).unwrap();
        assert_eq!(describe(&h, true), "When my headphones connect, set the volume to 40%");
        let r = rule(json!({"id": "r2", "name": "x", "trigger": {"kind": "power", "event": "unplugged"}, "conditions": [{"kind": "time", "from": "09:00", "to": "17:00"}, {"kind": "focus", "on": false}],
                            "actions": [{"kind": "power", "mode": "power-saver"}, {"kind": "brightness", "percent": 50}, {"kind": "url", "url": "https://example.org/a?b"}]}));
        assert_eq!(describe(&r, true), "When I unplug the charger, if it's between 09:00 and 17:00 and Focus is off, set the power mode to Low Power, set the brightness to 50% and open example.org");
        assert_eq!(days_text(&[1, 2, 3, 4, 5]), "on weekdays");
        assert_eq!(days_text(&[0, 6]), "at weekends");
        assert_eq!(days_text(&[1, 3]), "on Mon and Wed");
        let m = rule(base(json!({"kind": "manual", "phrase": "work", "keys": "SUPER + ALT + W"}), json!([{"kind": "dnd"}])));
        assert_eq!(trigger_text(&m.trigger, true), "When I run it or press Super + Alt + W");
    }

    #[test]
    fn templates_are_valid_rules() {
        let mut taken = Vec::new();
        for i in 0..templates().len() {
            let r = from_template(i, &taken).expect("a template reads as a rule");
            assert!(valid_id(&r.id));
            assert!(!taken.iter().any(|t: &Rule| t.id == r.id));
            taken.push(r);
        }
        // and every kind the builder offers starts valid where it needs nothing typed
        for (k, _) in TRIGGER_KINDS {
            let ok = trigger_from(&default_trigger(k)).is_ok();
            assert_eq!(ok, *k != "app", "{k}");
        }
        for (k, _) in CONDITION_KINDS {
            assert!(condition_from(&default_condition(k)).is_ok(), "{k}");
        }
        for (k, _) in ACTION_KINDS {
            let ok = action_from(&default_action(k)).is_ok();
            assert_eq!(ok, !["open", "move", "wallpaper", "url", "notify", "command"].contains(k), "{k}");
        }
    }

    #[test]
    fn search_finds_manual_rules_by_name() {
        let mut rules = vec![
            rule(json!({"id": "m1", "name": "Work mode", "trigger": {"kind": "manual", "phrase": "", "keys": ""}, "actions": [{"kind": "dnd"}]})),
            rule(json!({"id": "m2", "name": "Movie", "trigger": {"kind": "manual", "phrase": "cinema night", "keys": "SUPER + ALT + M"}, "actions": [{"kind": "dnd"}]})),
            rule(json!({"id": "t1", "name": "Work at nine", "trigger": {"kind": "time", "at": "09:00"}, "actions": [{"kind": "dnd"}]})),
        ];
        assert_eq!(search(&rules, "work").iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["m1"]);
        assert_eq!(search(&rules, "run cinema").iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["m2"]);
        assert!(search(&rules, "w").is_empty());
        assert_eq!(hotkeys(&rules), vec![("m2".into(), "SUPER + ALT + M".into(), "Movie".into())]);
        rules[1].enabled = false;
        assert!(search(&rules, "cinema").is_empty());
        assert!(hotkeys(&rules).is_empty());
    }

    #[test]
    fn clock_and_days() {
        assert_eq!(parse_hm("23:05"), Some(1385));
        assert_eq!(parse_hm("7:00"), Some(420));
        assert_eq!(parse_hm("24:00"), None);
        assert_eq!(parse_hm("12:60"), None);
        assert_eq!(parse_hm("noon"), None);
        assert_eq!(hm(1385), "23:05");
        assert_eq!(clock_text(0, false), "12:00 AM");
    }

    #[test]
    fn any_focus_mode_on_or_off_and_the_older_dnd_still_reads() {
        let a = |v: Value| action_from(&v).unwrap();
        // the older action: Do Not Disturb on; off is Focus off, whatever mode is on
        assert_eq!(a(json!({"kind": "dnd"})), Action::Focus { mode: "dnd".into(), name: "Do Not Disturb".into(), on: true });
        assert_eq!(a(json!({"kind": "dnd", "on": false})), Action::Focus { mode: String::new(), name: String::new(), on: false });
        assert_eq!(action_text(&a(json!({"kind": "dnd", "on": false}))), "turn Focus off");
        // any mode, by its id; said by the name it was picked by
        let w = a(json!({"kind": "focus", "mode": "reading-1733", "name": "Reading", "on": true}));
        assert_eq!(w, Action::Focus { mode: "reading-1733".into(), name: "Reading".into(), on: true });
        assert_eq!(action_text(&w), "turn Reading on");
        assert_eq!(action_text(&a(json!({"kind": "focus", "mode": "work", "on": false}))), "turn Work off");
        // (written back as the new kind, and read the same again)
        assert_eq!(action_from(&action_value(&w)).unwrap(), w);
        let old = a(json!({"kind": "dnd", "on": true}));
        assert_eq!(action_value(&old)["kind"], "focus");
        assert_eq!(action_from(&action_value(&old)).unwrap(), old);
        // on with no mode: Do Not Disturb; a mode that isn't an id is refused
        assert_eq!(a(json!({"kind": "focus", "on": true})), Action::Focus { mode: "dnd".into(), name: String::new(), on: true });
        assert!(action_from(&json!({"kind": "focus", "mode": "../x", "on": true})).unwrap_err().contains("mode"));
        assert!(action_from(&json!({"kind": "focus", "mode": "work", "on": "yes"})).unwrap_err().contains("on"));
        assert_eq!(action_from(&default_action("focus")).unwrap(), Action::Focus { mode: "dnd".into(), name: "Do Not Disturb".into(), on: true });
    }
}
