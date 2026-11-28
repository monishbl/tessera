//! The assistant's results panel and its keys, apart from any window
//! (tested below): the rows for the host's state `assistant` and the words
//! typed (`panel`), moving through them (`nav`), what a row or a press runs
//! (`run_call`, `call_for`), the hint after the typed words, the island's
//! window height while it's open. The island (menubar assistant.rs) and
//! Spotlight's centre mode (spotlight lib.rs) draw the same rows with the
//! same component (core/ui/assistant.slint); `asst_view!` makes each
//! crate's view of the state for its own `ui` types.

use serde_json::Value;

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

/// Each surface crate's view of the assistant's state, for its own `ui`
/// module's AsstView, AsstStep and AsstRow (Slint makes its structs per crate)
#[macro_export]
macro_rules! asst_view {
    ($ui:ident) => {
        /// The card's view from the host's state; `here`: this screen takes the typing
        pub fn asst_view(a: &serde_json::Value, here: bool) -> $ui::AsstView {
            let d = $crate::assistant_ui::ViewData::of(a);
            $ui::AsstView {
                stage: d.stage.into(),
                request: d.request.into(),
                answer: d.answer.into(),
                error: d.error.into(),
                confirm: d.confirm.into(),
                yes: d.yes.into(),
                consent: d.consent.into(),
                long: d.long,
                footer: d.footer.into(),
                here,
                status: d.status.into(),
                status_icon: d.status_icon.into(),
                speaking: d.speaking,
                setup_title: d.setup_title.into(),
                setup_detail: d.setup_detail.into(),
                busy_setup: d.busy_setup,
                progress: d.progress,
                words: d.words.into(),
                setup_error: d.setup_error.into(),
                icon_sparkle: $crate::icons::glyph("sparkle").into(),
                icon_send: $crate::icons::glyph("arrow-up").into(),
                icon_close: $crate::icons::glyph("x").into(),
                icon_stop: $crate::icons::glyph("stop").into(),
                icon_copy: $crate::icons::glyph("copy").into(),
                icon_sidebar: $crate::icons::glyph("sidebar-simple").into(),
                icon_link: $crate::icons::glyph("arrow-square-out").into(),
                icon_mic: $crate::icons::glyph("microphone").into(),
                icon_follow: $crate::icons::glyph("arrow-bend-down-right").into(),
                icon_search: $crate::icons::glyph("magnifying-glass").into(),
                pinned: d.pinned,
                greeting: d.greeting.into(),
                starters: slint::ModelRc::new(slint::VecModel::from(d.starters.iter().map(|(id, title, icon)| $ui::AsstStarter { id: id.as_str().into(), title: title.as_str().into(), icon: $crate::icons::glyph_or(icon, "sparkle").into() }).collect::<Vec<_>>())),
                recent: slint::ModelRc::new(slint::VecModel::from(d.recent.iter().map(|(i, q, a)| $ui::AsstRecent { i: *i, question: q.as_str().into(), answer: a.as_str().into() }).collect::<Vec<_>>())),
                models: slint::ModelRc::new(slint::VecModel::from(d.models.iter().map(|(key, name, local, chosen)| $ui::AsstModel { key: key.as_str().into(), name: name.as_str().into(), local: *local, chosen: *chosen }).collect::<Vec<_>>())),
                model_name: d.model_name.into(),
            }
        }

        /// The steps as chips
        pub fn asst_steps(a: &serde_json::Value) -> Vec<$ui::AsstStep> {
            $crate::assistant_ui::steps_of(a).into_iter().map(|(icon, text, state, mark)| $ui::AsstStep { icon: icon.into(), text: text.into(), state: state.into(), mark: mark.into() }).collect()
        }

        /// The panel's rows drawn (`icon`: an app's icon by name, looked up by the caller)
        pub fn asst_rows(rows: &[$crate::assistant_ui::PanelRow], mut icon: impl FnMut(&str) -> Option<slint::Image>) -> Vec<$ui::AsstRow> {
            let mut out = Vec::with_capacity(rows.len());
            let mut last = "";
            for r in rows {
                let img = if r.icon.is_empty() { None } else { icon(&r.icon) };
                let head = r.section != last;
                out.push($ui::AsstRow {
                    kind: r.kind.into(),
                    head: if head { r.section.into() } else { slint::SharedString::new() },
                    sep: !head,
                    title: r.title.as_str().into(),
                    subtitle: r.subtitle.as_str().into(),
                    glyph: $crate::icons::glyph_or(&r.glyph, "sparkle").into(),
                    has_img: img.is_some(),
                    img: img.unwrap_or_default(),
                    tessera: r.tessera,
                    busy: r.busy,
                });
                last = r.section;
            }
            out
        }
    };
}

