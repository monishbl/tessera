//! Voice commands' words → actions, all pure (no host, no I/O), so the
//! voice service, the island assistant (its tools are these actions:
//! assistant/tools.rs) and the tests share one copy:
//!
//!   parse(text)        the fast local rules: "open Firefox", "go to space 3",
//!                      "set a timer for 10 minutes", "wifi off", "volume 40"…
//!   Action             the fixed, allow-listed set of things a voice (or the
//!                      assistant's model) may ask for; nothing else can ever be run
//!   from_json / to_json  the same as JSON, `{"action": "app.open", "app": "Firefox"}`:
//!                      from_json rejects an unknown action, an unknown field,
//!                      a wrong type or a value out of range (what an AI says
//!                      is checked here before anything happens)
//!   needs_confirm      the confirmation policy: closing or quitting apps,
//!                      turning a connection off, changing a setting, cancelling a timer
//!   describe           "open Firefox" (the island's "I'll open Firefox")
//!   yes_no             "yes" / "no thanks" as an answer to a confirmation
//!   after_wake         "Hey Tessera, open Firefox" → Some("open firefox")
//!   find_app           an app's name as said → its desktop entry
//!   Endpoint           when someone has stopped talking (the wake word's
//!                      listening has no key to let go of)

use serde_json::{json, Map, Value};

/// One thing to do. Field values are already checked (ranges, lengths).
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// start it, or bring it forward when it's open
    OpenApp { app: String },
    SwitchApp { app: String },
    /// an app's windows ("" : the window in front)
    CloseApp { app: String },
    QuitApp { app: String },
    GoSpace { n: u32 },
    MoveWindow { n: u32 },
    Timer { secs: u32, label: String },
    /// Do Not Disturb (minutes 0: until turned off)
    Dnd { on: bool, minutes: u32 },
    Wifi { on: bool },
    Bluetooth { on: bool },
    Volume { level: u32 },
    VolumeStep { up: bool },
    Mute { on: bool },
    Brightness { level: u32 },
    BrightnessStep { up: bool },
    WebSearch { query: String },
    Lock,
    Screenshot { area: bool },
    Appearance { dark: bool },
    // (the assistant's: what it reads, and a few more settings)
    /// a web page's text, for the model (an http or https link)
    ReadPage { url: String },
    /// at hour:minute today (tomorrow once past), or in some minutes
    Reminder { text: String, at: Option<(u32, u32)>, in_minutes: u32 },
    Weather,
    /// today, tomorrow or YYYY-MM-DD
    Calendar { day: String },
    /// only when you said "use clipboard" (the assistant's policy)
    ReadClipboard,
    /// the next timer or reminder
    CancelTimer,
    KeepAwake { on: bool },
    NightLight { on: bool },
}

// ── The schema ──────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// a string up to this many characters
    Str(usize),
    Int(i64, i64),
    Bool,
}

