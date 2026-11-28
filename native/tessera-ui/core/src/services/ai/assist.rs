//! What the one assistant engine (host/desktop/src/assistant) says while it
//! answers, for every surface that shows an answer: the island and centre
//! assistant, the sidebar, Search. The API is written down in
//! ~/tessera-verify/ai-unify/EVENTS.md (28 Nov).
//!
//! The engine tells the run's surface each event as one line,
//! `{"to": <part>, "assist": <event as JSON>}` (`part_for`), and keeps the
//! island's state `assistant` as before. A part reads it back with
//! `AssistEvent::from_json(&line["assist"])`.

use serde_json::{json, Value};

/// Where a request came from: every turn of the shared thread carries it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Island,
    Centre,
    Voice,
    Sidebar,
    Search,
    Circle,
    TextActions,
}

impl Source {
    pub const ALL: [Source; 7] = [Source::Island, Source::Centre, Source::Voice, Source::Sidebar, Source::Search, Source::Circle, Source::TextActions];

    /// The tag, as saved on a row and sent in events
    pub fn tag(self) -> &'static str {
        match self {
            Source::Island => "island",
            Source::Centre => "centre",
            Source::Voice => "voice",
            Source::Sidebar => "sidebar",
            Source::Search => "search",
            Source::Circle => "circle",
            Source::TextActions => "textactions",
        }
    }

    /// A tag back; the assistant's own sources ("keys", "hold", "demo",
    /// "island", a suggestion…) read as the island
    pub fn from_tag(t: &str) -> Source {
        match t {
            "sidebar" => Source::Sidebar,
            "search" | "spotlight" => Source::Search,
            "centre" | "center" | "hold" | "demo-hold" => Source::Centre,
            "voice" | "wake" => Source::Voice,
            "circle" => Source::Circle,
            "textactions" | "text" => Source::TextActions,
            _ => Source::Island,
        }
    }

    /// The small tag the sidebar shows on a turn asked elsewhere ("" the sidebar's own)
    pub fn shown(self) -> &'static str {
        match self {
            Source::Sidebar => "",
            Source::Island => "From the island",
            Source::Centre => "From the assistant",
            Source::Voice => "Asked by voice",
            Source::Search => "From Search",
            Source::Circle => "From Circle to Search",
            Source::TextActions => "From text actions",
        }
    }

    /// The part its events go to
    pub fn part(self) -> &'static str {
        match self {
            Source::Sidebar => "sidebar",
            Source::Search | Source::Centre => "spotlight",
            Source::Circle => "screentools",
            Source::TextActions => "textactions",
            Source::Island | Source::Voice => "menubar",
        }
    }
}

/// One event of a run (EVENTS.md)
#[derive(Clone, Debug, PartialEq)]
pub enum AssistEvent {
    /// a run began: the model reads the question
    Thinking { run: u64, source: String, voice: bool, question: String },
    /// a tool step, by its index in the run: its label as said while it runs,
    /// its icon, its state (run | done | fail | ask | no)
    Step { run: u64, index: u32, icon: String, label: String, state: String },
    /// the whole answer so far
    Delta { run: u64, text: String },
    /// a changing tool waits for a yes (`assistant.confirm`)
    Confirm { run: u64, question: String, yes: String },
    /// "Send to <model>?" (`assistant.consent [yes, always]`); `never` the
    /// "Don't ask again" words ("" when this feature has none)
    CloudAsk { run: u64, model: String, feature: String, never: String },
    /// the answer
    Done { run: u64, text: String, model: String, backend: String, links: Vec<(String, String)>, voice: bool, source: String },
    /// it failed, or was given up
    Error { run: u64, message: String },
    /// a tool is about to act on the desktop (an app, a window, a space, a
    /// link, typing, media): the centre moves into the island, pinned. Once
    /// a run, before the tool runs; `tool` the action ("web.open"), `label`
    /// its step as said while it runs ("Opening Zen…")
    Acted { run: u64, tool: String, label: String },
}

