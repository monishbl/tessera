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
            // (one model each, changed in place: new ones at every change of
            // the shell's state made the chips and the open model menu again
            // under the pointer, and a press on them was lost)
            thread_local! {
                static LISTS: ($crate::rows::Rows<$ui::AsstStarter>, $crate::rows::Rows<$ui::AsstRecent>, $crate::rows::Rows<$ui::AsstModel>) = Default::default();
            }
            let (starters, recent, models) = LISTS.with(|l| {
                l.0.set(d.starters.iter().map(|(id, title, icon)| $ui::AsstStarter { id: id.as_str().into(), title: title.as_str().into(), icon: $crate::icons::glyph_or(icon, "sparkle").into() }).collect());
                l.1.set(d.recent.iter().map(|(i, q, a)| $ui::AsstRecent { i: *i, question: q.as_str().into(), answer: a.as_str().into() }).collect());
                l.2.set(d.models.iter().map(|(key, name, local, chosen)| $ui::AsstModel { key: key.as_str().into(), name: name.as_str().into(), local: *local, chosen: *chosen }).collect());
                (l.0.model(), l.1.model(), l.2.model())
            });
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
                starters,
                recent,
                models,
                model_name: d.model_name.into(),
                chat: d.chat,
                partial: d.partial.into(),
                mode: d.mode.into(),
                run: d.run as i32,
            }
        }

        /// The steps as chips
        pub fn asst_steps(a: &serde_json::Value) -> Vec<$ui::AsstStep> {
            $crate::assistant_ui::steps_of(a).into_iter().map(|(icon, text, state, mark)| $ui::AsstStep { icon: icon.into(), text: text.into(), state: state.into(), mark: mark.into() }).collect()
        }

        /// The chat's rows drawn (assistant_ui::chat_rows; `spoken`: the
        /// reply's words last sent to Read aloud). A screen look's
        /// thumbnail is loaded once per file.
        pub fn asst_msgs(a: &serde_json::Value, spoken: &str) -> Vec<$ui::AsstMsg> {
            thread_local! {
                static IMGS: std::cell::RefCell<std::collections::HashMap<String, Option<slint::Image>>> = Default::default();
            }
            $crate::assistant_ui::chat_rows(a, spoken)
                .into_iter()
                .map(|r| {
                    let img = if r.image.is_empty() {
                        None
                    } else {
                        IMGS.with(|m| {
                            let mut m = m.borrow_mut();
                            if m.len() > 16 {
                                m.clear();
                            }
                            m.entry(r.image.clone()).or_insert_with(|| slint::Image::load_from_path(std::path::Path::new(&r.image)).ok()).clone()
                        })
                    };
                    $ui::AsstMsg {
                        kind: r.kind.into(),
                        text: r.text.as_str().into(),
                        rich: if r.kind == "reply" { slint::StyledText::from_markdown(&$crate::assistant_ui::reply_markdown(&r.text)).unwrap_or_else(|_| slint::StyledText::from_plain_text(&r.text)) } else { Default::default() },
                        icon: r.icon.into(),
                        state: r.state.as_str().into(),
                        mark: r.mark.into(),
                        yes: r.yes.as_str().into(),
                        extra: r.extra.as_str().into(),
                        has_img: img.is_some(),
                        img: img.unwrap_or_default(),
                        live: r.live,
                        speaking: r.speaking,
                        first: r.first,
                    }
                })
                .collect()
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
    /// the chat shows (something asked or heard), not the home (`has_chat`)
    pub chat: bool,
    /// the words heard so far while listening (voice2's `partial`)
    pub partial: String,
    /// the orb's and the composer's state: idle | listening | thinking | speaking (`voice_mode`)
    pub mode: String,
    /// which question it is (the host's `run`)
    pub run: u64,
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
            starters: a["home"]["starters"].as_array().map(|l| l.iter().map(|x| (s(x, "id"), s(x, "title"), s(x, "icon"))).filter(|x| !x.0.is_empty()).take(3).collect()).unwrap_or_default(),
            recent: a["home"]["recent"].as_array().map(|l| l.iter().map(|x| (x["i"].as_i64().unwrap_or(0) as i32, one_line(&s(x, "question"), 90), one_line(&s(x, "answer"), 140))).take(2).collect()).unwrap_or_default(),
            models: a["models"].as_array().map(|l| l.iter().map(|x| (s(x, "key"), s(x, "name"), x["local"].as_bool().unwrap_or(false), x["chosen"].as_bool().unwrap_or(false))).filter(|x| !x.0.is_empty()).collect()).unwrap_or_default(),
            model_name: a["models"].as_array().and_then(|l| l.iter().find(|x| x["chosen"].as_bool() == Some(true))).map(|x| s(x, "name")).unwrap_or_default(),
            chat: has_chat(a),
            partial: partial(a),
            mode: voice_mode(a).into(),
            run: a["run"].as_u64().unwrap_or(0),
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

// ── The chat (28 Nov evening: "like a chatbot rather than ask follow-up") ──
//
// The centre panel and the pinned island show the session as a scrolling
// conversation: your bubbles on the right, the replies on the left (light
// Markdown, no card), each tool step inline as a small chip ("Opening Zen…"
// with a spinner, then ✓ or ✕), the questions for you (Allow / Not now,
// "Send to …?") inline as a compact row, a screen look's thumbnail inline,
// and the composer always at the bottom. The host keeps the session's
// earlier turns (`ChatLog`, published as the state's `chat`); the live turn
// is the state's own fields. `chat_rows` lays both out as rows.

/// One exchange of the session
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatTurn {
    pub run: u64,
    pub question: String,
    pub source: String,
    /// (Phosphor name, words, state: run | done | fail | ask | no)
    pub steps: Vec<(String, String, String)>,
    pub answer: String,
    pub error: String,
    /// a screen look's thumbnail (a file; "" none)
    pub image: String,
    /// "On this computer · qwen2.5:3b"
    pub footer: String,
}

/// The session keeps at most this many earlier turns (the thread keeps them all)
pub const CHAT_MOST: usize = 40;
/// Each answer kept in the state at most (characters)
const ANSWER_MOST: usize = 6000;

fn footer_of(a: &Value) -> String {
    let model = s(a, "model");
    match a["backend"].as_str().unwrap_or("") {
        "local" if !model.is_empty() => format!("On this computer · {model}"),
        "cloud" if !model.is_empty() => format!("Sent to {model}"),
        _ => String::new(),
    }
}

/// The run's screen look thumbnail: the state's `image`, else a step's
/// (EVENTS.md; TODO(ai-brain): screen.look sets it)
fn image_of(a: &Value) -> String {
    let i = s(a, "image");
    if !i.is_empty() {
        return i;
    }
    a["steps"].as_array().into_iter().flatten().find_map(|x| x["image"].as_str().filter(|p| !p.is_empty()).map(String::from)).unwrap_or_default()
}

impl ChatTurn {
    /// The live turn, from the state's own fields
    pub fn of(a: &Value) -> ChatTurn {
        let steps = a["steps"].as_array().map(|l| l.iter().map(|x| (s(x, "icon"), s(x, "text"), s(x, "state"))).collect()).unwrap_or_default();
        ChatTurn {
            run: a["run"].as_u64().unwrap_or(0),
            question: s(a, "request"),
            source: s(a, "source"),
            steps,
            answer: s(a, "answer").chars().take(ANSWER_MOST).collect(),
            error: s(a, "error"),
            image: image_of(a),
            footer: footer_of(a),
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "run": self.run, "question": self.question, "source": self.source,
            "steps": self.steps.iter().map(|(i, t, st)| serde_json::json!({"icon": i, "text": t, "state": st})).collect::<Vec<_>>(),
            "answer": self.answer, "error": self.error, "image": self.image, "footer": self.footer,
        })
    }

    pub fn from_json(v: &Value) -> ChatTurn {
        ChatTurn {
            run: v["run"].as_u64().unwrap_or(0),
            question: s(v, "question"),
            source: s(v, "source"),
            steps: v["steps"].as_array().map(|l| l.iter().map(|x| (s(x, "icon"), s(x, "text"), s(x, "state"))).collect()).unwrap_or_default(),
            answer: s(v, "answer"),
            error: s(v, "error"),
            image: s(v, "image"),
            footer: s(v, "footer"),
        }
    }
}

