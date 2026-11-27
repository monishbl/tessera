//! The assistant's tools are voice commands' actions (screen/voice_intent.rs:
//! one allow-list, one schema, one executor in voice_exec.rs). Here: that
//! schema as Ollama's tools (/api/chat's `tools`), a tool call read back into
//! an `Action` (checked by voice_intent::from_json: an unknown tool, an
//! unknown or wrong field, a value out of range is refused), the policy (what
//! asks first: voice_intent::needs_confirm; the clipboard only when you said
//! "use clipboard"), and the chips the card shows ("Setting a 10-minute timer").
//!
//! A tool's name is its action's with `_` for `.` ("app.open" → "app_open"):
//! the names models are trained on.

use crate::screen::voice_intent::{self as intent, describe, duration_words, sentence, site, Action, Kind, Reject, ACTIONS};
use serde_json::{json, Map, Value};

/// Actions the model isn't offered: a second name for opening an app, and
/// a screenshot (the island would be in it; voice takes it once it's gone)
const NOT_TOOLS: &[&str] = &["app.switch", "screen.screenshot"];

pub fn tool_name(action: &str) -> String {
    action.replace('.', "_")
}

/// The tools as Ollama's /api/chat takes them (the clipboard only when it may be read)
pub fn schema(clipboard: bool) -> Value {
    Value::Array(
        ACTIONS
            .iter()
            .filter(|(name, _, _)| !NOT_TOOLS.contains(name) && (clipboard || *name != "clipboard.read"))
            .map(|(name, fields, about)| {
                let mut props = Map::new();
                for (k, kind, _) in fields.iter() {
                    let v = match kind {
                        Kind::Str(n) => json!({"type": "string", "description": format!("up to {n} characters")}),
                        Kind::Int(lo, hi) => json!({"type": "integer", "description": format!("{lo} to {hi}")}),
                        Kind::Bool => json!({"type": "boolean"}),
                    };
                    props.insert(k.to_string(), v);
                }
                let required: Vec<&str> = fields.iter().filter(|f| f.2).map(|f| f.0).collect();
                json!({"type": "function", "function": {"name": tool_name(name), "description": about, "parameters": {"type": "object", "properties": props, "required": required}}})
            })
            .collect(),
    )
}

/// A tool call checked into an action (Err: why not, said to the model).
/// Small models write numbers and switches as text ("10", "true"): those
/// are read as what the schema wants before it checks them.
pub fn parse(tool: &str, args: &Value) -> Result<Action, String> {
    let Some((name, fields, _)) = ACTIONS.iter().find(|(n, _, _)| tool_name(n) == tool && !NOT_TOOLS.contains(n)) else {
        return Err(format!("There is no tool called {tool}."));
    };
    let mut o = Map::new();
    o.insert("action".into(), json!(name));
    if let Some(a) = args.as_object() {
        for (k, v) in a {
            let kind = fields.iter().find(|f| f.0 == k.as_str()).map(|f| f.1);
            let v = match (kind, v) {
                (Some(Kind::Int(..)), Value::String(s)) => s.trim().trim_end_matches('%').trim().parse::<f64>().ok().filter(|f| f.fract() == 0.0).map(|f| json!(f as i64)).unwrap_or_else(|| v.clone()),
                (Some(Kind::Bool), Value::String(s)) => match s.trim().to_lowercase().as_str() {
                    "true" | "on" | "yes" => json!(true),
                    "false" | "off" | "no" => json!(false),
                    _ => v.clone(),
                },
                (Some(Kind::Str(_)), Value::Number(n)) => json!(n.to_string()),
                _ => v.clone(),
            };
            o.insert(k.clone(), v);
        }
    }
    intent::from_json(&Value::Object(o)).map_err(|r| match r {
        Reject::Nothing => "Nothing to do.".to_string(),
        Reject::Bad(why) => format!("That call was refused: {why}."),
    })
}