impl AssistEvent {
    pub fn run(&self) -> u64 {
        match self {
            AssistEvent::Thinking { run, .. }
            | AssistEvent::Step { run, .. }
            | AssistEvent::Delta { run, .. }
            | AssistEvent::Confirm { run, .. }
            | AssistEvent::CloudAsk { run, .. }
            | AssistEvent::Done { run, .. }
            | AssistEvent::Error { run, .. }
            | AssistEvent::Acted { run, .. } => *run,
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            AssistEvent::Thinking { run, source, voice, question } => json!({"kind": "thinking", "run": run, "source": source, "voice": voice, "question": question}),
            AssistEvent::Step { run, index, icon, label, state } => json!({"kind": "step", "run": run, "index": index, "icon": icon, "label": label, "state": state}),
            AssistEvent::Delta { run, text } => json!({"kind": "delta", "run": run, "text": text}),
            AssistEvent::Confirm { run, question, yes } => json!({"kind": "confirm", "run": run, "question": question, "yes": yes}),
            AssistEvent::CloudAsk { run, model, feature, never } => json!({"kind": "cloudAsk", "run": run, "model": model, "feature": feature, "never": never}),
            AssistEvent::Done { run, text, model, backend, links, voice, source } => json!({
                "kind": "done", "run": run, "text": text, "model": model, "backend": backend,
                "links": links.iter().map(|(t, u)| json!({"title": t, "url": u})).collect::<Vec<_>>(), "voice": voice, "source": source,
            }),
            AssistEvent::Error { run, message } => json!({"kind": "error", "run": run, "message": message}),
            AssistEvent::Acted { run, tool, label } => json!({"kind": "acted", "run": run, "tool": tool, "label": label}),
        }
    }