/// The session's earlier turns (host assistant mod.rs keeps one and
/// publishes it as `chat`): it watches each state the host publishes. A
/// new question (another run, or other words: a recalled exchange) moves
/// the turn shown live into the earlier ones; a new session, the assistant
/// closing, New chat (typing with nothing asked) start it again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatLog {
    session: Option<i64>,
    turns: Vec<ChatTurn>,
    live: Option<ChatTurn>,
}

impl ChatLog {
    /// The state the host is about to publish (its own fields, before `chat`)
    pub fn observe(&mut self, a: &Value) {
        let session = a["session"].as_i64().unwrap_or(0);
        let stage = a["stage"].as_str().unwrap_or("");
        let q = s(a, "request");
        if stage.is_empty() || self.session != Some(session) || (stage == "typing" && q.trim().is_empty()) {
            self.turns.clear();
            self.live = None;
            self.session = Some(session);
        }
        // (listening: the next question isn't asked yet; the last turn stays as it was)
        if stage.is_empty() || stage == "listening" || q.trim().is_empty() {
            return;
        }
        let now = ChatTurn::of(a);
        if let Some(l) = self.live.take() {
            if l.run != now.run || l.question != now.question {
                self.turns.push(l);
                if self.turns.len() > CHAT_MOST {
                    self.turns.remove(0);
                }
            }
        }
        self.live = Some(now);
    }

    pub fn clear(&mut self) {
        self.turns.clear();
        self.live = None;
    }

    /// The earlier turns, for the state's `chat` (the live one isn't in it)
    pub fn to_json(&self) -> Value {
        Value::Array(self.turns.iter().map(ChatTurn::to_json).collect())
    }

    pub fn len(&self) -> usize {
        self.turns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }
}

/// The words heard so far while it listens (voice2's `partial`, EVENTS.md)
pub fn partial(a: &Value) -> String {
    if a["stage"].as_str() != Some("listening") {
        return String::new();
    }
    s(a, "partial").trim().to_string()
}

/// The chat shows, not the home: something was asked this session, or it listens
pub fn has_chat(a: &Value) -> bool {
    let stage = a["stage"].as_str().unwrap_or("");
    if stage.is_empty() {
        return false;
    }
    a["chat"].as_array().is_some_and(|l| !l.is_empty()) || !s(a, "request").trim().is_empty() || stage == "listening"
}

/// The orb's, the mic's and the composer's state: idle | listening | thinking | speaking
pub fn voice_mode(a: &Value) -> &'static str {
    match a["stage"].as_str().unwrap_or("") {
        "listening" => "listening",
        "thinking" => "thinking",
        _ if speaking(a) => "speaking",
        _ => "idle",
    }
}

/// One row of the chat, before it's drawn
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatRow {
    /// user | partial | step | ask | cloud | setup | thinking | reply | error | image
    pub kind: &'static str,
    pub text: String,
    /// a step's glyph
    pub icon: &'static str,
    /// a step's state; a reply's: streaming | done
    pub state: String,
    /// a step's mark (done ✓, fail ✕, no –)
    pub mark: &'static str,
    /// an ask's yes button ("Allow", "Send")
    pub yes: String,
    /// a reply's footer (who answered); a cloud ask's "Don't ask again"
    pub extra: String,
    pub image: String,
    /// of the turn going now (its buttons work)
    pub live: bool,
    /// this reply is being read aloud
    pub speaking: bool,
    /// the first row of a turn (a little more room above it)
    pub first: bool,
}