/// (field, kind, required)
pub type Field = (&'static str, Kind, bool);

const APP: Field = ("app", Kind::Str(64), true);
const ON: Field = ("on", Kind::Bool, true);
const UP: Field = ("up", Kind::Bool, true);
const LEVEL: Field = ("level", Kind::Int(0, 100), true);
const SPACE: Field = ("n", Kind::Int(1, 10), true);

/// Every action there is, its fields and what each is for (the AI's prompt)
pub const ACTIONS: &[(&str, &[Field], &str)] = &[
    ("app.open", &[APP], "open an app (or bring it forward)"),
    ("app.switch", &[APP], "switch to an open app"),
    ("app.close", &[("app", Kind::Str(64), false)], "close an app's windows; no app: the window in front"),
    ("app.quit", &[APP], "quit an app"),
    ("space.go", &[SPACE], "go to space (workspace) n"),
    ("window.toSpace", &[SPACE], "move the window in front to space n"),
    ("timer.start", &[("seconds", Kind::Int(1, 360_000), true), ("label", Kind::Str(40), false)], "start a timer"),
    ("dnd.set", &[ON, ("minutes", Kind::Int(0, 1440), false)], "Do Not Disturb on or off, optionally for some minutes"),
    ("wifi.set", &[ON], "Wi-Fi on or off"),
    ("bluetooth.set", &[ON], "Bluetooth on or off"),
    ("volume.set", &[LEVEL], "set the volume, 0-100"),
    ("volume.step", &[UP], "volume a step up or down"),
    ("volume.mute", &[ON], "mute or unmute"),
    ("brightness.set", &[LEVEL], "set the screen brightness, 0-100"),
    ("brightness.step", &[UP], "brightness a step up or down"),
    ("web.search", &[("query", Kind::Str(200), true)], "search the web"),
    ("screen.lock", &[], "lock the screen"),
    ("screen.screenshot", &[("area", Kind::Bool, false)], "take a screenshot (area: pick a part)"),
    ("appearance.set", &[("dark", Kind::Bool, true)], "dark or light appearance"),
    ("web.read", &[("url", Kind::Str(500), true)], "read a web page's text (an http or https link)"),
    ("reminder.set", &[("text", Kind::Str(120), true), ("at", Kind::Str(8), false), ("inMinutes", Kind::Int(1, 10_080), false)], "remind at a time today or tomorrow (at: HH:MM, 24-hour) or in some minutes"),
    ("weather.get", &[], "the weather now and today's forecast where the user is"),
    ("calendar.get", &[("day", Kind::Str(10), false)], "the user's calendar events on a day (today, tomorrow or YYYY-MM-DD)"),
    ("clipboard.read", &[], "the text on the clipboard (only when the user said to use the clipboard)"),
    ("timer.cancel", &[], "cancel the next timer or reminder"),
    ("keepAwake.set", &[ON], "keep the computer awake, on or off"),
    ("nightLight.set", &[ON], "night light on or off"),
];

/// "17:30", "5:30 pm", "9" → (hour, minute)
pub fn clock(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().to_lowercase();
    let (pm, am) = (s.ends_with("pm"), s.ends_with("am"));
    let s = s.trim_end_matches("pm").trim_end_matches("am").trim();
    let (h, m) = s.split_once(':').unwrap_or((s, "0"));
    let (mut h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    if (pm || am) && !(1..=12).contains(&h) {
        return None;
    }
    if pm && h < 12 {
        h += 12;
    }
    if am && h == 12 {
        h = 0;
    }
    (h < 24 && m < 60).then_some((h, m))
}

/// A web link that may be read or opened: http(s), with a host, no spaces
pub fn web_link(u: &str) -> bool {
    let rest = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://"));
    rest.is_some_and(|r| !r.split(['/', '?', '#']).next().unwrap_or("").is_empty()) && !u.contains(char::is_whitespace)
}

/// A calendar day as asked: today, tomorrow, or a real YYYY-MM-DD
pub fn day_ok(d: &str) -> bool {
    match d {
        "" | "today" | "tomorrow" => true,
        _ => {
            let p: Vec<i32> = d.split('-').filter_map(|x| x.parse().ok()).collect();
            matches!(p.as_slice(), [y, m, dd] if (1970..=2200).contains(y) && (1..=12).contains(m) && (1..=31).contains(dd))
        }
    }
}

/// What an AI says when nothing fits
pub const NONE: &str = "none";

/// Why from_json said no
#[derive(Clone, Debug, PartialEq)]
pub enum Reject {
    /// the model said nothing fits (`{"action": "none"}`)
    Nothing,
    Bad(String),
}

fn bad<T>(s: impl Into<String>) -> Result<T, Reject> {
    Err(Reject::Bad(s.into()))
}

/// Text that may go into an action: trimmed, no control characters
fn clean(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.chars().any(char::is_control)).then(|| t.to_string())
}

/// A JSON action, checked against the schema
pub fn from_json(v: &Value) -> Result<Action, Reject> {
    let Some(o) = v.as_object() else { return bad("not an object") };
    let Some(name) = o.get("action").and_then(Value::as_str) else { return bad("no action") };
    if name == NONE {
        return Err(Reject::Nothing);
    }
    let Some((_, fields, _)) = ACTIONS.iter().find(|a| a.0 == name) else { return bad(format!("unknown action {name}")) };
    for k in o.keys() {
        if k != "action" && !fields.iter().any(|f| f.0 == k) {
            return bad(format!("unknown field {k}"));
        }
    }
    let mut s = Map::new();
    for (f, kind, required) in fields.iter() {
        let Some(x) = o.get(*f).filter(|x| !x.is_null()) else {
            if *required {
                return bad(format!("{f} is missing"));
            }
            continue;
        };
        let ok = match kind {
            Kind::Str(max) => match x.as_str().and_then(clean) {
                Some(t) if t.chars().count() <= *max && !(*required && t.is_empty()) => Some(json!(t)),
                _ => None,
            },
            // (a whole number, as a number: "3" or 2.5 aren't)
            Kind::Int(lo, hi) => x.as_i64().or_else(|| x.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)).filter(|n| (*lo..=*hi).contains(n)).map(|n| json!(n)),
            Kind::Bool => x.as_bool().map(|b| json!(b)),
        };
        match ok {
            Some(v) => {
                s.insert(f.to_string(), v);
            }
            None => return bad(format!("{f} isn't right")),
        }
    }
    let st = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let n = |k: &str| s.get(k).and_then(Value::as_i64).unwrap_or(0) as u32;
    let b = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(false);
    Ok(match name {
        "app.open" => Action::OpenApp { app: st("app") },
        "app.switch" => Action::SwitchApp { app: st("app") },
        "app.close" => Action::CloseApp { app: st("app") },
        "app.quit" => Action::QuitApp { app: st("app") },
        "space.go" => Action::GoSpace { n: n("n") },
        "window.toSpace" => Action::MoveWindow { n: n("n") },
        "timer.start" => Action::Timer { secs: n("seconds"), label: st("label") },
        "dnd.set" => Action::Dnd { on: b("on"), minutes: n("minutes") },
        "wifi.set" => Action::Wifi { on: b("on") },
        "bluetooth.set" => Action::Bluetooth { on: b("on") },
        "volume.set" => Action::Volume { level: n("level") },
        "volume.step" => Action::VolumeStep { up: b("up") },
        "volume.mute" => Action::Mute { on: b("on") },
        "brightness.set" => Action::Brightness { level: n("level") },
        "brightness.step" => Action::BrightnessStep { up: b("up") },
        "web.search" => Action::WebSearch { query: st("query") },
        "screen.lock" => Action::Lock,
        "screen.screenshot" => Action::Screenshot { area: b("area") },
        "appearance.set" => Action::Appearance { dark: b("dark") },
        "web.read" => {
            let url = st("url");
            if !web_link(&url) {
                return bad("only http and https pages can be read");
            }
            Action::ReadPage { url }
        }
        "reminder.set" => {
            let at = st("at");
            let at = if at.is_empty() { None } else { Some(clock(&at).ok_or(Reject::Bad("the time should be HH:MM".into()))?) };
            if at.is_none() && n("inMinutes") == 0 {
                return bad("say when: at HH:MM, or in some minutes");
            }
            Action::Reminder { text: st("text"), at, in_minutes: n("inMinutes") }
        }
        "weather.get" => Action::Weather,
        "calendar.get" => {
            let day = st("day").to_lowercase();
            if !day_ok(&day) {
                return bad("the day should be today, tomorrow or YYYY-MM-DD");
            }
            Action::Calendar { day: if day.is_empty() { "today".into() } else { day } }
        }
        "clipboard.read" => Action::ReadClipboard,
        "timer.cancel" => Action::CancelTimer,
        "keepAwake.set" => Action::KeepAwake { on: b("on") },
        "nightLight.set" => Action::NightLight { on: b("on") },
        _ => return bad(format!("unknown action {name}")),
    })
}

/// The action as JSON (from_json reads it back the same)
pub fn to_json(a: &Action) -> Value {
    match a {
        Action::OpenApp { app } => json!({"action": "app.open", "app": app}),
        Action::SwitchApp { app } => json!({"action": "app.switch", "app": app}),
        Action::CloseApp { app } => json!({"action": "app.close", "app": app}),
        Action::QuitApp { app } => json!({"action": "app.quit", "app": app}),
        Action::GoSpace { n } => json!({"action": "space.go", "n": n}),
        Action::MoveWindow { n } => json!({"action": "window.toSpace", "n": n}),
        Action::Timer { secs, label } => json!({"action": "timer.start", "seconds": secs, "label": label}),
        Action::Dnd { on, minutes } => json!({"action": "dnd.set", "on": on, "minutes": minutes}),
        Action::Wifi { on } => json!({"action": "wifi.set", "on": on}),
        Action::Bluetooth { on } => json!({"action": "bluetooth.set", "on": on}),
        Action::Volume { level } => json!({"action": "volume.set", "level": level}),
        Action::VolumeStep { up } => json!({"action": "volume.step", "up": up}),
        Action::Mute { on } => json!({"action": "volume.mute", "on": on}),
        Action::Brightness { level } => json!({"action": "brightness.set", "level": level}),
        Action::BrightnessStep { up } => json!({"action": "brightness.step", "up": up}),
        Action::WebSearch { query } => json!({"action": "web.search", "query": query}),
        Action::Lock => json!({"action": "screen.lock"}),
        Action::Screenshot { area } => json!({"action": "screen.screenshot", "area": area}),
        Action::Appearance { dark } => json!({"action": "appearance.set", "dark": dark}),
        Action::ReadPage { url } => json!({"action": "web.read", "url": url}),
        Action::Reminder { text, at, in_minutes } => {
            let mut v = json!({"action": "reminder.set", "text": text});
            if let Some((h, m)) = at {
                v["at"] = json!(format!("{h:02}:{m:02}"));
            }
            if *in_minutes > 0 {
                v["inMinutes"] = json!(in_minutes);
            }
            v
        }
        Action::Weather => json!({"action": "weather.get"}),
        Action::Calendar { day } => json!({"action": "calendar.get", "day": day}),
        Action::ReadClipboard => json!({"action": "clipboard.read"}),
        Action::CancelTimer => json!({"action": "timer.cancel"}),
        Action::KeepAwake { on } => json!({"action": "keepAwake.set", "on": on}),
        Action::NightLight { on } => json!({"action": "nightLight.set", "on": on}),
    }
}