    pub fn from_json(v: &Value) -> Option<AssistEvent> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let run = v["run"].as_u64()?;
        Some(match v["kind"].as_str()? {
            "thinking" => AssistEvent::Thinking { run, source: s("source"), voice: v["voice"].as_bool().unwrap_or(false), question: s("question") },
            "step" => AssistEvent::Step { run, index: v["index"].as_u64().unwrap_or(0) as u32, icon: s("icon"), label: s("label"), state: s("state") },
            "delta" => AssistEvent::Delta { run, text: s("text") },
            "confirm" => AssistEvent::Confirm { run, question: s("question"), yes: s("yes") },
            "cloudAsk" => AssistEvent::CloudAsk { run, model: s("model"), feature: s("feature"), never: s("never") },
            "done" => AssistEvent::Done {
                run,
                text: s("text"),
                model: s("model"),
                backend: s("backend"),
                links: v["links"].as_array().map(|l| l.iter().map(|x| (x["title"].as_str().unwrap_or("").to_string(), x["url"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default(),
                voice: v["voice"].as_bool().unwrap_or(false),
                source: s("source"),
            },
            "error" => AssistEvent::Error { run, message: s("message") },
            "acted" => AssistEvent::Acted { run, tool: s("tool"), label: s("label") },
            _ => return None,
        })
    }

    /// The line that tells `part` this event
    pub fn line_for(&self, part: &str) -> Value {
        json!({"to": part, "assist": self.to_json()})
    }
}

/// A tool step's label as said while it runs: "Open Firefox" → "Opening
/// Firefox" (the chips say what's done; the live line says what's happening)
pub fn running_label(chip: &str) -> String {
    const VERBS: &[(&str, &str)] = &[
        ("Open ", "Opening "), ("Close ", "Closing "), ("Quit ", "Quitting "), ("Switch ", "Switching "), ("Move ", "Moving "),
        ("Go ", "Going "), ("Set ", "Setting "), ("Turn ", "Turning "), ("Mute ", "Muting "), ("Unmute ", "Unmuting "),
        ("Lock ", "Locking "), ("Take ", "Taking "), ("Keep ", "Keeping "), ("Cancel ", "Cancelling "), ("Remind ", "Reminding "),
        ("Raise ", "Raising "), ("Lower ", "Lowering "), ("Start ", "Starting "), ("Stop ", "Stopping "), ("Read ", "Reading "),
        ("Search ", "Searching "), ("Show ", "Showing "), ("Change ", "Changing "), ("Make ", "Making "),
        ("Tile ", "Tiling "), ("Type ", "Typing "), ("Press ", "Pressing "), ("Play ", "Playing "), ("Pause ", "Pausing "),
        ("Skip ", "Skipping "), ("Look ", "Looking "), ("Check ", "Checking "), ("Run ", "Running "),
    ];
    for (a, b) in VERBS {
        if let Some(rest) = chip.strip_prefix(a) {
            return format!("{b}{rest}");
        }
    }
    for w in ["Lock", "Mute", "Unmute"] {
        if chip == w {
            return running_label(&format!("{w} ")).trim_end().to_string();
        }
    }
    chip.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_go_and_come_back_as_json() {
        let evs = vec![
            AssistEvent::Thinking { run: 3, source: "voice".into(), voice: true, question: "What's the weather?".into() },
            AssistEvent::Step { run: 3, index: 0, icon: "cloud-sun".into(), label: "Checking the weather".into(), state: "run".into() },
            AssistEvent::Delta { run: 3, text: "It's 4 °C".into() },
            AssistEvent::Confirm { run: 3, question: "Quit Firefox?".into(), yes: "Quit".into() },
            AssistEvent::CloudAsk { run: 3, model: "Claude".into(), feature: "Assistant".into(), never: "Don't ask again for the assistant".into() },
            AssistEvent::Done { run: 3, text: "It's 4 °C and clear.".into(), model: "qwen2.5:3b".into(), backend: "local".into(), links: vec![("bbc.co.uk".into(), "https://bbc.co.uk".into())], voice: true, source: "voice".into() },
            AssistEvent::Error { run: 3, message: "Ollama didn't start.".into() },
            AssistEvent::Acted { run: 3, tool: "web.open".into(), label: "Opening YouTube in Zen Browser".into() },
        ];
        for e in evs {
            assert_eq!(AssistEvent::from_json(&e.to_json()).as_ref(), Some(&e));
            assert_eq!(e.run(), 3);
        }
        assert_eq!(AssistEvent::Delta { run: 1, text: "x".into() }.to_json()["kind"], "delta");
        assert!(AssistEvent::from_json(&json!({"kind": "nope", "run": 1})).is_none());
        assert!(AssistEvent::from_json(&json!({"kind": "delta"})).is_none());
        let l = AssistEvent::Delta { run: 1, text: "x".into() }.line_for("sidebar");
        assert_eq!((l["to"].as_str(), l["assist"]["text"].as_str()), (Some("sidebar"), Some("x")));
    }

    #[test]
    fn sources_and_where_they_go() {
        for s in Source::ALL {
            assert_eq!(Source::from_tag(s.tag()), s);
        }
        assert_eq!(Source::from_tag("keys"), Source::Island);
        assert_eq!(Source::from_tag("hold"), Source::Centre);
        assert_eq!(Source::Sidebar.part(), "sidebar");
        assert_eq!(Source::Search.part(), "spotlight");
        assert_eq!(Source::Voice.part(), "menubar");
        assert_eq!(Source::Sidebar.shown(), "");
        assert_eq!(Source::Island.shown(), "From the island");
    }

    #[test]
    fn steps_say_what_is_happening() {
        assert_eq!(running_label("Open Firefox"), "Opening Firefox");
        assert_eq!(running_label("Searching the web…"), "Searching the web…");
        assert_eq!(running_label("Setting a 10-minute timer"), "Setting a 10-minute timer");
        assert_eq!(running_label("Lock"), "Locking");
        assert_eq!(running_label("Turn on Wi-Fi"), "Turning on Wi-Fi");
    }
}