impl ChatRow {
    fn new(kind: &'static str, text: impl Into<String>) -> ChatRow {
        ChatRow { kind, text: text.into(), ..Default::default() }
    }
}

fn step_row(icon: &str, text: &str, state: &str) -> ChatRow {
    use crate::icons::{glyph, glyph_or};
    let mark = match state {
        "done" => glyph("check"),
        "fail" => glyph("x"),
        "no" => glyph("minus"),
        _ => "",
    };
    ChatRow { kind: "step", text: text.to_string(), icon: glyph_or(icon, "sparkle"), state: state.to_string(), mark, ..Default::default() }
}

/// The chat as rows: the earlier turns (`chat`), then the live one (its
/// question, the screen look, its steps, a question for you, the reply as
/// it streams or "thinking", an error), then what's being heard. `spoken`:
/// the words last sent to Read aloud (that reply shows it speaks; else the
/// newest, as a voice answer is read by itself)
pub fn chat_rows(a: &Value, spoken: &str) -> Vec<ChatRow> {
    let stage = a["stage"].as_str().unwrap_or("");
    let mut out = Vec::new();
    if stage.is_empty() {
        return out;
    }
    let mut turns: Vec<(ChatTurn, bool)> = a["chat"].as_array().into_iter().flatten().map(|v| (ChatTurn::from_json(v), false)).collect();
    let live = ChatTurn::of(a);
    if !live.question.trim().is_empty() {
        turns.push((live, true));
    }
    for (t, is_live) in &turns {
        let mut u = ChatRow::new("user", t.question.trim());
        u.first = true;
        out.push(u);
        if !t.image.is_empty() {
            let mut r = ChatRow::new("image", "What's on your screen");
            r.image = t.image.clone();
            out.push(r);
        }
        for (icon, text, state) in &t.steps {
            // (a step still asking is drawn as the question for you, below)
            if *is_live && state == "ask" && stage == "confirm" {
                continue;
            }
            let mut r = step_row(icon, text, state);
            r.live = *is_live;
            out.push(r);
        }
        if *is_live {
            match stage {
                "confirm" => {
                    let mut r = ChatRow::new("ask", s(a, "confirm"));
                    r.yes = s(a, "yes");
                    if r.yes.is_empty() {
                        r.yes = "Allow".into();
                    }
                    r.live = true;
                    out.push(r);
                }
                "consent" => {
                    let mut r = ChatRow::new("cloud", crate::services::ai::cloud_ask::question(&s(a, "consent")));
                    r.yes = "Send".into();
                    r.extra = "Don't ask again".into();
                    r.live = true;
                    out.push(r);
                }
                "setup" => {
                    let mut r = ChatRow::new("setup", "");
                    r.live = true;
                    out.push(r);
                }
                _ => {}
            }
        }
        let streaming = *is_live && stage == "thinking";
        if !t.answer.trim().is_empty() {
            let mut r = ChatRow::new("reply", t.answer.trim());
            r.state = if streaming { "streaming".into() } else { "done".into() };
            r.extra = t.footer.clone();
            r.live = *is_live;
            out.push(r);
        } else if streaming && !t.steps.iter().any(|x| x.2 == "run") {
            let mut r = ChatRow::new("thinking", "");
            r.live = true;
            out.push(r);
        }
        if !t.error.trim().is_empty() && (!*is_live || stage == "error") {
            out.push(ChatRow::new("error", t.error.trim()));
        }
    }
    // (listening: the words heard show in the composer, lighter, until asked)
    // (read aloud: the reply of those words, else the newest)
    if speaking(a) {
        let i = out.iter().rposition(|r| r.kind == "reply" && !spoken.is_empty() && r.text == spoken.trim()).or_else(|| out.iter().rposition(|r| r.kind == "reply"));
        if let Some(i) = i {
            out[i].speaking = true;
        }
    }
    out
}