// ── The confirmation policy ─────────────────────────────────────────────

/// Risky: it needs one click or a "yes" first (closing or quitting apps,
/// cutting a connection, changing a setting, cancelling a timer). The rest
/// run after a short moment with Undo (voice), or at once (the assistant).
pub fn needs_confirm(a: &Action) -> bool {
    matches!(
        a,
        Action::CloseApp { .. } | Action::QuitApp { .. } | Action::Wifi { on: false } | Action::Bluetooth { on: false } | Action::Appearance { .. } | Action::KeepAwake { .. } | Action::NightLight { .. } | Action::CancelTimer
    )
}

/// What it'll do, in a few words ("open Firefox"): the island's
/// "I'll open Firefox" and "Close Firefox?"
pub fn describe(a: &Action) -> String {
    let short = |s: &str| {
        let s = s.trim();
        if s.chars().count() > 24 {
            format!("{}…", s.chars().take(23).collect::<String>())
        } else {
            s.to_string()
        }
    };
    let on = |b: &bool| if *b { "on" } else { "off" };
    match a {
        Action::OpenApp { app } => format!("open {}", short(app)),
        Action::SwitchApp { app } => format!("switch to {}", short(app)),
        Action::CloseApp { app } if app.is_empty() => "close this window".into(),
        Action::CloseApp { app } => format!("close {}", short(app)),
        Action::QuitApp { app } => format!("quit {}", short(app)),
        Action::GoSpace { n } => format!("go to space {n}"),
        Action::MoveWindow { n } => format!("move this window to space {n}"),
        Action::Timer { secs, label } => format!("start a {}timer for {}", if label.is_empty() { String::new() } else { format!("{} ", short(label)) }, duration_words(*secs)),
        Action::Dnd { on: true, minutes: 0 } => "turn on Do Not Disturb".into(),
        Action::Dnd { on: true, minutes } => format!("turn on Do Not Disturb for {}", duration_words(minutes * 60)),
        Action::Dnd { on: false, .. } => "turn off Do Not Disturb".into(),
        Action::Wifi { on: o } => format!("turn Wi-Fi {}", on(o)),
        Action::Bluetooth { on: o } => format!("turn Bluetooth {}", on(o)),
        Action::Volume { level } => format!("set the volume to {level}%"),
        Action::VolumeStep { up } => format!("turn the volume {}", if *up { "up" } else { "down" }),
        Action::Mute { on: true } => "mute the sound".into(),
        Action::Mute { on: false } => "unmute the sound".into(),
        Action::Brightness { level } => format!("set the brightness to {level}%"),
        Action::BrightnessStep { up } => format!("turn the brightness {}", if *up { "up" } else { "down" }),
        Action::WebSearch { query } => format!("search the web for “{}”", short(query)),
        Action::Lock => "lock the screen".into(),
        Action::Screenshot { area: false } => "take a screenshot".into(),
        Action::Screenshot { area: true } => "take a screenshot of an area".into(),
        Action::Appearance { dark } => format!("switch to {} appearance", if *dark { "dark" } else { "light" }),
        Action::ReadPage { url } => format!("read {}", short(&site(url))),
        Action::Reminder { text, at: Some((h, m)), .. } => format!("remind you at {h}:{m:02}: {}", short(text)),
        Action::Reminder { text, in_minutes, .. } => format!("remind you in {}: {}", duration_words(in_minutes * 60), short(text)),
        Action::Weather => "check the weather".into(),
        Action::Calendar { day } => format!("look at your calendar for {day}"),
        Action::ReadClipboard => "read the clipboard".into(),
        Action::CancelTimer => "cancel the next timer or reminder".into(),
        Action::KeepAwake { on: o } => format!("turn keep awake {}", on(o)),
        Action::NightLight { on: o } => format!("turn night light {}", on(o)),
    }
}

/// A link's site, for "Reading en.wikipedia.org"
pub fn site(url: &str) -> String {
    let r = url.trim().strip_prefix("https://").or_else(|| url.trim().strip_prefix("http://")).unwrap_or(url);
    let h = r.split(['/', '?', '#']).next().unwrap_or("");
    h.strip_prefix("www.").unwrap_or(h).to_string()
}

/// The first letter in capitals ("Close Firefox?")
pub fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// "10 minutes", "1 hour 30 minutes", "45 seconds"
pub fn duration_words(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    let part = |n: u32, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    let mut out = Vec::new();
    if h > 0 {
        out.push(part(h, "hour"));
    }
    if m > 0 {
        out.push(part(m, "minute"));
    }
    if s > 0 || out.is_empty() {
        out.push(part(s, "second"));
    }
    out.join(" ")
}

// ── The words ───────────────────────────────────────────────────────────

/// Lower case, no punctuation (but % and '), "wi-fi" as "wi fi", digits
/// apart from letters ("10min" → "10 min"), number words as digits
pub fn normalize(text: &str) -> Vec<String> {
    numbers(tokens(text))
}

/// The same without the number words turned into digits (a web search's words)
fn tokens(text: &str) -> Vec<String> {
    let mut s = String::with_capacity(text.len() + 8);
    let mut prev = ' ';
    for c in text.to_lowercase().chars() {
        let c = if c.is_alphanumeric() || c == '%' || c == '\'' { c } else { ' ' };
        if c != ' ' && prev != ' ' && (c.is_ascii_digit() != prev.is_ascii_digit()) && c != '%' && c != '\'' && prev != '\'' {
            s.push(' ');
        }
        s.push(c);
        prev = c;
    }
    s.split_whitespace().map(|w| w.trim_matches('\'').to_string()).filter(|w| !w.is_empty()).collect()
}