/// The view's words, before they're a crate's AsstView
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewData {
    pub stage: String,
    pub request: String,
    pub answer: String,
    pub error: String,
    pub confirm: String,
    pub yes: String,
    pub consent: String,
    pub long: bool,
    pub footer: String,
    pub setup_title: String,
    pub setup_detail: String,
    pub busy_setup: bool,
    pub progress: f32,
    pub words: String,
    pub setup_error: String,
    /// the live status: the running step's words and its glyph (`live`)
    pub status: String,
    pub status_icon: String,
    /// the answer read aloud now (`speaking`)
    pub speaking: bool,
    /// pinned to the island (the centre's Pin to island)
    pub pinned: bool,
    /// the centre's home before anything is asked (host home.rs): its
    /// greeting, suggestions (id, title, Phosphor name), the last exchanges
    /// (index, question, answer), the models to pick (key, name, local,
    /// chosen) and the chosen one's name
    pub greeting: String,
    pub starters: Vec<(String, String, String)>,
    pub recent: Vec<(i32, String, String)>,
    pub models: Vec<(String, String, bool, bool)>,
    pub model_name: String,
}

/// The live status line while it works (the island's live activity, the
/// answer card's header): the running step's words and its glyph, "" when
/// no step runs (the card shows "Thinking" then).
///
/// The thin adapter over the turn's events: ai-core's state field `status`
/// (EVENTS.md: "the running step's label") when it's there, else the newest
/// step still running or asking (`steps`, what turn.rs already sends). The
/// glyph is that step's.
pub fn live(a: &Value) -> (String, &'static str) {
    use crate::icons::glyph;
    if !matches!(a["stage"].as_str(), Some("thinking") | Some("confirm")) {
        return (String::new(), "");
    }
    // (once the answer streams, the words are the answer's: no step line)
    if a["answer"].as_str().is_some_and(|t| !t.is_empty()) {
        return (String::new(), "");
    }
    let steps = a["steps"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let running = steps.iter().rev().find(|x| matches!(x["state"].as_str(), Some("run") | Some("ask")));
    let status = a["status"].as_str().map(str::trim).filter(|t| !t.is_empty());
    match (status, running) {
        (Some(t), r) => {
            // (its glyph: the step of those words, else the running one's)
            let of = steps.iter().rev().find(|x| x["text"].as_str() == Some(t)).or(r);
            (t.to_string(), of.map_or(glyph("sparkle"), |x| crate::icons::glyph_or(x["icon"].as_str().unwrap_or(""), "sparkle")))
        }
        (None, Some(r)) => (s(r, "text"), crate::icons::glyph_or(r["icon"].as_str().unwrap_or(""), "sparkle")),
        (None, None) => (String::new(), ""),
    }
}

/// The answer is being read aloud: the assistant's state `speaking` (host
/// tts.rs tells it, `assistant.spoken`, while its answer is read: the key
/// "assistant"); `tts.speaking` for a view given the speech's state itself
pub fn speaking(a: &Value) -> bool {
    a["speaking"].as_bool().or_else(|| a["tts"]["speaking"].as_bool()).unwrap_or(false)
}

/// Read aloud and its Stop (the answer card's button): host tts.rs's
/// `tts.speak [text, source]` (the card's answer, key "assistant") and
/// `tts.stop [why]`
pub const TTS_SPEAK: &str = "tts.speak";
pub const TTS_STOP: &str = "tts.stop";

/// A press in the card that the surface handles itself (no host call):
/// "fold" (the island's pill), "expand" (Show more: the surface grows)
pub fn local_act(what: &str) -> bool {
    matches!(what, "fold" | "expand")
}

/// The island's assistant, folded to the island's small live activity (a
/// pill: the sparkle and three dots while it works, a waveform while it
/// listens) or open. Typing, a question for you (confirm, consent), setting
/// it up and an error are never folded: they need you. Since 28 Nov the
/// island holds only a conversation pinned there (the centre's Pin to
/// island), and a pinned one stays open until it's closed: it folds only
/// by its fold button, never by itself, never by the pointer leaving (or
/// hovering a button inside it). Folded, the pointer over it opens it for a
/// look; a click on the pill opens it. A new question, or a follow-up,
/// opens it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fold {
    folded: bool,
    over: bool,
    stage: String,
}

impl Fold {
    fn foldable(stage: &str) -> bool {
        matches!(stage, "thinking" | "answer" | "listening")
    }
    /// The assistant's stage now (every refresh): a stage that needs you opens it
    pub fn stage(&mut self, stage: &str) {
        if stage == self.stage {
            return;
        }
        // (a new question after an answer: open again)
        let asked_again = self.stage == "answer" && stage == "thinking";
        self.stage = stage.to_string();
        if !Self::foldable(stage) || asked_again {
            self.folded = false;
        }
    }
    /// The pointer came onto the island or left it (never folds it: pinned)
    pub fn hover(&mut self, on: bool) {
        self.over = on;
    }
    /// Its fold button: the pill now (only while it works or has answered)
    pub fn minimize(&mut self) {
        if Self::foldable(&self.stage) {
            self.folded = true;
        }
    }
    /// A click on the pill: open
    pub fn open(&mut self) {
        self.folded = false;
    }
    pub fn folded(&self) -> bool {
        self.folded && Self::foldable(&self.stage)
    }
    /// Folded but the pointer on it: shown open for a look, without the keyboard
    pub fn peeking(&self) -> bool {
        self.folded() && self.over
    }
}