/// A reply's light Markdown, as Slint's StyledText takes it: paragraphs,
/// lists (one level), **bold**, *italic*, `code` and http(s) links kept;
/// headings drawn bold; code fences' lines as plain lines; every other
/// punctuation mark escaped, so nothing the model writes (HTML, images,
/// tables, an unclosed `**` while it streams) can break it or bring markup in
pub fn reply_markdown(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut last_list = false;
    let mut in_code = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        if t.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push(if t.is_empty() { String::new() } else { escape_md(t) });
            last_list = false;
            continue;
        }
        if t.is_empty() {
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            last_list = false;
            continue;
        }
        let (list, body) = if let Some(r) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")).or_else(|| t.strip_prefix("• ")) {
            (Some("-".to_string()), r)
        } else if let Some((n, r)) = t.split_once(". ").filter(|(n, _)| !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit())) {
            (Some(format!("{n}.")), r)
        } else {
            (None, t)
        };
        // (a list after a paragraph, or a paragraph after a list: a blank line between)
        if list.is_some() != last_list && out.last().is_some_and(|l| !l.is_empty()) {
            out.push(String::new());
        }
        last_list = list.is_some();
        let heading = list.is_none() && t.starts_with('#') && t.trim_start_matches('#').starts_with(' ');
        let body = if heading { t.trim_start_matches('#').trim() } else { body.trim() };
        let inl = inline_md(body);
        let inl = if heading && !inl.is_empty() { format!("**{}**", inl.replace("**", "")) } else { inl };
        out.push(match list {
            Some(m) => format!("{m} {inl}"),
            None => inl,
        });
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn escape_md(t: &str) -> String {
    let mut o = String::with_capacity(t.len() + 8);
    for c in t.chars() {
        if c.is_ascii_punctuation() {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// One line's inline markup: **bold**, *italic* / _italic_, `code`, [words](http…)
fn inline_md(t: &str) -> String {
    let c: Vec<char> = t.chars().collect();
    let mut o = String::with_capacity(t.len() + 16);
    let find = |from: usize, pat: &[char]| -> Option<usize> { (from..c.len().saturating_sub(pat.len() - 1)).find(|&j| c[j..j + pat.len()] == *pat) };
    let mut i = 0;
    while i < c.len() {
        if c[i] == '`' {
            if let Some(j) = find(i + 1, &['`']) {
                let code: String = c[i + 1..j].iter().collect();
                if !code.trim().is_empty() {
                    o.push('`');
                    o.push_str(&code);
                    o.push('`');
                    i = j + 1;
                    continue;
                }
            }
        }
        if c[i] == '*' && c.get(i + 1) == Some(&'*') {
            if let Some(j) = find(i + 2, &['*', '*']) {
                let inner: String = c[i + 2..j].iter().collect();
                if !inner.trim().is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    o.push_str("**");
                    o.push_str(&inline_md(&inner).replace("**", ""));
                    o.push_str("**");
                    i = j + 2;
                    continue;
                }
            }
        }
        if (c[i] == '*' || c[i] == '_') && c.get(i + 1).is_some_and(|n| !n.is_whitespace() && *n != c[i]) && (i == 0 || !c[i - 1].is_alphanumeric()) {
            let m = c[i];
            if let Some(j) = find(i + 1, &[m]) {
                let inner: String = c[i + 1..j].iter().collect();
                if !inner.ends_with(' ') && c.get(j + 1).map_or(true, |n| !n.is_alphanumeric()) {
                    o.push('*');
                    o.push_str(&escape_md(&inner));
                    o.push('*');
                    i = j + 1;
                    continue;
                }
            }
        }
        if c[i] == '[' {
            if let Some(j) = find(i + 1, &[']', '(']) {
                if let Some(k) = find(j + 2, &[')']) {
                    let words: String = c[i + 1..j].iter().collect();
                    let url: String = c[j + 2..k].iter().collect();
                    let ok = (url.starts_with("https://") || url.starts_with("http://")) && !url.chars().any(|x| x.is_whitespace() || matches!(x, '<' | '>' | '(' | ')' | '[' | ']' | '\\'));
                    if ok && !words.trim().is_empty() {
                        o.push('[');
                        o.push_str(&escape_md(&words));
                        o.push_str("](");
                        o.push_str(&url);
                        o.push(')');
                        i = k + 1;
                        continue;
                    }
                }
            }
        }
        if c[i].is_ascii_punctuation() {
            o.push('\\');
        }
        o.push(c[i]);
        i += 1;
    }
    o
}

/// The thread's scroll (AsstThread mirrors it): following the newest, the
/// view's y that shows the end (None: you scrolled up to read, it stays)
pub fn follow_y(content_h: f32, view_h: f32, following: bool) -> Option<f32> {
    following.then(|| (view_h - content_h).min(0.0))
}

/// Still at the newest (within 24 px of the end): it keeps following
pub fn at_latest(y: f32, content_h: f32, view_h: f32) -> bool {
    y <= (view_h - content_h).min(0.0) + 24.0
}

/// The step icons of tools that act on the desktop (apps, windows, spaces,
/// links, typing, clicking): such a step running or done moves the centre
/// into the island (until ai-brain's `acted`, EVENTS.md)
pub const ACT_ICONS: &[&str] = &["app-window", "squares-four", "browser", "link", "cursor-click", "keyboard", "textbox", "arrow-square-out"];

/// This run acted on the desktop: ai-brain's `acted` when it's there
/// (TODO(ai-brain): EVENTS.md "Chat UI"), else a step that acts (`ACT_ICONS`) running or done
pub fn acted(a: &Value) -> bool {
    if let Some(b) = a["acted"].as_bool() {
        return b;
    }
    a["steps"].as_array().into_iter().flatten().any(|x| matches!(x["state"].as_str(), Some("run") | Some("done")) && ACT_ICONS.contains(&x["icon"].as_str().unwrap_or("")))
}

/// When it acts, it moves (28 Nov: "when it acts, it moves to the island and
/// stays open until closed"): the centre flies into the island, pinned. Once
/// per question: unpinned again by hand, the same run doesn't move it again
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoveOnAct {
    moved: Option<(u64, String)>,
}

impl MoveOnAct {
    /// The state now: true when it should move now (the surface asks `assistant.pin`)
    pub fn check(&mut self, a: &Value) -> bool {
        let stage = a["stage"].as_str().unwrap_or("");
        if stage.is_empty() || mode_of(a) != "centre" || a["pinned"].as_bool() == Some(true) || !acted(a) {
            return false;
        }
        let key = (a["run"].as_u64().unwrap_or(0), s(a, "request"));
        if self.moved.as_ref() == Some(&key) {
            return false;
        }
        self.moved = Some(key);
        true
    }
    /// An `acted` event (`{"kind": "acted", "run": n}`) for this run
    pub fn event(&mut self, a: &Value, run: u64) -> bool {
        let mut a = a.clone();
        if a["run"].as_u64().unwrap_or(0) != run {
            return false;
        }
        a["acted"] = Value::Bool(true);
        self.check(&a)
    }
}

/// The voice's newest levels for the composer's waveform (oldest first)
#[derive(Clone, Debug, PartialEq)]
pub struct LevelBars {
    bars: std::collections::VecDeque<f32>,
    n: usize,
}

impl LevelBars {
    pub fn new(n: usize) -> LevelBars {
        LevelBars { bars: std::iter::repeat(0.0).take(n).collect(), n }
    }
    /// A new level, 0..1 (a little lift, so a quiet voice still moves)
    pub fn push(&mut self, level: f32) {
        let l = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
        self.bars.push_back((l.sqrt() * 1.1).min(1.0));
        while self.bars.len() > self.n {
            self.bars.pop_front();
        }
    }
    pub fn clear(&mut self) {
        *self = LevelBars::new(self.n);
    }
    pub fn bars(&self) -> Vec<f32> {
        self.bars.iter().copied().collect()
    }
}

/// The composer's Enter: what's typed asked from this surface (`centre` or
/// `island`), at any stage (a run going stops for it, as in the host)
pub fn send_call(text: &str, source: &str) -> Option<(String, Value)> {
    let t = text.trim();
    (!t.is_empty()).then(|| ("assistant.ask".to_string(), serde_json::json!([t, source])))
}

/// The host's assistant calls the panel's buttons use (host assistant/mod.rs
/// `act` handles each: its test checks the names against its own match)
pub const HOST_CALLS: &[&str] = &["newChat", "pin", "toSidebar", "close", "starter", "recall", "mic", "stop", "chooseModel", "confirm", "consent", "ask", "pick", "draft", "openLink"];

/// What you type at the home offers at most this many chips
pub const TYPED_CHIPS: usize = 3;

/// A chip's words with what's typed in them, quoted and cut short
fn quoted(draft: &str) -> String {
    format!("\u{201c}{}\u{201d}", one_line(draft, 28))
}

/// The centre's chips while it's still the home and you type (29 Nov:
/// "make this also better": an assistant, not Search's result list): at most
/// three, in the suggestions' place: an app or action the words name (the
/// host's suggestion), "Search the web for “…”", "Find files named “…”".
/// One glyph style, no app art; nothing that repeats Enter ("Ask Tessera")
/// or the header ("Ask in sidebar"). Enter asks; Tab or the arrows choose a
/// chip, and Enter on it runs it (the host's `pick`). None once it's a chat.
pub fn home_rows(a: &Value, draft: &str) -> Vec<PanelRow> {
    if has_chat(a) || a["stage"].as_str() != Some("typing") || draft.trim().is_empty() {
        return Vec::new();
    }
    let d = draft.trim();
    let mut out: Vec<PanelRow> = Vec::new();
    let rows = a["suggest"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    // (an app or action the words name: the first of the host's suggestions)
    if let Some(x) = rows.iter().find(|x| x["section"].as_str() == Some("suggest") && !s(x, "id").is_empty() && !s(x, "title").is_empty()) {
        let mut r = PanelRow::new("suggest", SUGGESTIONS, s(x, "title"), "");
        r.id = s(x, "id");
        let g = s(x, "glyph");
        r.glyph = if g.is_empty() || g == "app-window" { "app-window".into() } else { g };
        out.push(r);
    }
    let has = |id: &str| rows.iter().any(|x| x["id"].as_str() == Some(id));
    for (id, title, glyph) in [("web", format!("Search the web for {}", quoted(d)), "globe"), ("files", format!("Find files named {}", quoted(d)), "folder")] {
        // (the host offers them while typing; until its answer comes, the same chips)
        if has(id) || !rows.iter().any(|x| x["section"].as_str() == Some("apps")) {
            let mut r = PanelRow::new("apps", IN_APPS, title, "");
            r.id = id.into();
            r.glyph = glyph.into();
            out.push(r);
        }
    }
    out.truncate(TYPED_CHIPS);
    out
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

    fn state(session: i64, run: u64, stage: &str, q: &str, answer: &str) -> Value {
        json!({"session": session, "run": run, "stage": stage, "request": q, "answer": answer, "steps": [], "backend": "local", "model": "qwen2.5:3b", "mode": "centre"})
    }

    /// The host's publish: its state, with the log's `chat` put in
    fn publish(log: &mut ChatLog, mut a: Value) -> Value {
        log.observe(&a);
        a["chat"] = log.to_json();
        a
    }

    fn kinds_of(rows: &[ChatRow]) -> Vec<&'static str> {
        rows.iter().map(|r| r.kind).collect()
    }

    #[test]
    fn the_chat_appends_each_turn() {
        let mut log = ChatLog::default();
        // the home: nothing asked
        let a = publish(&mut log, state(1, 0, "typing", "", ""));
        assert!(!has_chat(&a));
        assert!(chat_rows(&a, "").is_empty());
        // asked: the question, then thinking
        let a = publish(&mut log, state(1, 1, "thinking", "Hi", ""));
        assert!(has_chat(&a));
        assert_eq!(kinds_of(&chat_rows(&a, "")), ["user", "thinking"]);
        assert!(chat_rows(&a, "")[0].first);
        // answered; asked again: the first turn moves into `chat`
        let a = publish(&mut log, state(1, 1, "answer", "Hi", "Hello!"));
        assert_eq!(kinds_of(&chat_rows(&a, "")), ["user", "reply"]);
        assert_eq!(chat_rows(&a, "")[1].extra, "On this computer · qwen2.5:3b");
        let a = publish(&mut log, state(1, 2, "thinking", "Weather?", ""));
        assert_eq!(a["chat"].as_array().unwrap().len(), 1);
        assert_eq!(a["chat"][0]["answer"], "Hello!");
        let rows = chat_rows(&a, "");
        assert_eq!(kinds_of(&rows), ["user", "reply", "user", "thinking"]);
        assert_eq!(rows[2].text, "Weather?");
        assert!(!rows[1].live && rows[3].live);
        // (a recalled exchange: other words, the same run: a turn of its own)
        let a = publish(&mut log, state(1, 2, "answer", "Weather?", "Sunny."));
        let a2 = publish(&mut log, state(1, 2, "answer", "Why is the sky blue?", "Rayleigh."));
        assert_eq!(a2["chat"].as_array().unwrap().len(), 2);
        let _ = a;
        // typing the next question after an answer: the turns stay
        let a = publish(&mut log, state(1, 2, "typing", "Why is the sky blue?", "Rayleigh."));
        assert_eq!(kinds_of(&chat_rows(&a, "")), ["user", "reply", "user", "reply", "user", "reply"]);
        // listening for the next: the turns stay, the words heard come last
        let mut l = state(1, 2, "listening", "Why is the sky blue?", "Rayleigh.");
        l["partial"] = json!("what's on my");
        let a = publish(&mut log, l);
        let rows = chat_rows(&a, "");
        assert_eq!(rows.len(), 6, "the words heard are the composer's, not a bubble");
        assert_eq!(ViewData::of(&a).partial, "what's on my");
        // closed, another session, New chat: it starts again
        let a = publish(&mut log, state(1, 0, "", "", ""));
        assert!(log.is_empty() && chat_rows(&a, "").is_empty() && !has_chat(&a));
        publish(&mut log, state(2, 3, "answer", "a", "b"));
        let a = publish(&mut log, state(2, 4, "answer", "c", "d"));
        assert_eq!(log.len(), 1);
        let a3 = publish(&mut log, state(3, 4, "answer", "c", "d"));
        assert_eq!(log.len(), 0);
        let _ = (a, a3);
        publish(&mut log, state(3, 5, "answer", "e", "f"));
        publish(&mut log, state(3, 6, "answer", "g", "h"));
        let a = publish(&mut log, state(3, 6, "typing", "", ""));
        assert!(log.is_empty() && !has_chat(&a), "New chat: the home again");
        // (at most CHAT_MOST earlier turns)
        for i in 0..(CHAT_MOST as u64 + 5) {
            publish(&mut log, state(4, i, "answer", &format!("q{i}"), "a"));
        }
        assert_eq!(log.len(), CHAT_MOST);
    }

    #[test]
    fn the_reply_streams_in() {
        let mut log = ChatLog::default();
        let mut last = String::new();
        for t in ["The", "The sky", "The sky is **blue**"] {
            let a = publish(&mut log, state(1, 1, "thinking", "Sky?", t));
            let rows = chat_rows(&a, "");
            assert_eq!(kinds_of(&rows), ["user", "reply"], "one reply growing, not a row per piece");
            assert_eq!(rows[1].state, "streaming");
            assert!(rows[1].text.len() > last.len());
            last = rows[1].text.clone();
        }
        let a = publish(&mut log, state(1, 1, "answer", "Sky?", "The sky is **blue**."));
        let rows = chat_rows(&a, "");
        assert_eq!(rows[1].state, "done");
        assert_eq!(log.len(), 0, "the same turn, not a new one");
        assert_eq!(voice_mode(&a), "idle");
        assert_eq!(voice_mode(&state(1, 1, "thinking", "x", "")), "thinking");
        assert_eq!(voice_mode(&state(1, 1, "listening", "", "")), "listening");
        let mut sp = state(1, 1, "answer", "x", "y");
        sp["speaking"] = json!(true);
        assert_eq!(voice_mode(&sp), "speaking");
    }

    #[test]
    fn steps_and_asks_inline() {
        let mut a = state(1, 1, "thinking", "Open YouTube on Zen", "");
        a["steps"] = json!([{"icon": "app-window", "text": "Opening Zen…", "state": "run"}]);
        let rows = chat_rows(&a, "");
        // a step running: its chip (spinner), no thinking dots as well
        assert_eq!(kinds_of(&rows), ["user", "step"]);
        assert_eq!(rows[1].text, "Opening Zen…");
        assert_eq!(rows[1].state, "run");
        assert_eq!(rows[1].mark, "");
        assert_eq!(rows[1].icon, crate::icons::glyph("app-window"));
        // done: ✓; failed: ✕
        a["steps"] = json!([{"icon": "app-window", "text": "Opened Zen", "state": "done"}, {"icon": "globe", "text": "Reading x.org", "state": "fail"}]);
        let rows = chat_rows(&a, "");
        assert_eq!(rows[1].mark, crate::icons::glyph("check"));
        assert_eq!(rows[2].mark, crate::icons::glyph("x"));
        assert_eq!(kinds_of(&rows), ["user", "step", "step", "thinking"]);
        // a changing tool asks: inline Allow / Not now, the asking step not drawn twice
        let mut c = state(1, 1, "confirm", "Close Firefox", "");
        c["steps"] = json!([{"icon": "app-window", "text": "Closing Firefox", "state": "ask"}]);
        c["confirm"] = json!("Close Firefox?");
        c["yes"] = json!("Close");
        let rows = chat_rows(&c, "");
        assert_eq!(kinds_of(&rows), ["user", "ask"]);
        assert_eq!(rows[1].text, "Close Firefox?");
        assert_eq!(rows[1].yes, "Close");
        assert!(rows[1].live);
        c["yes"] = json!("");
        assert_eq!(chat_rows(&c, "")[1].yes, "Allow");
        // the cloud ask: "Send to …?" with Send and Don't ask again
        let mut k = state(1, 1, "consent", "Hi", "");
        k["consent"] = json!("Claude");
        let rows = chat_rows(&k, "");
        assert_eq!(kinds_of(&rows), ["user", "cloud"]);
        assert_eq!(rows[1].text, "Send to Claude?");
        assert_eq!(rows[1].extra, "Don't ask again");
        // an earlier turn's asks are history: only its chips
        let mut log = ChatLog::default();
        let mut done = state(1, 1, "answer", "Close Firefox", "Closed.");
        done["steps"] = json!([{"icon": "app-window", "text": "Closing Firefox", "state": "done"}]);
        publish(&mut log, done);
        let a = publish(&mut log, state(1, 2, "thinking", "Next", ""));
        assert_eq!(kinds_of(&chat_rows(&a, "")), ["user", "step", "reply", "user", "thinking"]);
        // an error, the setup, a screen look's thumbnail
        let mut e = state(1, 1, "error", "Hi", "");
        e["error"] = json!("Ollama didn't start.");
        assert_eq!(kinds_of(&chat_rows(&e, "")), ["user", "error"]);
        assert_eq!(kinds_of(&chat_rows(&state(1, 1, "setup", "Hi", ""), "")), ["user", "setup"]);
        let mut i = state(1, 1, "answer", "What's on my screen?", "A terminal.");
        i["image"] = json!("/tmp/look.png");
        let rows = chat_rows(&i, "");
        assert_eq!(kinds_of(&rows), ["user", "image", "reply"]);
        assert_eq!(rows[1].image, "/tmp/look.png");
        let mut i2 = state(1, 1, "answer", "q", "a");
        i2["steps"] = json!([{"icon": "monitor", "text": "Looking at your screen", "state": "done", "image": "/tmp/l2.png"}]);
        assert_eq!(chat_rows(&i2, "")[1].image, "/tmp/l2.png");
    }

    #[test]
    fn the_reply_being_read_aloud() {
        let mut log = ChatLog::default();
        publish(&mut log, state(1, 1, "answer", "a", "First."));
        let mut a = publish(&mut log, state(1, 2, "answer", "b", "Second."));
        a["speaking"] = json!(true);
        let rows = chat_rows(&a, "");
        assert_eq!(rows.iter().filter(|r| r.speaking).count(), 1);
        assert!(rows[3].speaking, "a voice answer: the newest");
        let rows = chat_rows(&a, "First.");
        assert!(rows[1].speaking && !rows[3].speaking, "Read aloud pressed on the first");
        a["speaking"] = json!(false);
        assert!(chat_rows(&a, "First.").iter().all(|r| !r.speaking));
    }

    #[test]
    fn the_thread_follows_the_newest() {
        // short: no scroll
        assert_eq!(follow_y(200.0, 400.0, true), Some(0.0));
        // taller than the view: the end shows
        assert_eq!(follow_y(900.0, 400.0, true), Some(-500.0));
        // you scrolled up to read: it stays
        assert_eq!(follow_y(900.0, 400.0, false), None);
        assert!(at_latest(-500.0, 900.0, 400.0));
        assert!(at_latest(-480.0, 900.0, 400.0));
        assert!(!at_latest(-100.0, 900.0, 400.0));
        assert!(at_latest(0.0, 200.0, 400.0));
    }

    #[test]
    fn it_moves_to_the_island_when_it_acts() {
        let mut m = MoveOnAct::default();
        let mut a = state(1, 1, "thinking", "Open YouTube on Zen", "");
        assert!(!m.check(&a), "nothing done yet");
        a["steps"] = json!([{"icon": "magnifying-glass", "text": "Searching the web…", "state": "run"}]);
        assert!(!m.check(&a), "a search doesn't act on the desktop");
        a["steps"] = json!([{"icon": "app-window", "text": "Opening Zen…", "state": "ask"}]);
        assert!(!m.check(&a), "asked first: not yet");
        a["steps"] = json!([{"icon": "app-window", "text": "Opening Zen…", "state": "run"}]);
        assert!(m.check(&a), "it acts: move");
        assert!(!m.check(&a), "once a run");
        a["steps"][0]["state"] = json!("done");
        assert!(!m.check(&a));
        // already in the island, or pinned: nothing to move
        let mut b = state(1, 2, "thinking", "Close it", "");
        b["steps"] = json!([{"icon": "app-window", "text": "Closing Zen", "state": "run"}]);
        b["pinned"] = json!(true);
        assert!(!m.check(&b));
        b["pinned"] = json!(false);
        b["mode"] = json!("island");
        assert!(!m.check(&b));
        // ai-brain's `acted` comes first, either way
        let mut c = state(1, 3, "thinking", "Type hello", "");
        c["acted"] = json!(true);
        assert!(m.check(&c));
        let mut d = state(1, 4, "thinking", "x", "");
        d["acted"] = json!(false);
        d["steps"] = json!([{"icon": "app-window", "text": "Opening Zen…", "state": "run"}]);
        assert!(!m.check(&d));
        // the event form, for its run only
        let e = state(1, 5, "thinking", "y", "");
        assert!(!m.event(&e, 4));
        assert!(m.event(&e, 5));
        assert!(!m.event(&e, 5));
        // closed: never
        assert!(!MoveOnAct::default().check(&json!({"stage": "", "acted": true, "mode": "centre"})));
    }

    #[test]
    fn the_composer_sends_and_the_home_offers_rows() {
        assert_eq!(send_call("  hi  ", "centre"), Some(("assistant.ask".to_string(), json!(["hi", "centre"]))));
        assert_eq!(send_call("   ", "island"), None);
        let s = json!([{"id": "web", "section": "apps", "title": "Search the web"}, {"id": "files", "section": "apps", "title": "Search files"}]);
        let mut a = json!({"stage": "typing", "suggest": s, "session": 1});
        let r = home_rows(&a, "fire");
        assert_eq!(kinds(&r), ["apps", "apps"]);
        assert_eq!(r[0].id, "web");
        assert_eq!(r[0].title, "Search the web for \u{201c}fire\u{201d}");
        a["request"] = json!("asked before");
        assert!(home_rows(&a, "fire").is_empty(), "a chat: no rows, Enter sends");
        let mut w = LevelBars::new(4);
        w.push(1.0);
        w.push(0.25);
        w.push(f32::NAN);
        assert_eq!(w.bars().len(), 4);
        assert_eq!(w.bars()[1], 1.0);
        assert!((w.bars()[2] - 0.55).abs() < 1e-6);
        assert_eq!(w.bars()[3], 0.0);
        w.clear();
        assert!(w.bars().iter().all(|b| *b == 0.0));
    }

    #[test]
    fn typing_at_the_home_offers_three_compact_chips() {
        let s = json!([
            {"id": "say:open Firefox", "section": "suggest", "title": "Open Firefox", "icon": "firefox", "glyph": "app-window"},
            {"id": "web", "section": "apps", "title": "Search the web", "icon": "web-browser", "glyph": "globe"},
            {"id": "files", "section": "apps", "title": "Search files", "icon": "org.gnome.Terminal", "glyph": "folder"},
            {"id": "store", "section": "apps", "title": "Search App Store", "glyph": "storefront"},
            {"id": "sidebar", "section": "apps", "title": "Ask in sidebar", "tessera": true, "glyph": "sidebar-simple"},
        ]);
        let a = json!({"stage": "typing", "suggest": s, "session": 1});
        let r = home_rows(&a, "  fire fox  ");
        // the app it names, the web, files: no "Ask Tessera", no store, no sidebar
        assert_eq!(r.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["say:open Firefox", "web", "files"]);
        assert_eq!(r[0].title, "Open Firefox");
        assert_eq!(r[1].title, "Search the web for \u{201c}fire fox\u{201d}");
        assert_eq!(r[2].title, "Find files named \u{201c}fire fox\u{201d}");
        // one glyph style, never an app's own art (the files row had a terminal's)
        assert_eq!(r.iter().map(|r| r.glyph.as_str()).collect::<Vec<_>>(), ["app-window", "globe", "folder"]);
        assert!(r.iter().all(|r| r.icon.is_empty()));
        assert!(r.len() <= TYPED_CHIPS);
        // (the host's suggestions not here yet: the web and files at once, no jump later)
        let r = home_rows(&json!({"stage": "typing", "session": 1}), "weather");
        assert_eq!(r.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["web", "files"]);
        // nothing typed, or not the home: none
        assert!(home_rows(&a, "  ").is_empty());
        assert!(home_rows(&json!({"stage": "thinking", "request": "x"}), "fire").is_empty());
        // a long text is cut in the chip
        let r = home_rows(&json!({"stage": "typing"}), &"x".repeat(80));
        assert!(r[0].title.chars().count() < 60);
        // Tab chooses a chip, Enter on it runs it, Enter with none asks
        let sel: Vec<bool> = r.iter().map(PanelRow::selectable).collect();
        assert_eq!(nav(&sel, -1, "tab"), Nav::Move(0));
        assert_eq!(nav(&sel, 0, "enter"), Nav::Run(0));
        assert_eq!(nav(&sel, -1, "enter"), Nav::Ask);
        assert_eq!(run_call(&r[0], "x", false), Some(("assistant.pick".into(), json!(["web", "x"]))));
    }

    /// Every button of the panel and what the host is asked (29 Nov: "none of
    /// the buttons works": they all must reach `assistant.<call>`)
    #[test]
    fn every_panel_button_reaches_its_host_call() {
        for (what, arg, call, args) in [
            ("newChat", "", "assistant.newChat", json!([])),
            ("pin", "", "assistant.pin", json!([])),
            ("toSidebar", "", "assistant.toSidebar", json!([])),
            ("close", "", "assistant.close", json!([])),
            ("starter", "today", "assistant.starter", json!(["today"])),
            ("recall", "0", "assistant.recall", json!(["0"])),
            ("mic", "", "assistant.mic", json!([])),
            ("stop", "", "assistant.stop", json!([])),
            ("model", "local:qwen2.5:3b", "assistant.chooseModel", json!(["local:qwen2.5:3b"])),
            ("confirm", "yes", "assistant.confirm", json!([true])),
            ("fold", "min", "", json!(null)),
        ] {
            if local_act(what) {
                assert_eq!(call, "", "{what} is the surface's own");
                continue;
            }
            assert_eq!(call_for(what, arg), (call.to_string(), args), "{what}");
            // (and the host has a handler of that name: host assistant/mod.rs HOST_CALLS)
            assert!(HOST_CALLS.contains(&call.trim_start_matches("assistant.")), "{call}");
        }
        // send: the composer's Enter
        assert_eq!(send_call("hello", "centre"), Some(("assistant.ask".to_string(), json!(["hello", "centre"]))));
        assert!(HOST_CALLS.contains(&"ask"));
    }

    #[test]
    fn light_markdown_for_the_replies() {
        assert_eq!(reply_markdown("Hello."), "Hello\\.");
        assert_eq!(reply_markdown("It is **blue** and *calm*."), "It is **blue** and *calm*\\.");
        assert_eq!(reply_markdown("# Title\nText"), "**Title**\nText");
        assert_eq!(reply_markdown("Steps:\n- one\n- two\nDone"), "Steps\\:\n\n- one\n- two\n\nDone");
        assert_eq!(reply_markdown("1. a\n2. b"), "1. a\n2. b");
        assert_eq!(reply_markdown("Run `ls -la` now"), "Run `ls -la` now");
        assert_eq!(reply_markdown("See [the docs](https://a.org/x) or [bad](javascript:x)"), "See [the docs](https://a.org/x) or \\[bad\\]\\(javascript\\:x\\)");
        // (an unclosed ** while it streams, HTML, snake_case: as they are)
        assert_eq!(reply_markdown("so **bo"), "so \\*\\*bo");
        assert_eq!(reply_markdown("<b>x</b>"), "\\<b\\>x\\<\\/b\\>");
        assert_eq!(reply_markdown("my_var_name"), "my\\_var\\_name");
        assert_eq!(reply_markdown("```\nlet x = 1;\n```"), "let x \\= 1\\;");
        assert_eq!(reply_markdown("a\n\n\n\nb\n\n"), "a\n\nb");
        // every form parses
        for t in ["Hello.", "It is **blue** and *calm*.", "# T\n- a\n- b\n\n1. c", "so **bo", "<img src=x>", "| a | b |\n|---|---|", "> quote", "x_y_z * 3 = 4 ** 2", "[a](https://b.c)", "`unclosed", "\\ back"] {
            assert!(slint::StyledText::from_markdown(&reply_markdown(t)).is_ok(), "{t:?} -> {:?}", reply_markdown(t));
        }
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