fn small_number(w: &str) -> Option<u32> {
    const ONES: &[&str] = &["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];
    const ORD: &[&str] = &["zeroth", "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];
    if let Some(i) = ONES.iter().position(|x| *x == w) {
        return Some(i as u32);
    }
    // (ordinals only as spaces: "the third space"; "second" alone is a unit)
    if w != "second" {
        if let Some(i) = ORD.iter().position(|x| *x == w) {
            return Some(i as u32);
        }
    }
    None
}

fn tens(w: &str) -> Option<u32> {
    ["twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"].iter().position(|x| *x == w).map(|i| 20 + 10 * i as u32)
}

/// Number words as digits: "twenty five" → "25", "one hundred" → "100"
fn numbers(words: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let mut n: Option<u32> = None;
        let mut used = 1;
        if let Some(t) = tens(w) {
            n = Some(t);
            if let Some(o) = words.get(i + 1).and_then(|x| small_number(x)).filter(|o| (1..10).contains(o)) {
                n = Some(t + o);
                used = 2;
            }
        } else if let Some(o) = small_number(w) {
            n = Some(o);
        }
        if let Some(v) = n {
            if words.get(i + used).map(String::as_str) == Some("hundred") {
                n = Some(v * 100);
                used += 1;
            }
        } else if w == "hundred" {
            n = Some(100);
        }
        match n {
            Some(v) => out.push(v.to_string()),
            None => out.push(w.to_string()),
        }
        i += used;
    }
    out
}

/// Politeness and the wake word, before and after: what's left is the command
fn strip_filler(mut w: Vec<String>) -> Vec<String> {
    const LEADS: &[&[&str]] = &[
        &["hey", "tessera"], &["ok", "tessera"], &["okay", "tessera"], &["tessera"], &["please"], &["can", "you"], &["could", "you"], &["would", "you"],
        &["will", "you"], &["i", "want", "to"], &["i'd", "like", "to"], &["i", "would", "like", "to"], &["i", "want", "you", "to"], &["go", "ahead", "and"], &["just"], &["ok"], &["okay"], &["hey"], &["um"], &["uh"], &["so"],
    ];
    const TAILS: &[&[&str]] = &[&["please"], &["for", "me"], &["now"], &["right", "now"], &["thanks"], &["thank", "you"]];
    loop {
        let before = w.len();
        for l in LEADS {
            if w.len() > l.len() && w.iter().zip(l.iter()).all(|(a, b)| a == b) {
                w.drain(..l.len());
            }
        }
        for t in TAILS {
            if w.len() > t.len() && w[w.len() - t.len()..].iter().zip(t.iter()).all(|(a, b)| a == b) {
                w.truncate(w.len() - t.len());
            }
        }
        if w.len() == before {
            return w;
        }
    }
}

fn has(w: &[String], word: &str) -> bool {
    w.iter().any(|x| x == word)
}

fn has_seq(w: &[String], seq: &[&str]) -> bool {
    w.windows(seq.len()).any(|win| win.iter().zip(seq).all(|(a, b)| a == b))
}

fn starts(w: &[String], seq: &[&str]) -> bool {
    w.len() >= seq.len() && w.iter().zip(seq).all(|(a, b)| a == b)
}

fn num(w: &str) -> Option<u32> {
    w.trim_end_matches('%').parse().ok()
}

/// A duration in the words ("10 minutes", "an hour and a half", "1 hour 30
/// minutes", "half an hour", "90 seconds"): seconds, 0 when there's none
pub fn duration(w: &[String]) -> u32 {
    let unit = |u: &str| -> Option<u32> {
        Some(match u {
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            _ => return None,
        })
    };
    let mut total = 0u32;
    let mut i = 0;
    while i < w.len() {
        if has_seq(&w[i..(i + 3).min(w.len())], &["half", "an", "hour"]) && w[i] == "half" {
            total += 1800;
            i += 3;
            continue;
        }
        let n = num(&w[i]).or_else(|| matches!(w[i].as_str(), "a" | "an").then_some(1));
        if let (Some(n), Some(u)) = (n, w.get(i + 1).and_then(|u| unit(u))) {
            total = total.saturating_add(n.saturating_mul(u));
            // "an hour and a half"
            if w.get(i + 2).map(String::as_str) == Some("and") && w.get(i + 3).map(String::as_str) == Some("a") && w.get(i + 4).map(String::as_str) == Some("half") {
                total += u / 2;
                i += 5;
                continue;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    total
}

/// On or off, as said ("turn on", "enable", "off", "disconnect")
fn on_off(w: &[String]) -> Option<bool> {
    let off = ["off", "disable", "disabled", "deactivate", "stop", "end", "disconnect"].iter().any(|x| has(w, x));
    let on = ["on", "enable", "enabled", "activate", "start", "connect"].iter().any(|x| has(w, x));
    match (on, off) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// Up or down, as said ("louder", "turn it down", "increase")
fn up_down(w: &[String]) -> Option<bool> {
    let up = ["up", "louder", "increase", "raise", "higher", "brighter", "more"].iter().any(|x| has(w, x));
    let down = ["down", "quieter", "softer", "decrease", "lower", "dimmer", "dim", "less", "darker"].iter().any(|x| has(w, x));
    match (up, down) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// A level in the words: "40", "40%", "40 percent", "max", "half"
fn level(w: &[String]) -> Option<u32> {
    if ["max", "maximum", "full", "100%"].iter().any(|x| has(w, x)) {
        return Some(100);
    }
    if has(w, "half") {
        return Some(50);
    }
    if has(w, "minimum") || has(w, "zero") {
        return Some(0);
    }
    w.iter().filter_map(|x| num(x)).find(|n| *n <= 100)
}

/// A space's number after "space", "workspace" or "desktop" ("space 3",
/// "the third desktop", "workspace number 2")
fn space_number(w: &[String]) -> Option<u32> {
    let at = w.iter().position(|x| matches!(x.as_str(), "space" | "workspace" | "desktop"))?;
    let after = w.get(at + 1).map(String::as_str);
    let n = match after {
        Some("number") => w.get(at + 2).and_then(|x| num(x)),
        Some(x) => num(x),
        None => None,
    }
    .or_else(|| at.checked_sub(1).and_then(|b| num(&w[b])))?;
    (1..=10).contains(&n).then_some(n)
}

/// What's left of an app's name ("the firefox app" → "firefox")
fn app_name(w: &[String]) -> String {
    let mut v: Vec<&str> = w.iter().map(String::as_str).collect();
    while v.first().is_some_and(|x| ["the", "my", "a", "an", "up", "all"].contains(x)) {
        v.remove(0);
    }
    while v.last().is_some_and(|x| ["app", "application", "program", "window", "windows"].contains(x)) {
        v.pop();
    }
    v.join(" ")
}

/// The fast local rules: an action for the words, or None (the AI's turn)
pub fn parse(text: &str) -> Option<Action> {
    let w = strip_filler(normalize(text));
    if w.is_empty() {
        return None;
    }

    // Timers: "set a timer for 10 minutes", "pasta timer 5 min", "timer for an hour"
    if has(&w, "timer") || has(&w, "countdown") {
        let secs = duration(&w);
        if secs == 0 || secs > 360_000 {
            return None;
        }
        const FILL: &[&str] = &[
            "set", "a", "an", "start", "the", "me", "make", "create", "new", "timer", "countdown", "for", "of", "up", "please", "and", "half", "h", "hr", "hrs", "hour", "hours", "m", "min", "mins", "minute",
            "minutes", "s", "sec", "secs", "second", "seconds",
        ];
        let before = w.iter().position(|x| x == "timer" || x == "countdown").unwrap_or(0);
        let label: Vec<&str> = w[..before].iter().map(String::as_str).filter(|x| !FILL.contains(x) && num(x).is_none()).collect();
        return Some(Action::Timer { secs, label: label.join(" ") });
    }
    // Screenshots
    if has(&w, "screenshot") || has_seq(&w, &["screen", "shot"]) || has_seq(&w, &["capture", "the", "screen"]) || has_seq(&w, &["capture", "my", "screen"]) {
        let area = ["area", "region", "part", "selection", "portion"].iter().any(|x| has(&w, x));
        return Some(Action::Screenshot { area });
    }
    // Lock
    if w[0] == "lock" && w.len() <= 4 && (w.len() == 1 || ["screen", "computer", "laptop", "pc", "it", "session", "desktop"].iter().any(|x| has(&w, x))) {
        return Some(Action::Lock);
    }
    // Do Not Disturb
    if has_seq(&w, &["do", "not", "disturb"]) || has(&w, "dnd") || has_seq(&w, &["don't", "disturb"]) {
        let on = on_off(&w).unwrap_or(!(has(&w, "stop") || has(&w, "end")));
        let minutes = duration(&w) / 60;
        return Some(Action::Dnd { on, minutes: if on { minutes.min(1440) } else { 0 } });
    }
    // Wi-Fi and Bluetooth
    let wifi = has(&w, "wifi") || has_seq(&w, &["wi", "fi"]) || has(&w, "wireless");
    let bt = has(&w, "bluetooth") || has_seq(&w, &["blue", "tooth"]);
    if wifi != bt {
        let on = on_off(&w)?;
        return Some(if wifi { Action::Wifi { on } } else { Action::Bluetooth { on } });
    }
    // Dark and light appearance
    if has_seq(&w, &["dark", "mode"]) || has_seq(&w, &["dark", "theme"]) || has_seq(&w, &["dark", "appearance"]) {
        let off = has(&w, "off") || has(&w, "disable");
        return Some(Action::Appearance { dark: !off });
    }
    if has_seq(&w, &["light", "mode"]) || has_seq(&w, &["light", "theme"]) || has_seq(&w, &["light", "appearance"]) {
        let off = has(&w, "off") || has(&w, "disable");
        return Some(Action::Appearance { dark: off });
    }
    // Sound
    if has(&w, "unmute") {
        return Some(Action::Mute { on: false });
    }
    if w[0] == "mute" || has_seq(&w, &["mute", "the"]) || has_seq(&w, &["turn", "off", "the", "sound"]) {
        return Some(Action::Mute { on: true });
    }
    if has(&w, "volume") || has(&w, "louder") || has(&w, "quieter") || (has(&w, "sound") && up_down(&w).is_some()) {
        if let Some(l) = (has(&w, "to") || has(&w, "at") || has(&w, "volume")).then(|| level(&w)).flatten() {
            if !(has(&w, "up") || has(&w, "down")) || w.iter().any(|x| num(x).is_some()) {
                return Some(Action::Volume { level: l });
            }
        }
        return up_down(&w).map(|up| Action::VolumeStep { up });
    }
    // Brightness
    if has(&w, "brightness") || has(&w, "brighter") || has(&w, "dimmer") || (has(&w, "screen") && (has(&w, "dim") || has(&w, "darker"))) {
        if let Some(l) = level(&w) {
            if !(has(&w, "up") || has(&w, "down")) || w.iter().any(|x| num(x).is_some()) {
                return Some(Action::Brightness { level: l });
            }
        }
        return up_down(&w).map(|up| Action::BrightnessStep { up });
    }
    // Web search: "search the web for …", "google …", "look up …"
    let raw = strip_filler(tokens(text));
    for lead in [
        &["search", "the", "web", "for"][..], &["search", "the", "internet", "for"], &["search", "online", "for"], &["search", "google", "for"], &["search", "for"], &["web", "search", "for"], &["web", "search"],
        &["google"], &["look", "up"], &["search"],
    ] {
        if starts(&raw, lead) && raw.len() > lead.len() {
            let mut q: Vec<&str> = raw[lead.len()..].iter().map(String::as_str).collect();
            for tail in [&["on", "the", "web"][..], &["on", "the", "internet"], &["online"], &["on", "google"]] {
                if q.len() > tail.len() && q[q.len() - tail.len()..] == *tail {
                    q.truncate(q.len() - tail.len());
                }
            }
            // (the words as said, not as digits: "one direction")
            return Some(Action::WebSearch { query: q.join(" ") });
        }
    }
    // Spaces: "go to space 3", "space 2"; "move this window to space 4"
    if let Some(n) = space_number(&w) {
        let moving = ["move", "send", "put", "throw", "take"].contains(&w[0].as_str());
        if moving {
            return Some(Action::MoveWindow { n });
        }
        if ["go", "switch", "show", "space", "workspace", "desktop", "open", "jump", "take", "the"].contains(&w[0].as_str()) {
            return Some(Action::GoSpace { n });
        }
        return None;
    }
    // (a space that isn't one: "space 11")
    if w.iter().any(|x| matches!(x.as_str(), "space" | "workspace" | "desktop")) {
        return None;
    }
    // Apps
    if ["close", "quit", "exit"].contains(&w[0].as_str()) {
        let rest = app_name(&w[1..]);
        let front = rest.is_empty() || ["this", "it", "that", "this one", "current", "the current one", "this window", "that window"].contains(&rest.as_str());
        return Some(if w[0] == "close" {
            Action::CloseApp { app: if front { String::new() } else { rest } }
        } else if front {
            Action::CloseApp { app: String::new() }
        } else {
            Action::QuitApp { app: rest }
        });
    }
    for (lead, open) in [
        (&["open", "up"][..], true), (&["open"], true), (&["launch"], true), (&["start"], true), (&["run"], true), (&["switch", "to"], false), (&["go", "to"], false), (&["bring", "up"], false), (&["show", "me"], false), (&["show"], false), (&["focus"], false),
    ] {
        if starts(&w, lead) && w.len() > lead.len() {
            let app = app_name(&w[lead.len()..]);
            if app.is_empty() || app.split(' ').count() > 4 {
                return None;
            }
            return Some(if open { Action::OpenApp { app } } else { Action::SwitchApp { app } });
        }
    }
    None
}

/// An answer to "Close Firefox?": Some(true) yes, Some(false) no, None neither
pub fn yes_no(text: &str) -> Option<bool> {
    let w = normalize(text).join(" ");
    const YES: &[&str] = &["yes", "yeah", "yep", "yup", "yes please", "sure", "do it", "go ahead", "confirm", "ok", "okay", "yes do it", "of course", "please do", "affirmative", "correct"];
    const NO: &[&str] = &["no", "nope", "nah", "cancel", "stop", "don't", "do not", "no thanks", "no thank you", "never mind", "nevermind", "forget it", "no don't"];
    if YES.contains(&w.as_str()) {
        Some(true)
    } else if NO.contains(&w.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// Edit distance (small words only)
fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// "Hey Tessera" at the start of what was heard (as speech recognition
/// spells it: "Hey, Tessera.", "Hey Tesera", "Okay Tessara"): what was said
/// after it (maybe nothing), or None when it isn't there
pub fn after_wake(text: &str) -> Option<String> {
    let w = normalize(text);
    let lead = w.first()?;
    if !["hey", "hay", "hi", "hello", "ok", "okay", "a", "eh"].contains(&lead.as_str()) {
        return None;
    }
    let name = w.get(1)?;
    let close = (5..=9).contains(&name.chars().count()) && name.starts_with('t') && lev(name, "tessera") <= 2;
    close.then(|| w[2..].join(" "))
}

/// An app's desktop entry by its name as said: the name exactly, the id,
/// a name starting with it, a word of the name, then its generic name or
/// keywords (hidden entries left out)
pub fn find_app<'a>(entries: &'a [tessera_core::services::apps::Entry], said: &str) -> Option<&'a tessera_core::services::apps::Entry> {
    let q = normalize(said).join(" ");
    if q.is_empty() {
        return None;
    }
    let squash = |s: &str| normalize(s).join("");
    let qs = q.replace(' ', "");
    let shown: Vec<&tessera_core::services::apps::Entry> = entries.iter().filter(|e| !e.no_display).collect();
    let name = |e: &tessera_core::services::apps::Entry| normalize(&e.name).join(" ");
    shown
        .iter()
        .find(|e| name(**e) == q || squash(&e.name) == qs)
        .or_else(|| shown.iter().find(|e| e.id.rsplit('.').next().is_some_and(|l| l.eq_ignore_ascii_case(&qs)) || e.id.eq_ignore_ascii_case(&qs)))
        .or_else(|| shown.iter().find(|e| name(**e).starts_with(&q)))
        .or_else(|| shown.iter().find(|e| normalize(&e.name).iter().any(|x| *x == q)))
        .or_else(|| shown.iter().find(|e| normalize(&e.generic_name).join(" ") == q || e.keywords.iter().any(|k| k.eq_ignore_ascii_case(&q))))
        .copied()
}

// ── When someone has stopped talking ────────────────────────────────────

/// Fed the voice level (0..1, one each FRAME_MS): says when the speech has
/// ended (QUIET_MS of quiet after some speech), or nobody spoke at all
/// (NOTHING_MS). For listening that a key doesn't end (the wake word).
#[derive(Clone, Debug, Default)]
pub struct Endpoint {
    elapsed_ms: u32,
    spoke_ms: u32,
    quiet_ms: u32,
}

impl Endpoint {
    pub const FRAME_MS: u32 = 50;
    pub const SPEECH: f32 = 0.18;
    pub const QUIET_MS: u32 = 1200;
    pub const NOTHING_MS: u32 = 5000;
    /// (a cough isn't speech)
    pub const MIN_SPEECH_MS: u32 = 200;

    /// One level: true once it's over
    pub fn feed(&mut self, level: f32) -> bool {
        self.elapsed_ms += Self::FRAME_MS;
        if level >= Self::SPEECH {
            self.spoke_ms += Self::FRAME_MS;
            self.quiet_ms = 0;
        } else {
            self.quiet_ms += Self::FRAME_MS;
        }
        if self.spoke_ms >= Self::MIN_SPEECH_MS {
            self.quiet_ms >= Self::QUIET_MS
        } else {
            self.elapsed_ms >= Self::NOTHING_MS
        }
    }

    /// Was anything said (more than a cough)?
    pub fn spoke(&self) -> bool {
        self.spoke_ms >= Self::MIN_SPEECH_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    fn p(s: &str) -> Option<Action> {
        parse(s)
    }

    #[test]
    fn apps_open_switch_close_quit() {
        for s in ["Open Firefox.", "open firefox", "Please open Firefox", "Can you open Firefox for me?", "launch firefox", "Start Firefox", "Hey Tessera, open Firefox.", "open the Firefox app", "open up firefox"] {
            assert_eq!(p(s), Some(OpenApp { app: "firefox".into() }), "{s}");
        }
        assert_eq!(p("Open Visual Studio Code"), Some(OpenApp { app: "visual studio code".into() }));
        for s in ["switch to Spotify", "Go to Spotify.", "bring up spotify", "show me Spotify", "focus spotify"] {
            assert_eq!(p(s), Some(SwitchApp { app: "spotify".into() }), "{s}");
        }
        for s in ["close this window", "Close it.", "close", "close this", "quit this", "close the window"] {
            assert_eq!(p(s), Some(CloseApp { app: String::new() }), "{s}");
        }
        assert_eq!(p("close Firefox"), Some(CloseApp { app: "firefox".into() }));
        assert_eq!(p("close all Firefox windows").map(|a| matches!(a, CloseApp { .. })), Some(true));
        for s in ["quit Spotify", "exit spotify", "Quit the Spotify app."] {
            assert_eq!(p(s), Some(QuitApp { app: "spotify".into() }), "{s}");
        }
        assert_eq!(p("open"), None);
    }

    #[test]
    fn spaces() {
        for (s, n) in [("go to space 3", 3), ("Go to space three.", 3), ("switch to workspace 2", 2), ("space five", 5), ("go to desktop 1", 1), ("go to the third space", 3), ("switch to workspace number 4", 4), ("go to space 10", 10)] {
            assert_eq!(p(s), Some(GoSpace { n }), "{s}");
        }
        for (s, n) in [("move this window to space 2", 2), ("Move window to space four.", 4), ("send this to workspace 3", 3), ("put this window on desktop 6", 6), ("move it to space 1", 1)] {
            assert_eq!(p(s), Some(MoveWindow { n }), "{s}");
        }
        assert_eq!(p("go to space 11"), None);
        assert_eq!(p("go to space 0"), None);
    }

    #[test]
    fn timers() {
        for (s, secs) in [
            ("set a timer for 10 minutes", 600), ("Set a timer for ten minutes.", 600), ("timer 5 min", 300), ("start a timer for an hour", 3600), ("timer for half an hour", 1800),
            ("set a timer for 1 hour 30 minutes", 5400), ("set a timer for an hour and a half", 5400), ("90 second timer", 90), ("timer for twenty five minutes", 1500), ("set a 10min timer", 600),
        ] {
            assert_eq!(p(s), Some(Timer { secs, label: String::new() }), "{s}");
        }
        assert_eq!(p("set a pasta timer for 8 minutes"), Some(Timer { secs: 480, label: "pasta".into() }));
        assert_eq!(p("set a timer"), None); // (how long: the AI, or nothing)
    }

    #[test]
    fn do_not_disturb() {
        for s in ["turn on do not disturb", "Do not disturb.", "enable DND", "do not disturb on"] {
            assert_eq!(p(s), Some(Dnd { on: true, minutes: 0 }), "{s}");
        }
        assert_eq!(p("do not disturb for 30 minutes"), Some(Dnd { on: true, minutes: 30 }));
        assert_eq!(p("turn on do not disturb for an hour"), Some(Dnd { on: true, minutes: 60 }));
        for s in ["turn off do not disturb", "Do not disturb off.", "disable dnd", "stop do not disturb"] {
            assert_eq!(p(s), Some(Dnd { on: false, minutes: 0 }), "{s}");
        }
    }

    #[test]
    fn wifi_and_bluetooth() {
        for s in ["turn off wifi", "Turn Wi-Fi off.", "wifi off", "disable wi-fi", "switch off the wifi"] {
            assert_eq!(p(s), Some(Wifi { on: false }), "{s}");
        }
        for s in ["turn on wifi", "Wi-Fi on", "enable wifi", "connect to wifi"] {
            assert_eq!(p(s), Some(Wifi { on: true }), "{s}");
        }
        for s in ["turn on bluetooth", "Bluetooth on.", "enable blue tooth"] {
            assert_eq!(p(s), Some(Bluetooth { on: true }), "{s}");
        }
        assert_eq!(p("turn bluetooth off"), Some(Bluetooth { on: false }));
        assert_eq!(p("wifi"), None);
    }

    #[test]
    fn volume_and_brightness() {
        for (s, l) in [("set the volume to 40", 40), ("Volume 40%.", 40), ("volume to fifty percent", 50), ("set volume at 75", 75), ("max volume", 100), ("volume to half", 50)] {
            assert_eq!(p(s), Some(Volume { level: l }), "{s}");
        }
        for s in ["volume up", "Turn the volume up.", "louder", "turn up the volume", "increase the volume", "make it louder"] {
            assert_eq!(p(s), Some(VolumeStep { up: true }), "{s}");
        }
        for s in ["volume down", "quieter", "turn down the volume", "lower the volume"] {
            assert_eq!(p(s), Some(VolumeStep { up: false }), "{s}");
        }
        for s in ["mute", "Mute.", "mute the sound"] {
            assert_eq!(p(s), Some(Mute { on: true }), "{s}");
        }
        assert_eq!(p("unmute"), Some(Mute { on: false }));
        for (s, l) in [("set brightness to 70", 70), ("Brightness 30 percent.", 30), ("full brightness", 100)] {
            assert_eq!(p(s), Some(Brightness { level: l }), "{s}");
        }
        for s in ["brightness up", "brighter", "make the screen brighter", "increase brightness"] {
            assert_eq!(p(s), Some(BrightnessStep { up: true }), "{s}");
        }
        for s in ["brightness down", "dimmer", "dim the screen", "make the screen darker"] {
            assert_eq!(p(s), Some(BrightnessStep { up: false }), "{s}");
        }
    }

    #[test]
    fn search_lock_screenshot_appearance() {
        for (s, q) in [("search the web for cheap flights", "cheap flights"), ("Search for pasta recipes.", "pasta recipes"), ("google weather in Pune", "weather in pune"), ("look up rust slint", "rust slint"), ("search cats online", "cats")] {
            assert_eq!(p(s), Some(WebSearch { query: q.into() }), "{s}");
        }
        for s in ["lock the screen", "Lock.", "lock my computer", "lock screen", "please lock the screen"] {
            assert_eq!(p(s), Some(Lock), "{s}");
        }
        for s in ["take a screenshot", "Screenshot.", "take a screen shot", "capture the screen"] {
            assert_eq!(p(s), Some(Screenshot { area: false }), "{s}");
        }
        assert_eq!(p("take a screenshot of an area"), Some(Screenshot { area: true }));
        assert_eq!(p("switch to dark mode"), Some(Appearance { dark: true }));
        assert_eq!(p("turn on light mode"), Some(Appearance { dark: false }));
        assert_eq!(p("turn off dark mode"), Some(Appearance { dark: false }));
    }

    #[test]
    fn other_words_go_to_the_ai() {
        for s in ["what's the weather like", "tell me a joke", "", "   ", "write an email to Sam", "hmm"] {
            assert_eq!(p(s), None, "{s}");
        }
    }

    #[test]
    fn numbers_and_words() {
        assert_eq!(normalize("Set a 10min timer!"), vec!["set", "a", "10", "min", "timer"]);
        assert_eq!(normalize("twenty five"), vec!["25"]);
        assert_eq!(normalize("one hundred"), vec!["100"]);
        assert_eq!(normalize("Wi-Fi"), vec!["wi", "fi"]);
        assert_eq!(duration(&normalize("2 hours and 5 minutes")), 7500);
        assert_eq!(duration(&normalize("no time at all")), 0);
        assert_eq!(duration_words(600), "10 minutes");
        assert_eq!(duration_words(5400), "1 hour 30 minutes");
        assert_eq!(duration_words(1), "1 second");
    }

    #[test]
    fn the_schema_reads_back_what_it_writes() {
        let all = [
            OpenApp { app: "Firefox".into() }, SwitchApp { app: "x".into() }, CloseApp { app: String::new() }, QuitApp { app: "y".into() }, GoSpace { n: 3 }, MoveWindow { n: 10 },
            Timer { secs: 600, label: "tea".into() }, Dnd { on: true, minutes: 30 }, Wifi { on: false }, Bluetooth { on: true }, Volume { level: 0 }, VolumeStep { up: true }, Mute { on: true },
            Brightness { level: 100 }, BrightnessStep { up: false }, WebSearch { query: "cats".into() }, Lock, Screenshot { area: true }, Appearance { dark: true },
            ReadPage { url: "https://en.wikipedia.org/wiki/Rust".into() }, Reminder { text: "tea".into(), at: Some((17, 5)), in_minutes: 0 }, Reminder { text: "call".into(), at: None, in_minutes: 30 },
            Weather, Calendar { day: "tomorrow".into() }, ReadClipboard, CancelTimer, KeepAwake { on: true }, NightLight { on: false },
        ];
        for a in &all {
            assert_eq!(from_json(&to_json(a)).as_ref(), Ok(a), "{a:?}");
        }
        // every action in the schema has a variant, and the other way round
        // (Reminder twice: at a time, and in some minutes)
        assert_eq!(ACTIONS.len(), all.len() - 1);
    }

    #[test]
    fn the_schema_rejects_anything_else() {
        let rej = |v: Value| matches!(from_json(&v), Err(Reject::Bad(_)));
        assert!(rej(json!({"action": "shell.run", "cmd": "rm -rf ~"})));
        assert!(rej(json!({"action": "exec", "command": "ls"})));
        assert!(rej(json!({"action": "app.open"}))); // (missing app)
        assert!(rej(json!({"action": "app.open", "app": ""})));
        assert!(rej(json!({"action": "app.open", "app": "firefox", "args": ["--x"]}))); // (an unknown field)
        assert!(rej(json!({"action": "app.open", "app": 3})));
        assert!(rej(json!({"action": "app.open", "app": "fire\nfox"})));
        assert!(rej(json!({"action": "app.open", "app": "x".repeat(65)})));
        assert!(rej(json!({"action": "space.go", "n": 11})));
        assert!(rej(json!({"action": "space.go", "n": "3"})));
        assert!(rej(json!({"action": "space.go", "n": 2.5})));
        assert!(rej(json!({"action": "volume.set", "level": -1})));
        assert!(rej(json!({"action": "volume.set", "level": 101})));
        assert!(rej(json!({"action": "wifi.set", "on": "off"})));
        assert!(rej(json!({"action": "timer.start", "seconds": 0})));
        assert!(rej(json!(["app.open", "firefox"])));
        assert!(rej(json!("app.open")));
        assert!(rej(json!({"app": "firefox"})));
        assert_eq!(from_json(&json!({"action": "none"})), Err(Reject::Nothing));
        // optional fields may be left out (or null)
        assert_eq!(from_json(&json!({"action": "app.close"})), Ok(CloseApp { app: String::new() }));
        assert_eq!(from_json(&json!({"action": "dnd.set", "on": true, "minutes": null})), Ok(Dnd { on: true, minutes: 0 }));
        assert_eq!(from_json(&json!({"action": "space.go", "n": 3.0})), Ok(GoSpace { n: 3 }));
        // the assistant's: links, times and days are checked too
        assert!(rej(json!({"action": "web.read", "url": "file:///etc/passwd"})));
        assert!(rej(json!({"action": "web.read", "url": "javascript:alert(1)"})));
        assert!(rej(json!({"action": "web.read", "url": "https://a b.com"})));
        assert!(rej(json!({"action": "reminder.set", "text": "x", "at": "25:00"})));
        assert!(rej(json!({"action": "reminder.set", "text": "x"})));
        assert!(rej(json!({"action": "calendar.get", "day": "someday"})));
        assert_eq!(from_json(&json!({"action": "reminder.set", "text": "Call mum", "at": "5:30 pm"})), Ok(Reminder { text: "Call mum".into(), at: Some((17, 30)), in_minutes: 0 }));
        assert_eq!(from_json(&json!({"action": "calendar.get"})), Ok(Calendar { day: "today".into() }));
        assert_eq!(clock("12 am"), Some((0, 0)));
        assert_eq!(clock("13 pm"), None);
        assert_eq!(site("https://www.bbc.co.uk/news"), "bbc.co.uk");
    }

    #[test]
    fn the_confirmation_policy() {
        for a in [CloseApp { app: String::new() }, CloseApp { app: "firefox".into() }, QuitApp { app: "spotify".into() }, Wifi { on: false }, Bluetooth { on: false }, Appearance { dark: true }, KeepAwake { on: true }, NightLight { on: true }, CancelTimer] {
            assert!(needs_confirm(&a), "{a:?}");
        }
        for a in [
            OpenApp { app: "firefox".into() }, SwitchApp { app: "x".into() }, GoSpace { n: 2 }, MoveWindow { n: 2 }, Timer { secs: 60, label: String::new() }, Dnd { on: true, minutes: 0 }, Dnd { on: false, minutes: 0 },
            Wifi { on: true }, Bluetooth { on: true }, Volume { level: 30 }, VolumeStep { up: false }, Mute { on: true }, Brightness { level: 50 }, BrightnessStep { up: true }, WebSearch { query: "x".into() }, Lock,
            Screenshot { area: false }, Weather, ReadPage { url: "https://a.org".into() }, Calendar { day: "today".into() }, ReadClipboard, Reminder { text: "x".into(), at: None, in_minutes: 5 },
        ] {
            assert!(!needs_confirm(&a), "{a:?}");
        }
    }

    #[test]
    fn what_it_says_it_will_do() {
        assert_eq!(describe(&OpenApp { app: "Firefox".into() }), "open Firefox");
        assert_eq!(sentence(&describe(&CloseApp { app: String::new() })), "Close this window");
        assert_eq!(describe(&Timer { secs: 600, label: "tea".into() }), "start a tea timer for 10 minutes");
        assert_eq!(describe(&Dnd { on: true, minutes: 30 }), "turn on Do Not Disturb for 30 minutes");
        assert_eq!(describe(&Wifi { on: false }), "turn Wi-Fi off");
        assert!(describe(&WebSearch { query: "a very long query that goes on and on".into() }).ends_with("…”"));
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn yes_and_no() {
        for s in ["Yes.", "yeah", "Yes, please.", "sure", "do it", "OK"] {
            assert_eq!(yes_no(s), Some(true), "{s}");
        }
        for s in ["No.", "nope", "cancel", "never mind", "No thanks."] {
            assert_eq!(yes_no(s), Some(false), "{s}");
        }
        assert_eq!(yes_no("open firefox"), None);
    }

    #[test]
    fn the_wake_word() {
        assert_eq!(after_wake("Hey Tessera."), Some(String::new()));
        assert_eq!(after_wake("Hey, Tessera, open Firefox."), Some("open firefox".into()));
        for s in ["Hey Tesera", "Okay Tessara", "hey tesseract", "Hay Tessera"] {
            assert!(after_wake(s).is_some(), "{s}");
        }
        for s in ["Tessera", "hey there", "hey Teresa can you", "the tessera", "hey", "", "hey sarah"] {
            assert_eq!(after_wake(s), None, "{s}");
        }
    }

    #[test]
    fn apps_by_name() {
        use tessera_core::services::apps::Entry;
        let e = |id: &str, name: &str, generic: &str| Entry { id: id.into(), name: name.into(), generic_name: generic.into(), ..Default::default() };
        let list = vec![
            e("org.mozilla.firefox", "Firefox", "Web Browser"), e("code", "Visual Studio Code", "Text Editor"), e("org.kde.dolphin", "Dolphin", "File Manager"), e("spotify", "Spotify", "Music"),
            Entry { no_display: true, ..e("hidden", "Firefox Helper", "") },
        ];
        let id = |q: &str| find_app(&list, q).map(|e| e.id.clone());
        assert_eq!(id("firefox").as_deref(), Some("org.mozilla.firefox"));
        assert_eq!(id("FIREFOX").as_deref(), Some("org.mozilla.firefox"));
        assert_eq!(id("visual studio code").as_deref(), Some("code"));
        assert_eq!(id("code").as_deref(), Some("code"));
        assert_eq!(id("visual studio").as_deref(), Some("code"));
        assert_eq!(id("file manager").as_deref(), Some("org.kde.dolphin"));
        assert_eq!(id("spotify").as_deref(), Some("spotify"));
        assert_eq!(id("firefox helper"), None);
        assert_eq!(id("gimp"), None);
        assert_eq!(id(""), None);
    }

    #[test]
    fn it_hears_when_you_stop() {
        let mut e = Endpoint::default();
        // nobody speaks: over after NOTHING_MS
        let frames = (0..200).position(|_| e.feed(0.0)).unwrap();
        assert_eq!((frames as u32 + 1) * Endpoint::FRAME_MS, Endpoint::NOTHING_MS);
        // speech, then QUIET_MS of quiet
        let mut e = Endpoint::default();
        for _ in 0..30 {
            assert!(!e.feed(0.6));
        }
        let quiet = (0..200).position(|_| e.feed(0.0)).unwrap();
        assert_eq!((quiet as u32 + 1) * Endpoint::FRAME_MS, Endpoint::QUIET_MS);
        // a pause shorter than that isn't the end
        let mut e = Endpoint::default();
        for i in 0..400 {
            let l = if (i / 10) % 2 == 0 { 0.6 } else { 0.0 };
            assert!(!e.feed(l), "{i}");
        }
    }
}