/// You said to use the clipboard ("use clipboard", "use the clipboard"…): only then may it be read
pub fn clipboard_allowed(request: &str) -> bool {
    let r = request.to_lowercase();
    ["use clipboard", "use the clipboard", "use my clipboard", "using the clipboard", "using my clipboard", "using clipboard"].iter().any(|k| r.contains(k))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Run,
    /// ask first: the question and the yes button's label
    Ask(String, &'static str),
    /// never: why (said to the model)
    Refuse(String),
}

/// The tools for a session started from an app marked private
/// (`ai.privateApps`): neither the clipboard nor a web page is read
pub fn schema_for(clipboard: bool, private: bool) -> Value {
    let all = schema(clipboard && !private);
    if !private {
        return all;
    }
    Value::Array(all.as_array().cloned().unwrap_or_default().into_iter().filter(|t| t["function"]["name"] != "web_read").collect())
}

/// The policy, in a session started from an app marked private: the
/// clipboard and web pages are never read (else `decide`)
pub fn decide_for(a: &Action, request: &str, private: bool) -> Decision {
    if private && matches!(a, Action::ReadClipboard | Action::ReadPage { .. }) {
        return Decision::Refuse("This was asked from an app marked private: the clipboard and web pages aren't read.".into());
    }
    decide(a, request)
}

/// The policy: `request` is what you asked, in your words
pub fn decide(a: &Action, request: &str) -> Decision {
    if matches!(a, Action::ReadClipboard) && !clipboard_allowed(request) {
        return Decision::Refuse("The clipboard is only read when the user says \"use clipboard\".".into());
    }
    if intent::needs_confirm(a) {
        let yes = match a {
            Action::CloseApp { .. } => "Close",
            Action::QuitApp { .. } => "Quit",
            Action::CancelTimer => "Cancel it",
            Action::Wifi { on } | Action::Bluetooth { on } | Action::KeepAwake { on } | Action::NightLight { on } => {
                if *on {
                    "Turn on"
                } else {
                    "Turn off"
                }
            }
            _ => "Allow",
        };
        return Decision::Ask(format!("{}?", sentence(&describe(a))), yes);
    }
    Decision::Run
}

/// The step's chip while it runs
pub fn chip(a: &Action) -> String {
    match a {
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
    }
}

/// The chip's icon (a Phosphor name)
pub fn icon(a: &Action) -> &'static str {
    match a {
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
        assert!(parse("shell_run", &json!({"cmd": "rm -rf ~"})).is_err());
        assert!(parse("", &json!({})).is_err());
        // (not offered to the model, so not taken from it either)
        assert!(parse("screen_screenshot", &json!({})).is_err());
        let s = schema(true);
        let names: Vec<&str> = s.as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), ACTIONS.len() - NOT_TOOLS.len());
        assert!(names.contains(&"app_open") && names.contains(&"web_read") && names.contains(&"timer_start"));
        // (every tool offered reads back into its action)
        for t in s.as_array().unwrap() {
            assert_eq!(t["type"], "function");
            let n = t["function"]["name"].as_str().unwrap();
            assert!(ACTIONS.iter().any(|(a, _, _)| tool_name(a) == n));
        }
        // (the clipboard isn't offered unless you said so)
        assert!(!schema(false).as_array().unwrap().iter().any(|x| x["function"]["name"] == "clipboard_read"));
    }

    #[test]
    fn arguments_are_checked() {
        assert_eq!(parse("timer_start", &json!({"seconds": 600})), Ok(Action::Timer { secs: 600, label: String::new() }));
        // (a small model's numbers and switches as text)
        assert_eq!(parse("timer_start", &json!({"seconds": "90"})), Ok(Action::Timer { secs: 90, label: String::new() }));
        assert_eq!(parse("volume_set", &json!({"level": "40%"})), Ok(Action::Volume { level: 40 }));
        assert_eq!(parse("wifi_set", &json!({"on": "off"})), Ok(Action::Wifi { on: false }));
        assert!(parse("timer_start", &json!({"seconds": 0})).is_err());
        assert!(parse("space_go", &json!({"n": 11})).is_err());
        assert!(parse("app_open", &json!({"app": "x", "args": ["--evil"]})).is_err());
        assert!(parse("web_read", &json!({"url": "file:///etc/passwd"})).is_err());
        assert_eq!(parse("web_read", &json!({"url": "https://en.wikipedia.org/wiki/Rust"})), Ok(Action::ReadPage { url: "https://en.wikipedia.org/wiki/Rust".into() }));
        assert_eq!(parse("weather_get", &Value::Null), Ok(Action::Weather));
        assert!(parse("reminder_set", &json!({"text": "x"})).is_err());
    }

    #[test]
    fn changing_things_asks_first() {
        let req = "close firefox";
        assert_eq!(decide(&Action::Weather, req), Decision::Run);
        assert_eq!(decide(&Action::Timer { secs: 60, label: String::new() }, req), Decision::Run);
        assert_eq!(decide(&Action::OpenApp { app: "Firefox".into() }, req), Decision::Run);
        assert_eq!(decide(&Action::CloseApp { app: "Firefox".into() }, req), Decision::Ask("Close Firefox?".into(), "Close"));
        assert_eq!(decide(&Action::Wifi { on: false }, req), Decision::Ask("Turn Wi-Fi off?".into(), "Turn off"));
        assert!(matches!(decide(&Action::Appearance { dark: true }, req), Decision::Ask(..)));
        assert!(matches!(decide(&Action::CancelTimer, req), Decision::Ask(_, "Cancel it")));
        assert!(matches!(decide(&Action::NightLight { on: true }, req), Decision::Ask(_, "Turn on")));
    }

    #[test]
    fn the_clipboard_only_when_you_say() {
        assert!(matches!(decide(&Action::ReadClipboard, "summarise this"), Decision::Refuse(_)));
        // (from an app marked private: no clipboard, no page, even when asked)
        assert!(matches!(decide_for(&Action::ReadClipboard, "use clipboard", true), Decision::Refuse(_)));
        assert!(matches!(decide_for(&Action::ReadPage { url: "https://example.com".into() }, "read it", true), Decision::Refuse(_)));
        assert_eq!(decide_for(&Action::Weather, "weather?", true), Decision::Run);
        assert_eq!(decide_for(&Action::ReadClipboard, "use clipboard", false), Decision::Run);
        let names = |v: Value| v.as_array().unwrap().iter().map(|x| x["function"]["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let private = names(schema_for(true, true));
        assert!(!private.iter().any(|n| n == "clipboard_read" || n == "web_read"));
        assert!(private.iter().any(|n| n == "weather_get" || n.starts_with("timer")));
        assert_eq!(names(schema_for(true, false)), names(schema(true)));
        assert_eq!(decide(&Action::ReadClipboard, "Summarise it, use clipboard"), Decision::Run);
        assert_eq!(decide(&Action::ReadClipboard, "translate it using the clipboard"), Decision::Run);
        assert!(!clipboard_allowed("what's on my clipboard"));
    }

    #[test]
    fn chips_say_what_happens() {
        assert_eq!(chip(&Action::Timer { secs: 600, label: String::new() }), "Setting a 10-minute timer");
        assert_eq!(chip(&Action::Timer { secs: 5400, label: String::new() }), "Setting a 1 hour 30 minutes timer");
        assert_eq!(chip(&Action::ReadPage { url: "https://en.wikipedia.org/wiki/X".into() }), "Reading en.wikipedia.org");
        assert_eq!(chip(&Action::WebSearch { query: "x".into() }), "Searching the web…");
        assert_eq!(chip(&Action::OpenApp { app: "Firefox".into() }), "Open Firefox");
        for (name, _, _) in ACTIONS {
            let _ = name;
        }
    }

    #[test]
    fn steps_between_one_and_ten() {
        assert_eq!(max_steps(&json!({})), 5);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 0}})), 1);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 40}})), 10);
        assert_eq!(max_steps(&json!({"assistant": {"maxSteps": 3}})), 3);
    }
}