/// One line of at most `most` characters (an ellipsis when cut)
pub fn one_line(t: &str, most: usize) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= most {
        return t;
    }
    let mut out: String = t.chars().take(most.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl ViewData {
    pub fn of(a: &Value) -> ViewData {
        let setup = &a["setup"];
        let (installing, pulling) = (setup["installing"].as_bool().unwrap_or(false), !s(setup, "pulling").is_empty());
        let has = setup["hasOllama"].as_bool().unwrap_or(false);
        let gb = setup["sizeGb"].as_f64().unwrap_or(2.0);
        let label = s(setup, "defaultLabel");
        let model = s(a, "model");
        let footer = match a["backend"].as_str().unwrap_or("") {
            "local" if !model.is_empty() => format!("On this computer · {model}"),
            "cloud" if !model.is_empty() => format!("Sent to {model}"),
            _ => String::new(),
        };
        ViewData {
            stage: s(a, "stage"),
            request: s(a, "request"),
            answer: s(a, "answer"),
            error: s(a, "error"),
            confirm: s(a, "confirm"),
            yes: s(a, "yes"),
            consent: s(a, "consent"),
            long: a["long"].as_bool().unwrap_or(false),
            footer,
            setup_title: (if has { "Download a model to answer here" } else { "Set up the assistant" }).into(),
            setup_detail: if has {
                format!("{label} (about {gb:.1} GB) runs on this computer: nothing you ask leaves it.")
            } else {
                format!("Install Ollama and download {label} (about {gb:.1} GB). It runs on this computer: nothing you ask leaves it. Installing asks for your password.")
            },
            busy_setup: installing || pulling,
            progress: if installing { -1.0 } else { setup["progress"].as_f64().unwrap_or(0.0) as f32 },
            words: if installing { "Installing Ollama…".to_string() } else { s(setup, "words") },
            setup_error: s(setup, "error"),
            status: live(a).0,
            status_icon: live(a).1.to_string(),
            speaking: speaking(a),
            pinned: a["pinned"].as_bool().unwrap_or(false),
            greeting: s(&a["home"], "greeting"),
            starters: a["home"]["starters"].as_array().map(|l| l.iter().map(|x| (s(x, "id"), s(x, "title"), s(x, "icon"))).filter(|x| !x.0.is_empty()).take(4).collect()).unwrap_or_default(),
            recent: a["home"]["recent"].as_array().map(|l| l.iter().map(|x| (x["i"].as_i64().unwrap_or(0) as i32, one_line(&s(x, "question"), 90), one_line(&s(x, "answer"), 140))).take(2).collect()).unwrap_or_default(),
            models: a["models"].as_array().map(|l| l.iter().map(|x| (s(x, "key"), s(x, "name"), x["local"].as_bool().unwrap_or(false), x["chosen"].as_bool().unwrap_or(false))).filter(|x| !x.0.is_empty()).collect()).unwrap_or_default(),
            model_name: a["models"].as_array().and_then(|l| l.iter().find(|x| x["chosen"].as_bool() == Some(true))).map(|x| s(x, "name")).unwrap_or_default(),
        }
    }
}

/// The steps: (icon glyph, text, state, the state's mark glyph)
pub fn steps_of(a: &Value) -> Vec<(&'static str, String, String, &'static str)> {
    use crate::icons::glyph;
    a["steps"]
        .as_array()
        .map(|l| {
            l.iter()
                .map(|x| {
                    let state = s(x, "state");
                    let mark = match state.as_str() {
                        "done" => glyph("check"),
                        "fail" => glyph("warning"),
                        "no" => glyph("x"),
                        _ => "",
                    };
                    (glyph(x["icon"].as_str().unwrap_or("sparkle")), s(x, "text"), state, mark)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Where the assistant shows this session (the state's `mode`): "island" or "centre"
pub fn mode_of(a: &Value) -> &'static str {
    match a["mode"].as_str().unwrap_or("") {
        "centre" => "centre",
        "island" => "island",
        _ => "",
    }
}

// ── The results panel ───────────────────────────────────────────────────

pub const TESSERA: &str = "Tessera";
pub const SUGGESTIONS: &str = "Suggestions";
pub const IN_APPS: &str = "Search in apps";

/// One row of the panel, before it's drawn (its icon still a name)
#[derive(Clone, Debug, PartialEq)]
pub struct PanelRow {
    /// ask | working | answer | error | confirm | consent | setup | link | apps | suggest
    pub kind: &'static str,
    /// what it runs: a link's address, a suggestion's id (the host's `pick`)
    pub id: String,
    pub section: &'static str,
    pub title: String,
    pub subtitle: String,
    /// an app's icon (a theme name or a path); "" none
    pub icon: String,
    /// a Phosphor name, with no icon
    pub glyph: String,
    pub tessera: bool,
    pub busy: bool,
}

impl PanelRow {
    fn new(kind: &'static str, section: &'static str, title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        PanelRow { kind, id: String::new(), section, title: title.into(), subtitle: subtitle.into(), icon: String::new(), glyph: String::new(), tessera: section == TESSERA && kind != "link", busy: false }
    }

    /// Enter (or a click) does something with it (the working row only shows)
    pub fn selectable(&self) -> bool {
        self.kind != "working" && !(self.kind == "answer" && self.busy)
    }
}

/// The panel's rows for the host's state and the words in the bar: the
/// Tessera row (what to ask, what it's doing, the answer, a question for
/// you), the answer's links, then (typing) the suggestions and "Search in
/// apps". Nothing while it's closed, listening, or with nothing typed yet.
pub fn panel(a: &Value, draft: &str) -> Vec<PanelRow> {
    panel_in(a, draft, false)
}

/// The panel's rows for a surface: in the island (`island`), only the
/// assistant's own (its Tessera row, the answer, its links); Search's rows
/// ("Search in apps", the suggestions) are the centre's, Spotlight's place
pub fn panel_in(a: &Value, draft: &str, island: bool) -> Vec<PanelRow> {
    let rows = panel_all(a, draft);
    if island {
        return rows.into_iter().filter(|r| r.section == TESSERA).collect();
    }
    rows
}

fn panel_all(a: &Value, draft: &str) -> Vec<PanelRow> {
    let stage = a["stage"].as_str().unwrap_or("");
    let mut rows = Vec::new();
    match stage {
        "typing" => {
            let d = draft.trim();
            if d.is_empty() {
                return rows;
            }
            rows.push(PanelRow::new("ask", TESSERA, "Ask Tessera", d));
            for x in a["suggest"].as_array().into_iter().flatten() {
                let section = match x["section"].as_str() {
                    Some("suggest") => SUGGESTIONS,
                    Some("apps") => IN_APPS,
                    _ => continue,
                };
                let mut r = PanelRow::new(if section == SUGGESTIONS { "suggest" } else { "apps" }, section, s(x, "title"), s(x, "subtitle"));
                r.id = s(x, "id");
                r.icon = s(x, "icon");
                r.glyph = s(x, "glyph");
                r.tessera = x["tessera"].as_bool().unwrap_or(false);
                if !r.id.is_empty() && !r.title.is_empty() {
                    rows.push(r);
                }
            }
            // (the suggestions under the Tessera row, then the searches)
            rows.sort_by_key(|r| match r.section {
                TESSERA => 0,
                SUGGESTIONS => 1,
                _ => 2,
            });
        }
        "thinking" => {
            if a["answer"].as_str().is_some_and(|t| !t.is_empty()) {
                // (a cloud model's answer, as it comes)
                let mut r = PanelRow::new("answer", TESSERA, TESSERA, "");
                r.busy = true;
                rows.push(r);
            } else {
                rows.push(PanelRow::new("working", TESSERA, TESSERA, ""));
            }
        }
        "confirm" => rows.push(PanelRow::new("confirm", TESSERA, s(a, "confirm"), "")),
        "consent" => rows.push(PanelRow::new("consent", TESSERA, crate::services::ai::cloud_ask::question(&s(a, "consent")), "There's no model on this computer.")),
        "setup" => {
            let title = if a["setup"]["hasOllama"].as_bool().unwrap_or(false) { "Download a model to answer here" } else { "Set up the assistant" };
            rows.push(PanelRow::new("setup", TESSERA, title, ""));
        }
        "answer" => {
            rows.push(PanelRow::new("answer", TESSERA, TESSERA, ""));
            for l in a["links"].as_array().into_iter().flatten().take(4) {
                let url = s(l, "url");
                if url.is_empty() {
                    continue;
                }
                let title = s(l, "title");
                let mut r = PanelRow::new("link", TESSERA, if title.is_empty() { url.clone() } else { title }, site(&url));
                r.glyph = "arrow-square-out".into();
                r.id = url;
                rows.push(r);
            }
        }
        "error" => rows.push(PanelRow::new("error", TESSERA, "Couldn't answer", s(a, "error"))),
        _ => {}
    }
    rows
}

/// A link's site ("en.wikipedia.org")
fn site(url: &str) -> String {
    let r = url.trim().strip_prefix("https://").or_else(|| url.trim().strip_prefix("http://")).unwrap_or(url);
    let h = r.split(['/', '?', '#']).next().unwrap_or("");
    h.strip_prefix("www.").unwrap_or(h).to_string()
}

/// What a key does in the bar
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    /// the row chosen now (-1: none, the field)
    Move(i32),
    /// run this row
    Run(usize),
    /// ask what's typed (Enter with no row chosen)
    Ask,
    Close,
    None,
}

/// A key over the panel's rows (`selectable` per row): Down/Up move
/// through them (Up from the first goes back to the field), Tab moves into
/// the panel and round again to the field, Shift+Tab back; Enter runs the
/// row chosen, or asks; Esc closes
pub fn nav(selectable: &[bool], sel: i32, key: &str) -> Nav {
    let n = selectable.len() as i32;
    let sel = if sel >= n { -1 } else { sel };
    let next = |from: i32| (from + 1..n).find(|&i| selectable[i as usize]);
    let prev = |from: i32| (0..from.min(n)).rev().find(|&i| selectable[i as usize]);
    match key {
        "down" => Nav::Move(next(sel).unwrap_or(sel)),
        "up" => Nav::Move(prev(sel).unwrap_or(-1)),
        "tab" => Nav::Move(next(sel).unwrap_or(-1)),
        "backtab" => Nav::Move(if sel < 0 { prev(n).unwrap_or(-1) } else { prev(sel).unwrap_or(-1) }),
        "enter" => {
            if sel >= 0 && selectable.get(sel as usize).copied().unwrap_or(false) {
                Nav::Run(sel as usize)
            } else {
                Nav::Ask
            }
        }
        "escape" => Nav::Close,
        _ => Nav::None,
    }
}

/// A row run (Enter on it, or a click), as the host's call; None: nothing to do
pub fn run_call(r: &PanelRow, draft: &str, setup_busy: bool) -> Option<(String, Value)> {
    use serde_json::json;
    let call = |w: &str, args: Value| Some((format!("assistant.{w}"), args));
    match r.kind {
        "ask" if !draft.trim().is_empty() => call("ask", json!([draft.trim(), "island"])),
        "apps" | "suggest" if !r.id.is_empty() => call("pick", json!([r.id, draft.trim()])),
        "link" if !r.id.is_empty() => call("openLink", json!([r.id])),
        "answer" if !r.busy => call("followUp", json!([])),
        "error" => call("followUp", json!([])),
        "confirm" => call("confirm", json!([true])),
        "consent" => call("consent", json!([true, false])),
        "setup" if !setup_busy => call("setup", json!([])),
        _ => None,
    }
}

/// The island's window while the assistant is open: tall enough for the
/// bar and the panel (`need`, as laid out), in steps of 40 px so typing
/// doesn't resize it at every letter, never shorter than the island's own
/// (`base`) nor taller than the screen; and, open, it doesn't
/// shrink back (`now`) until the assistant closes (`need` 0)
pub fn window_h(base: u32, need: f32, screen_h: f32, now: u32) -> u32 {
    if !(need > 0.0) {
        return base;
    }
    // (open, it covers the whole screen: a press outside the island lands on it and closes it)
    let most = screen_h.max(base as f32) as u32;
    let stepped = ((need / 40.0).ceil() * 40.0) as u32;
    stepped.max(base).max(if now > base { now } else { 0 }).min(most)
}

/// The words as markdown laid out as the field lays them out, then the
/// hint: the words invisible (the field draws them), the hint in `dim`
/// ("#rrggbbaa"); bold, as the field's type. Every ASCII punctuation mark
/// escaped (no markdown in what's typed), leading spaces kept.
pub fn hint_markdown(words: &str, dim: &str) -> String {
    let mut out = String::with_capacity(words.len() * 2 + 64);
    let mut leading = true;
    for c in words.chars() {
        if leading && c == ' ' {
            out.push('\u{a0}');
            continue;
        }
        leading = false;
        if c == '\n' || c == '\r' || c == '\t' {
            out.push(' ');
        } else if c.is_ascii_punctuation() {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    format!("**<font color=\"#00000000\">{out}</font><font color=\"{dim}\"> — Ask Tessera</font>**")
}

/// A colour as "#rrggbbaa"
pub fn hex(c: slint::Color) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue(), c.alpha())
}

/// A press in the card, as the host's call: (call, args)
pub fn call_for(what: &str, arg: &str) -> (String, Value) {
    use serde_json::json;
    match what {
        "ask" => ("assistant.ask".into(), json!([arg, "island"])),
        "confirm" => ("assistant.confirm".into(), json!([arg == "yes"])),
        "consent" => ("assistant.consent".into(), json!([arg != "no", arg == "always"])),
        "openLink" | "link" => ("assistant.openLink".into(), json!([arg])),
        // the answer card's Read aloud (its words) and Stop: the tts agent's
        "speak" => (TTS_SPEAK.into(), json!([arg, "island"])),
        "stopSpeaking" => (TTS_STOP.into(), json!(["button"])),
        // the card's New chat: ai-core's `assistant.newChat` (EVENTS.md
        // "Calls"; until that branch is in, the host ignores it)
        "newChat" => ("assistant.newChat".into(), json!([])),
        // the centre's home: a suggestion, an exchange again, a model picked
        "starter" => ("assistant.starter".into(), json!([arg])),
        "recall" => ("assistant.recall".into(), json!([arg])),
        "model" => ("assistant.chooseModel".into(), json!([arg])),
        // (pin, toSidebar, mic: as named)
        w => (format!("assistant.{w}"), json!([])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn typing(suggest: Value) -> Value {
        json!({"stage": "typing", "suggest": suggest})
    }

    fn kinds(rows: &[PanelRow]) -> Vec<&'static str> {
        rows.iter().map(|r| r.kind).collect()
    }

    #[test]
    fn nothing_typed_no_panel() {
        assert!(panel(&typing(json!([])), "").is_empty());
        assert!(panel(&typing(json!([])), "   ").is_empty());
        assert!(panel(&json!({}), "hello").is_empty());
        assert!(panel(&json!({"stage": "listening", "request": "what"}), "").is_empty());
    }

    #[test]
    fn typing_the_tessera_row_then_suggestions_then_searches() {
        let s = json!([
            {"id": "web", "section": "apps", "title": "Search the web", "icon": "web-browser", "glyph": "globe"},
            {"id": "say:open Firefox", "section": "suggest", "title": "Open Firefox", "icon": "firefox", "glyph": "app-window"},
            {"id": "sidebar", "section": "apps", "title": "Ask in sidebar", "tessera": true, "glyph": "sidebar-simple"},
            {"id": "", "section": "apps", "title": "no id: left out"},
            {"id": "x", "section": "elsewhere", "title": "unknown section: left out"},
        ]);
        let rows = panel(&typing(s), "fire");
        assert_eq!(kinds(&rows), ["ask", "suggest", "apps", "apps"]);
        assert_eq!(rows[0].title, "Ask Tessera");
        assert_eq!(rows[0].subtitle, "fire");
        assert!(rows[0].tessera);
        assert_eq!(rows[1].section, SUGGESTIONS);
        assert_eq!(rows[1].icon, "firefox");
        assert_eq!(rows[2].section, IN_APPS);
        assert_eq!(rows[2].title, "Search the web");
        assert!(rows[3].tessera);
    }

    #[test]
    fn the_tessera_row_through_a_request() {
        let w = panel(&json!({"stage": "thinking", "steps": [{"icon": "globe", "text": "Reading x.org", "state": "run"}]}), "");
        assert_eq!(kinds(&w), ["working"]);
        assert!(!w[0].selectable());
        let w = panel(&json!({"stage": "thinking", "answer": "Partly"}), "");
        assert_eq!(kinds(&w), ["answer"]);
        assert!(w[0].busy && !w[0].selectable());
        let c = panel(&json!({"stage": "confirm", "confirm": "Close Firefox?", "yes": "Close"}), "");
        assert_eq!(c[0].title, "Close Firefox?");
        let c = panel(&json!({"stage": "consent", "consent": "Claude"}), "");
        assert_eq!(c[0].title, "Send to Claude?");
        assert_eq!(kinds(&panel(&json!({"stage": "setup", "setup": {}}), "")), ["setup"]);
        let e = panel(&json!({"stage": "error", "error": "Ollama didn't start."}), "");
        assert_eq!(e[0].subtitle, "Ollama didn't start.");
        let a = panel(&json!({"stage": "answer", "answer": "Sunny.", "links": [{"title": "", "url": "https://www.met.ie/x"}]}), "");
        assert_eq!(kinds(&a), ["answer", "link"]);
        assert_eq!(a[1].title, "https://www.met.ie/x");
        assert_eq!(a[1].subtitle, "met.ie");
        assert!(!a[1].tessera);
    }

    #[test]
    fn keys_move_through_the_rows() {
        // the field (-1), then rows 0..4; row 1 only shows
        let sel = [true, false, true, true];
        assert_eq!(nav(&sel, -1, "down"), Nav::Move(0));
        assert_eq!(nav(&sel, 0, "down"), Nav::Move(2));
        assert_eq!(nav(&sel, 3, "down"), Nav::Move(3));
        assert_eq!(nav(&sel, 2, "up"), Nav::Move(0));
        assert_eq!(nav(&sel, 0, "up"), Nav::Move(-1));
        assert_eq!(nav(&sel, -1, "up"), Nav::Move(-1));
        // Tab: into the panel, and round to the field
        assert_eq!(nav(&sel, -1, "tab"), Nav::Move(0));
        assert_eq!(nav(&sel, 3, "tab"), Nav::Move(-1));
        assert_eq!(nav(&sel, -1, "backtab"), Nav::Move(3));
        assert_eq!(nav(&sel, 0, "backtab"), Nav::Move(-1));
        // Enter: the row, else ask; Esc closes
        assert_eq!(nav(&sel, 2, "enter"), Nav::Run(2));
        assert_eq!(nav(&sel, -1, "enter"), Nav::Ask);
        assert_eq!(nav(&sel, 1, "enter"), Nav::Ask);
        assert_eq!(nav(&sel, 0, "escape"), Nav::Close);
        assert_eq!(nav(&sel, 0, "x"), Nav::None);
        // (rows gone from under the choice: back to the field)
        assert_eq!(nav(&sel, 9, "down"), Nav::Move(0));
        assert_eq!(nav(&[], -1, "down"), Nav::Move(-1));
        assert_eq!(nav(&[], -1, "tab"), Nav::Move(-1));
        assert_eq!(nav(&[false], -1, "down"), Nav::Move(-1));
    }

    #[test]
    fn rows_run_as_the_hosts_calls() {
        let s = json!([{"id": "web", "section": "apps", "title": "Search the web"}, {"id": "say:open Firefox", "section": "suggest", "title": "Open Firefox"}]);
        let rows = panel(&typing(s), " fire ");
        assert_eq!(run_call(&rows[0], " fire ", false), Some(("assistant.ask".into(), json!(["fire", "island"]))));
        assert_eq!(run_call(&rows[1], "fire", false), Some(("assistant.pick".into(), json!(["say:open Firefox", "fire"]))));
        assert_eq!(run_call(&rows[2], "fire", false), Some(("assistant.pick".into(), json!(["web", "fire"]))));
        assert_eq!(run_call(&rows[0], "", false), None);
        let a = panel(&json!({"stage": "answer", "answer": "x", "links": [{"title": "t", "url": "https://a.org"}]}), "");
        assert_eq!(run_call(&a[0], "", false).unwrap().0, "assistant.followUp");
        assert_eq!(run_call(&a[1], "", false), Some(("assistant.openLink".into(), json!(["https://a.org"]))));
        let c = panel(&json!({"stage": "confirm", "confirm": "Quit?"}), "");
        assert_eq!(run_call(&c[0], "", false), Some(("assistant.confirm".into(), json!([true]))));
        let c = panel(&json!({"stage": "consent", "consent": "Claude"}), "");
        assert_eq!(run_call(&c[0], "", false), Some(("assistant.consent".into(), json!([true, false]))));
        let st = panel(&json!({"stage": "setup"}), "");
        assert_eq!(run_call(&st[0], "", false).unwrap().0, "assistant.setup");
        assert_eq!(run_call(&st[0], "", true), None);
        let w = panel(&json!({"stage": "thinking"}), "");
        assert_eq!(run_call(&w[0], "", false), None);
    }

    #[test]
    fn the_window_grows_for_the_bar_and_panel() {
        // closed: the island's own height
        assert_eq!(window_h(420, 0.0, 1080.0, 760), 420);
        assert_eq!(window_h(420, f32::NAN, 1080.0, 420), 420);
        // a small panel fits the island's window
        assert_eq!(window_h(420, 300.0, 1080.0, 420), 420);
        // a taller one: in steps of 40 px
        assert_eq!(window_h(420, 433.0, 1080.0, 420), 440);
        assert_eq!(window_h(420, 601.0, 1080.0, 420), 640);
        // never past the screen (less 24 px)
        assert_eq!(window_h(420, 2000.0, 1080.0, 420), 1080);
        assert_eq!(window_h(420, 100000.0, 1080.0, 420), 1080);
        // a small screen: at least the island's
        assert_eq!(window_h(420, 900.0, 400.0, 420), 420);
        // open, it doesn't shrink as the panel does
        assert_eq!(window_h(420, 500.0, 1080.0, 720), 720);
        assert_eq!(window_h(420, 800.0, 1080.0, 720), 800);
    }

    #[test]
    fn the_hint_after_the_words() {
        let md = hint_markdown("hi *there* [x](y) #1", "#ffffff66");
        assert!(md.starts_with("**<font color=\"#00000000\">"));
        assert!(md.contains("hi \\*there\\* \\[x\\]\\(y\\) \\#1"));
        assert!(md.ends_with("<font color=\"#ffffff66\"> — Ask Tessera</font>**"));
        // (leading spaces kept, as the field shows them)
        assert!(hint_markdown("  a", "#fff").contains("\u{a0}\u{a0}a"));
        // (it parses, and its plain text is the words and the hint)
        let st = slint::StyledText::from_markdown(&hint_markdown("a <b> & c_d", "#ffffff66")).expect("markdown");
        let _ = st;
        assert_eq!(hex(slint::Color::from_argb_u8(0x66, 0xff, 0x00, 0x10)), "#ff001066");
    }
    #[test]
    fn presses_become_the_hosts_calls() {
        assert_eq!(call_for("ask", "hi"), ("assistant.ask".to_string(), json!(["hi", "island"])));
        assert_eq!(call_for("confirm", "yes"), ("assistant.confirm".to_string(), json!([true])));
        assert_eq!(call_for("consent", "always"), ("assistant.consent".to_string(), json!([true, true])));
        assert_eq!(call_for("consent", "no"), ("assistant.consent".to_string(), json!([false, false])));
        assert_eq!(call_for("stop", ""), ("assistant.stop".to_string(), json!([])));
    }

    #[test]
    fn the_card_actions() {
        assert_eq!(call_for("newChat", ""), ("assistant.newChat".to_string(), json!([])));
        assert_eq!(call_for("speak", "Sunny."), (TTS_SPEAK.to_string(), json!(["Sunny.", "island"])));
        assert_eq!(call_for("stopSpeaking", "").0, TTS_STOP);
        assert_eq!(call_for("link", "https://a.org"), ("assistant.openLink".to_string(), json!(["https://a.org"])));
        assert!(local_act("fold") && local_act("expand"));
        assert!(!local_act("copy") && !local_act("newChat"));
    }

    #[test]
    fn the_live_status_line() {
        // thinking, no step yet: no line (the card says "Thinking")
        assert_eq!(live(&json!({"stage": "thinking"})), (String::new(), ""));
        // a step running: its words and glyph
        let a = json!({"stage": "thinking", "steps": [
            {"icon": "cloud-sun", "text": "Checking the weather", "state": "done"},
            {"icon": "globe", "text": "Searching the web…", "state": "run"}]});
        assert_eq!(live(&a), ("Searching the web…".to_string(), crate::icons::glyph("globe")));
        // every step done: none running, no line
        let a = json!({"stage": "thinking", "steps": [{"icon": "globe", "text": "Searching the web…", "state": "done"}]});
        assert_eq!(live(&a).0, "");
        // ai-core's `status` comes first (EVENTS.md), with its step's glyph
        let a = json!({"stage": "thinking", "status": "Opening Firefox", "steps": [{"icon": "app-window", "text": "Opening Firefox", "state": "run"}]});
        assert_eq!(live(&a), ("Opening Firefox".to_string(), crate::icons::glyph("app-window")));
        let a = json!({"stage": "thinking", "status": "Opening Firefox"});
        assert_eq!(live(&a), ("Opening Firefox".to_string(), crate::icons::glyph("sparkle")));
        // streaming, or answered: the answer, no step line
        assert_eq!(live(&json!({"stage": "thinking", "status": "x", "answer": "Part"})).0, "");
        assert_eq!(live(&json!({"stage": "answer", "status": "x"})).0, "");
        // (into the view)
        let v = ViewData::of(&json!({"stage": "thinking", "status": "Opening Firefox"}));
        assert_eq!(v.status, "Opening Firefox");
        assert!(!v.speaking);
        assert!(ViewData::of(&json!({"stage": "answer", "speaking": true})).speaking);
    }

    #[test]
    fn the_island_folds_to_its_pill() {
        let mut f = Fold::default();
        // typing: never folded, not even asked to
        f.stage("typing");
        f.minimize();
        assert!(!f.folded());
        // working: the pointer leaving doesn't fold it
        f.stage("thinking");
        f.hover(true);
        f.hover(false);
        assert!(!f.folded(), "it keeps showing what it's doing");
        // its fold button does
        f.minimize();
        assert!(f.folded());
        // folded, the pointer on it: a look; off, folded again
        f.hover(true);
        assert!(f.peeking());
        f.hover(false);
        assert!(f.folded() && !f.peeking());
        // the answer comes while folded: still the pill; a click opens it
        f.stage("answer");
        assert!(f.folded());
        f.open();
        assert!(!f.folded());
        // a follow-up: typing opens it
        f.stage("typing");
        assert!(!f.folded());
        // a question for you opens it
        let mut f = Fold::default();
        f.stage("thinking");
        f.minimize();
        f.stage("confirm");
        assert!(!f.folded());
        // closed: nothing folded
        f.stage("");
        assert!(!f.folded());
    }

    #[test]
    fn pinned_it_never_folds_by_itself() {
        // (28 Nov: the island holds a pinned conversation; it stays open until closed)
        let mut f = Fold::default();
        f.stage("thinking");
        f.stage("answer");
        // the pointer coming and going, over the island and over its buttons
        // (a child's hover seen as leaving: the old bug), many times
        for _ in 0..5 {
            f.hover(true);
            f.hover(false);
        }
        assert!(!f.folded(), "answered and left: still open");
        f.stage("thinking");
        f.hover(true);
        f.hover(false);
        f.stage("answer");
        assert!(!f.folded());
    }

    #[test]
    fn the_island_has_no_search_rows() {
        let s = json!([{"id": "web", "section": "apps", "title": "Search the web"}, {"id": "say:open Firefox", "section": "suggest", "title": "Open Firefox"}]);
        let a = typing(s);
        assert_eq!(kinds(&panel(&a, "fire")), ["ask", "suggest", "apps"]);
        assert_eq!(kinds(&panel_in(&a, "fire", true)), ["ask"]);
        let ans = json!({"stage": "answer", "answer": "x", "links": [{"title": "t", "url": "https://a.org"}]});
        assert_eq!(kinds(&panel_in(&ans, "", true)), ["answer", "link"]);
    }

    #[test]
    fn the_centres_home_from_the_state() {
        let a = json!({"stage": "typing", "pinned": false,
            "home": {"greeting": "Good morning, what can I do?",
                     "starters": [{"id": "today", "title": "What's on today?", "icon": "calendar-blank"}, {"id": "", "title": "no id"}],
                     "recent": [{"i": 0, "question": "Why is the  sky\nblue?", "answer": "Rayleigh scattering."}]},
            "models": [{"key": "local:qwen2.5:3b", "name": "Qwen2.5 3b", "local": true, "chosen": true}, {"key": "c", "name": "Claude", "local": false, "chosen": false}]});
        let v = ViewData::of(&a);
        assert_eq!(v.greeting, "Good morning, what can I do?");
        assert_eq!(v.starters.len(), 1);
        assert_eq!(v.recent[0].1, "Why is the sky blue?");
        assert_eq!(v.models.len(), 2);
        assert_eq!(v.model_name, "Qwen2.5 3b");
        assert!(!v.pinned);
        assert!(ViewData::of(&json!({"pinned": true})).pinned);
        assert_eq!(one_line("a b", 2), "a…");
        assert_eq!(call_for("starter", "today"), ("assistant.starter".to_string(), json!(["today"])));
        assert_eq!(call_for("model", "c"), ("assistant.chooseModel".to_string(), json!(["c"])));
        assert_eq!(call_for("pin", "").0, "assistant.pin");
        assert_eq!(call_for("toSidebar", "").0, "assistant.toSidebar");
    }

    #[test]
    fn the_view_and_its_place() {
        let a = json!({"stage": "answer", "request": "Weather?", "answer": "Sunny.", "backend": "local", "model": "qwen2.5:3b", "mode": "centre",
            "steps": [{"icon": "cloud-sun", "text": "Checking the weather", "state": "done"}, {"icon": "globe", "text": "Reading x.org", "state": "fail"}],
            "setup": {"hasOllama": false, "sizeGb": 1.9, "defaultLabel": "Qwen 2.5 3B Instruct"}});
        let v = ViewData::of(&a);
        assert_eq!(v.footer, "On this computer · qwen2.5:3b");
        assert!(v.setup_detail.contains("1.9 GB") && v.setup_detail.contains("password"));
        let st = steps_of(&a);
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].3, crate::icons::glyph("check"));
        assert_eq!(st[1].3, crate::icons::glyph("warning"));
        assert_eq!(mode_of(&a), "centre");
        assert_eq!(mode_of(&json!({"mode": "island"})), "island");
        assert_eq!(mode_of(&json!({})), "");
        assert_eq!(ViewData::of(&json!({"backend": "cloud", "model": "Claude"})).footer, "Sent to Claude");
    }
}
