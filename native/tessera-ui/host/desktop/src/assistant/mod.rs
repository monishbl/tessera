//! The assistant: a small Siri in the island, on a model on this computer.
//!
//! You ask by typing (its shortcut, or "Ask" in the island) or by voice
//! (voice commands' hold-to-talk and wake word: `assistant.listen` /
//! `assistant.heard`). It answers in the island's card (the menu bar's
//! assistant.rs draws it from the state `assistant`), with each tool it uses
//! as a chip, then a short answer, links, Follow-up, Stop, Copy and, for a
//! long answer, Continue in sidebar.
//!
//! The model: Ollama on this computer, always first (Settings → Assistant's
//! `assistant.model`; else the small default once downloaded; else any it
//! has). None there: the AI sidebar's model, asking each time before
//! anything is sent ("Send to <model>?"; `assistant.cloudNoAsk` stops the
//! asking), without tools. Neither: the island offers to set it up: Ollama
//! from the system's packages (Software Update's install, with its password
//! dialog: never a script from the web), then the model through Ollama's
//! own API (/api/pull), its progress in the island and in Settings.
//!
//! Tools (28 Nov evening): one compact set, always the same (tools.rs: the
//! model's tools, the policy, the chips): voice commands' actions
//! (screen/voice_intent.rs, run by screen/voice_exec.rs) and the
//! assistant's own (act.rs: a link in a named browser, tiling, media,
//! typing and keys, read-only commands (shell.rs); look.rs: a look at the
//! screen). The fast path (intent.rs) runs what it understands at once,
//! without the model ("Open YouTube on Zen browser"); the rest goes to the
//! model. At most `assistant.maxSteps` (1–10, 5) tool calls a request
//! (turn.rs); then one more turn for the answer. A tool that acts on the
//! desktop moves the conversation into the island, pinned (`acted`).
//!
//! One engine for every surface (28 Nov): the sidebar (`ask [text,
//! "sidebar"]`, when its model runs here) and Search's Ask AI (`"search"`)
//! ask here too, so they have the same tool loop, the same routing and the
//! same speed; their runs don't open the island, and what happens goes back
//! to them as events (core assist.rs, ~/tessera-verify/ai-unify/EVENTS.md).
//! The conversation is the one thread (core thread.rs): every request reads
//! it, bounded, and every answer goes into it (the sidebar's chat), tagged
//! with where it was asked; only New chat (`newChat`) starts another. The
//! model is the one registry's choice (core registry.rs, `ai.model`), and a
//! cloud model is asked about first in the one way (core cloud_ask.rs).
//!
//! Privacy: nothing asked from an app marked private goes into the thread
//! or to the cloud.
//!
//! Calls (and the `assistant` IPC target, the same names):
//!   assistant.toggle [source]  the shortcut: the field opens, or it all closes
//!   assistant.escape           Esc anywhere: it closes (a request running is dropped)
//!   assistant.demo [stage, request, answer]  states without a model, for visual checks
//!   assistant.open [source]    the field ("Ask" in the island)
//!   assistant.ask [text, source]  a request (typed, or heard)
//!   assistant.listen [source] / assistant.heard [text] / assistant.level [0..1]
//!                              voice: listening (the light follows the level), then the words
//!   assistant.stop | close | followUp | copy | sidebar | openLink [url]
//!   assistant.stopFrom [source] stop the request only when it's that surface's
//!   assistant.newChat          the one thread starts again (the card's New chat)
//!   assistant.read             Read aloud / Stop (speak.rs; `spoken [key]` from tts.rs)
//!   assistant.confirm [yes]    a changing tool's question answered
//!   assistant.consent [yes, always]  "Send to <model>?" answered
//!   assistant.setup | pull [model, "quiet"?] | cancelPull | refresh | useModel [model] | installDone [ok]
//!   assistant.install | serve | stopServe | delete [model]   Settings → AI & Sidebar → Models
//!   assistant.draft [text]     the words in the bar as you type: the panel's
//!                              suggestions (suggest.rs) for them, in the state
//!   assistant.pick [id, text]  a suggestion or a "Search in apps" row picked

mod act;
mod home;
mod intent;
mod look;
mod shell;
mod speak;
mod suggest;
mod tools;
mod turn;

use serde_json::{json, Value};
use std::any::Any;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tessera_core::host::{Host, Service};
use tessera_core::services::ai::keys::{self, Keys};
use tessera_core::services::ai::models::{self, Opts, Settings};
use tessera_core::services::ai::ollama::{self, Call, Reply};
use crate::screen::voice_exec as exec;
use crate::screen::voice_intent::{site, web_link, Action};
use tools::{Decision, Tool};
use tessera_core::services::ai::{prompt, stream, Event};
use tessera_core::services::ai::assist::{self, AssistEvent, Source};
use tessera_core::services::ai::{cloud_ask, on_screen, registry, thread};

const NAME: &str = "Assistant";
/// A request is at most this long
const MOST: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Stage {
    #[default]
    Idle,
    Typing,
    Listening,
    Thinking,
    Confirm,
    Consent,
    Answer,
    Error,
    Setup,
}

impl Stage {
    fn word(self) -> &'static str {
        match self {
            Stage::Idle => "",
            Stage::Typing => "typing",
            Stage::Listening => "listening",
            Stage::Thinking => "thinking",
            Stage::Confirm => "confirm",
            Stage::Consent => "consent",
            Stage::Answer => "answer",
            Stage::Error => "error",
            Stage::Setup => "setup",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Step {
    icon: &'static str,
    text: String,
    /// run | done | fail | ask | no
    state: &'static str,
}


/// What Ollama is here
#[derive(Clone, Debug, Default, PartialEq)]
struct Info {
    has_binary: bool,
    running: bool,
    models: Vec<String>,
}

/// A local turn's timings, for the log
#[derive(Clone, Debug, Default)]
struct Timing {
    /// from the request sent to its end, and to its first words shown (0: none)
    ms: u64,
    first_ms: u64,
    /// Ollama's: the prompt's tokens (all of them, and those read again:
    /// not in its cache), reading them, writing, loading the model
    prompt_tokens: u64,
    new_tokens: u64,
    prompt_ms: u64,
    eval_ms: u64,
    load_ms: u64,
}

enum Inner {
    Reply { gen: u64, turn: u64, model: String, r: Result<Reply, String>, t: Timing },
    /// the words so far of a local turn, streamed
    Partial { gen: u64, text: String },
    /// a turn's watch went off (turn::TURN_LIMIT_S)
    Timeout { gen: u64, turn: u64 },
    /// the model loaded and the prompt's start read ahead
    Warmed { model: String, ms: u64, r: Result<(), String> },
    /// no local model to ask (why, for the log)
    NoLocal { gen: u64, why: String },
    ToolDone { gen: u64, got: exec::Got },
    /// a look at the screen: its thumbnail (look.rs), its words so far
    LookImage { gen: u64, path: String },
    LookPartial { gen: u64, text: String },
    Cloud(Event),
    CloudFailed(u64, String),
    Status(Info),
    Pull { name: String, fraction: f32, words: String },
    PullDone { name: String, r: Result<(), String> },
    /// Settings → Models' Start, Stop or Delete is done: what went wrong ("" nothing)
    Managed(String),
    /// the file manager's desktop id (its icon for "Search files")
    FileManager(String),
    /// what's around as it opened: the centre's suggestions (home.rs)
    Home(home::Ctx),
}

/// `ollama serve` is started once a minute at most (this computer's own, for this user)
static SERVE_AT: AtomicU64 = AtomicU64::new(0);

/// Ollama answering at `base`, started if it's installed and isn't running
fn ensure_server(base: &str) -> Result<(), String> {
    if ollama::version(base).is_some() {
        return Ok(());
    }
    if !ollama::is_local(base) {
        return Err(format!("Ollama doesn't answer at {base}."));
    }
    if !tessera_core::util::on_path("ollama") {
        return Err("Ollama isn't installed.".into());
    }
    let now = tessera_core::util::now_ms() as u64;
    if now.saturating_sub(SERVE_AT.load(Ordering::Relaxed)) > 60_000 {
        SERVE_AT.store(now, Ordering::Relaxed);
        crate::screen::util::detached(&["setsid", "-f", "ollama", "serve"]);
    }
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if ollama::version(base).is_some() {
            return Ok(());
        }
    }
    Err("Ollama didn't start.".into())
}

/// The `ollama` processes that are this user's (`ollama serve` started by
/// Tessera or by hand; never the system service's, which runs as its own user)
fn my_ollama_pids() -> Vec<i32> {
    let me = unsafe { libc::getuid() };
    let mut out = Vec::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
        let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
        if comm.trim() != "ollama" {
            continue;
        }
        let status = std::fs::read_to_string(e.path().join("status")).unwrap_or_default();
        if uid_of(&status) == Some(me) {
            out.push(pid);
        }
    }
    out
}

/// /proc/<pid>/status's real user id
fn uid_of(status: &str) -> Option<u32> {
    status.lines().find_map(|l| l.strip_prefix("Uid:")).and_then(|r| r.split_whitespace().next()?.parse().ok())
}

/// Stop Ollama (Settings → Models' Stop): this user's `ollama serve`
/// asked to end; Err when it still answers (the system service)
fn stop_server(base: &str) -> Result<(), String> {
    for pid in my_ollama_pids() {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    for _ in 0..20 {
        if ollama::version(base).is_none() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err("Ollama still runs: it's the system service. Stop it with “sudo systemctl stop ollama”.".into())
}

/// The model to use: the one chosen (for the assistant, for voice, or the
/// default local model), else the default once downloaded, else any
fn choose(models: &[String], pref: &str) -> Option<String> {
    // (none chosen: the default, else another that uses tools well; never a
    // vision model that can't use tools (Gemma 3), while one that can is
    // there; one that sees AND uses tools (Qwen3-VL, Ministral 3) is fine)
    let usable: Vec<String> = models.iter().filter(|m| !look::NO_TOOLS.iter().any(|f| m.to_lowercase().starts_with(f)) || ollama::same_tag(m, pref)).cloned().collect();
    ollama::pick(&usable, &ollama::assistant_wanted(pref), &[]).or_else(|| ollama::pick(models, &[pref], &[]))
}

/// The feature a request is for: voice has its own model and its own "ask before the cloud"
fn feature_of(source: &str) -> ollama::Feature {
    if source == "voice" {
        ollama::Feature::Voice
    } else {
        ollama::Feature::Assistant
    }
}


/// What a model can do, by /api/show's capabilities (asked once a model):
/// (it takes tools, it sees images). Not known (Ollama didn't answer):
/// tools yes, images no
fn abilities(base: &str, model: &str) -> (bool, bool) {
    static SEEN: std::sync::Mutex<Vec<(String, (bool, bool))>> = std::sync::Mutex::new(Vec::new());
    if let Some(b) = SEEN.lock().ok().and_then(|l| l.iter().find(|x| x.0 == model).map(|x| x.1)) {
        return b;
    }
    let Ok(d) = ollama::show(base, model) else { return (true, false) };
    let b = (d.tools.unwrap_or(true), d.vision);
    if let Ok(mut l) = SEEN.lock() {
        l.push((model.to_string(), b));
    }
    b
}

/// Whether a model takes tools: Gemma 3 doesn't, and Ollama refuses a request with tools for it
fn takes_tools(base: &str, model: &str) -> bool {
    abilities(base, model).0
}

/// What the assistant calls you: Settings → About's name (`today.name`),
/// else the account's full name; its first word ("" none, never the login)
fn user_name(cfg: &Value) -> String {
    let set = cfg["today"]["name"].as_str().unwrap_or("").trim().to_string();
    let full = if set.is_empty() {
        let (gecos, login) = unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() {
                (String::new(), String::new())
            } else {
                (std::ffi::CStr::from_ptr((*pw).pw_gecos).to_string_lossy().into_owned(), std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned())
            }
        };
        let g = gecos.split(',').next().unwrap_or("").trim().to_string();
        if g.eq_ignore_ascii_case(&login) {
            String::new()
        } else {
            g
        }
    } else {
        set
    };
    full.split_whitespace().next().unwrap_or("").to_string()
}

/// The system prompt every request starts with (the warm-up reads the same)
fn system_message(cfg: &Value) -> Value {
    let mut s = turn::system_prompt(&tessera_core::util::now("%A %-d %B %Y"), &user_name(cfg));
    if !tools::tools_on(cfg) {
        s += tools::CHAT_ONLY;
    }
    json!({"role": "system", "content": s})
}

/// The model on this computer to ask (None: Ollama isn't here, or has no
/// model). The list is Ollama's `pulled` (kept 30 s), so a turn doesn't ask
/// for it again each time.
fn local_model(base: &str, pref: &str) -> Option<String> {
    if !ollama::is_local(base) {
        return None;
    }
    let list = match ollama::pulled(base) {
        Some(l) => l,
        None => {
            ensure_server(base).ok()?;
            ollama::forget_pulled();
            ollama::pulled(base)?
        }
    };
    choose(&list, pref)
}

/// One local turn (a thread), streamed: `on` hears its words as they come;
/// it stops when `stop` says so. Err(None) when there's no local model to ask
fn local_turn(base: &str, pref: &str, messages: &[Value], tools: &Value, options: &Value, stop: &dyn Fn() -> bool, on: &mut dyn FnMut(&str)) -> Result<(String, Reply, Timing), (Option<String>, String)> {
    let model = local_model(base, pref).ok_or((None, pref.to_string()))?;
    let none = json!([]);
    let tools = if takes_tools(base, &model) { tools } else { &none };
    let t0 = std::time::Instant::now();
    let mut first_ms = 0u64;
    let mut hear = |w: &str| {
        if first_ms == 0 {
            first_ms = t0.elapsed().as_millis().max(1) as u64;
        }
        on(w)
    };
    // (a voice question's own options: speak.rs voice_options)
    let mut body = ollama::stream_body(&model, messages, tools);
    if let Some(o) = options.as_object() {
        for (k, v) in o {
            body["options"][k] = v.clone();
        }
    }
    let s = ollama::chat_stream(base, &body, stop, &mut hear).map_err(|e| (Some(e), model.clone()))?;
    let r = s.reply().map_err(|e| (Some(e), model.clone()))?;
    let t = Timing { ms: t0.elapsed().as_millis() as u64, first_ms, prompt_tokens: s.prompt_tokens, new_tokens: s.new_tokens(), prompt_ms: s.prompt_ms, eval_ms: s.eval_ms, load_ms: s.load_ms };
    Ok((model, r, t))
}

/// When the model was last warmed (ms since the epoch): once in 4 minutes at most
static WARM_AT: AtomicU64 = AtomicU64::new(0);

/// Where it shows (28 Nov: always the centre, in Search's place; the old
/// `assistant.show` choice is gone, host/shell common.rs migrates it): the
/// island only once its conversation is pinned there (the centre's Pin to
/// island), until it closes
pub fn place_mode(pinned: bool) -> &'static str {
    if pinned {
        "island"
    } else {
        "centre"
    }
}

/// "Open in sidebar": the calls that open the sidebar on the one thread
/// (the centre closes after them); none for a private app's session (the
/// sidebar's model may be a cloud one)
pub fn to_sidebar_calls(private: bool) -> Vec<(&'static str, Value)> {
    if private {
        return vec![];
    }
    vec![("sidebar.tab", json!([0])), ("panels.show", json!(["sidebar", ""]))]
}

/// Where a request goes when no model runs on this computer
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoModel {
    /// asked from a private app: nothing sent, said so
    Private,
    /// a cloud model is set up: asked about first ("Send to …?")
    Cloud,
    /// the sidebar's or Search's request: an error row with the words
    Error,
    /// the island and centre: the setup (Download) with the words
    Setup,
}

fn no_model_route(private: bool, cloud: bool, quiet: bool) -> NoModel {
    if private {
        NoModel::Private
    } else if cloud {
        NoModel::Cloud
    } else if quiet {
        NoModel::Error
    } else {
        NoModel::Setup
    }
}

/// What's said when there's no model here: plainly, with the download
pub fn no_model_words() -> String {
    format!("No AI model is installed on this computer. Download {} ({:.1} GB) to use the assistant: here, or in Settings → AI & Sidebar → Models.", ollama::DEFAULT_MODEL_LABEL, ollama::DEFAULT_MODEL_GB)
}

/// The event a surface hears when it lands on the setup (its words)
fn setup_event(run: u64) -> AssistEvent {
    AssistEvent::Error { run, message: no_model_words() }
}

/// The log's word for a request: its length only (what was asked stays
/// out of the log, as it stays out of everything once the assistant closes)
fn gist(text: &str) -> String {
    format!("{} chars", text.chars().count())
}


#[derive(Default)]
pub struct Assistant {
    stage: Stage,
    session: i64,
    source: String,
    request: String,
    steps: Vec<Step>,
    answer: String,
    links: Vec<(String, String)>,
    error: String,
    /// the local model's conversation (the system prompt first)
    messages: Vec<Value>,
    /// where this request's turns start in `messages` (Stop goes back to it)
    turn_start: usize,
    /// the cloud model's ({role, text})
    cloud_turns: Vec<Value>,
    /// the questions and answers so far (Continue in sidebar)
    exchanges: Vec<(String, String)>,
    gen: u64,
    budget: turn::Budget,
    queue: VecDeque<Call>,
    /// the tool running: its name, its step, the tool
    current: Option<(String, usize, Tool)>,
    /// a changing tool waiting for your yes: the tool, its call's name, the question, the yes button
    confirm: Option<(Tool, String, String, String)>,
    /// "Send to <model>?"
    consent: String,
    /// a request waiting for consent or for the model's download
    waiting: String,
    backend: &'static str,
    model_name: String,
    /// this run acted on the desktop (EVENTS.md `acted`: the centre moves into the island)
    acted: bool,
    /// the last look's thumbnail (look.rs; "" none)
    image: String,
    /// the app in front when last asked (not Tessera's own windows)
    front: String,
    /// this session began in, or went through, an app marked private
    /// (`ai.privateApps`): nothing goes to the cloud, the clipboard and pages aren't read
    private: bool,
    /// a typed command voice's rules know (voice_intent::parse): run at once, its own words the answer, no model
    direct: bool,
    // setting it up
    info: Info,
    installing: bool,
    pulling: Option<String>,
    progress: f32,
    words: String,
    setup_error: String,
    /// Settings → Models: Ollama installed without a download after it
    install_only: bool,
    /// a download from Settings → Models: it doesn't become the assistant's model
    pull_quiet: bool,
    /// Start, Stop or Delete under way ("starting", "stopping", "deleting")
    managing: String,
    pull_stop: Arc<AtomicBool>,
    cloud_cancel: Arc<AtomicU64>,
    /// the words in the bar as you type, and what the panel offers for them
    draft: String,
    suggest: Vec<suggest::Row>,
    icons: suggest::Icons,
    /// where it shows this session: "centre", or "island" once pinned there (`place_mode`)
    mode: &'static str,
    /// pinned to the island (the centre's Pin to island) until it closes
    pinned: bool,
    /// what's around as it opened (the centre's suggestions: home.rs)
    home: home::Ctx,
    /// the local model's turns: which (the watch's), when it began
    turn: u64,
    turn_at: Option<std::time::Instant>,
    /// the request a local turn belongs to while it runs (0: stop reading it)
    local_cancel: Arc<AtomicU64>,
    // ── The events every surface reads (core assist.rs, EVENTS.md) ──
    /// the run: a number for each request (0: none yet)
    run: u64,
    /// what the run's surface was told last: the steps, the stage, the words
    sent_steps: Vec<(String, &'static str)>,
    sent_stage: Stage,
    sent_answer: String,
    /// the answer read aloud (speak.rs)
    spoken: speak::Spoken,
    // ── The chat (chat-ui, 28 Nov evening: EVENTS.md "Chat UI") ──
    /// the session's earlier turns, published as the state's `chat`
    chat: tessera_core::assistant_ui::ChatLog,
    /// the words heard so far while it listens (`assistant.partial`, voice2's recognizer)
    partial: String,
    /// the demo's screen look thumbnail: (the question it's for, the file)
    demo_image: (String, String),
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![Box::new(Assistant::default())]
}

impl Assistant {
    /// Where this request was asked (assist.rs's sources)
    fn origin(&self) -> Source {
        Source::from_tag(&self.source)
    }

    /// Asked in the sidebar or Search: the island stays as it was (closed);
    /// the answer goes back to that surface as events
    fn quiet(&self) -> bool {
        matches!(self.origin(), Source::Sidebar | Source::Search)
    }

    /// The step running now, as said while it runs ("" none)
    fn status(&self) -> String {
        self.steps.iter().rev().find(|s| s.state == "run").map(|s| assist::running_label(&s.text)).unwrap_or_default()
    }

    /// What changed since the run's surface was last told, as events
    /// (assist.rs): every state change goes through publish, so every
    /// surface hears the same run the same way
    fn events(&mut self, h: &mut Host) {
        if self.run == 0 {
            return;
        }
        let run = self.run;
        let mut out = Vec::new();
        if self.stage != self.sent_stage && self.sent_stage == Stage::Idle && self.stage == Stage::Thinking {
            out.push(AssistEvent::Thinking { run, source: self.origin().tag().into(), voice: self.origin() == Source::Voice, question: self.request.clone() });
        }
        for (i, s) in self.steps.iter().enumerate() {
            if self.sent_steps.get(i).is_some_and(|x| x.0 == s.text && x.1 == s.state) {
                continue;
            }
            let label = if s.state == "run" { assist::running_label(&s.text) } else { s.text.clone() };
            out.push(AssistEvent::Step { run, index: i as u32, icon: s.icon.into(), label, state: s.state.into() });
        }
        self.sent_steps = self.steps.iter().map(|s| (s.text.clone(), s.state)).collect();
        let changed = self.stage != self.sent_stage;
        match self.stage {
            Stage::Thinking if self.answer != self.sent_answer && !self.answer.is_empty() => out.push(AssistEvent::Delta { run, text: self.answer.clone() }),
            Stage::Confirm if changed => {
                let (q, yes) = self.confirm.as_ref().map(|c| (c.2.clone(), c.3.clone())).unwrap_or_default();
                out.push(AssistEvent::Confirm { run, question: q, yes });
            }
            Stage::Consent if changed => {
                let f = cloud_ask::Feature::of_source(&self.source);
                out.push(AssistEvent::CloudAsk { run, model: self.consent.clone(), feature: f.name().into(), never: cloud_ask::prompt(f, &self.consent, "").never });
            }
            // (stopped before any words: said as "Stopped.", not as an answer)
            Stage::Answer if changed && self.answer == "Stopped." => out.push(AssistEvent::Error { run, message: "Stopped.".into() }),
            Stage::Answer if changed => out.push(AssistEvent::Done {
                run,
                text: self.answer.clone(),
                model: self.model_name.clone(),
                backend: self.backend.into(),
                links: self.links.clone(),
                voice: self.origin() == Source::Voice,
                source: self.origin().tag().into(),
            }),
            Stage::Error if changed => out.push(AssistEvent::Error { run, message: self.error.clone() }),
            // (no model here: said plainly, the download offered; never silence)
            Stage::Setup if changed => out.push(setup_event(run)),
            _ => {}
        }
        self.sent_stage = self.stage;
        self.sent_answer = self.answer.clone();
        let part = self.origin().part();
        for e in out {
            if self.origin() == Source::Search {
                // (Search's own card reads these, as it read Ai.quick before)
                let (busy, answer, error) = match &e {
                    AssistEvent::Done { text, .. } => (false, text.clone(), String::new()),
                    AssistEvent::Error { message, .. } => (false, String::new(), message.clone()),
                    AssistEvent::CloudAsk { .. } | AssistEvent::Confirm { .. } => (false, String::new(), String::new()),
                    _ => (true, self.answer.clone(), String::new()),
                };
                h.tell("spotlight", json!({"quick": {"busy": busy, "answer": answer, "error": error}}));
            }
            h.tell(part, json!({"assist": e.to_json()}));
        }
    }

    fn publish(&mut self, h: &mut Host) {
        self.events(h);
        if self.quiet() {
            // (the island stays closed for the sidebar's and Search's requests)
            return h.set_state("assistant", json!({"stage": "", "session": self.session, "source": self.source, "mode": "", "surface": self.origin().tag(), "run": self.run, "turns": thread::snapshot().1.len(), "setup": self.setup_json()}));
        }
        let steps: Vec<Value> = self.steps.iter().map(|s| json!({"icon": s.icon, "text": s.text, "state": s.state})).collect();
        let links: Vec<Value> = self.links.iter().take(4).map(|(t, u)| json!({"title": t, "url": u})).collect();
        let (confirm, yes) = self.confirm.as_ref().map(|c| (c.2.clone(), c.3.clone())).unwrap_or_default();
        // (the words heard are only while it listens)
        if self.stage != Stage::Listening {
            self.partial.clear();
        }
        let mut state = json!({
                "stage": self.stage.word(),
                "session": self.session,
                "source": self.source,
                "request": self.request,
                "steps": steps,
                "answer": self.answer,
                "links": links,
                "long": turn::is_long(&self.answer),
                "error": self.error,
                "confirm": confirm, "yes": yes,
                "consent": self.consent,
                "backend": self.backend,
                "model": self.model_name,
                "followUps": self.exchanges.len(),
                "draft": self.draft,
                "suggest": self.suggest.iter().map(suggest::Row::to_json).collect::<Vec<_>>(),
                "private": self.private,
                // (its Read aloud shows Stop while the answer is read: speak.rs)
                "speaking": self.spoken.speaking,
                "mode": if self.stage == Stage::Idle { "" } else { self.mode },
                // (28 Nov, EVENTS.md: the live line, voice, the run, the one thread's size)
                "status": self.status(),
                "voice": self.origin() == Source::Voice,
                "run": self.run,
                "surface": if self.mode == "centre" { "centre" } else { "island" },
                "turns": thread::snapshot().1.len(),
                "setup": self.setup_json(),
                // (28 Nov: pinned to the island; the centre's home and its model picker)
                "pinned": self.pinned,
                // (28 Nov evening, EVENTS.md: this run acted on the desktop; the last look's thumbnail)
                "acted": self.acted,
                "image": self.image,
                "home": if self.stage == Stage::Typing { home::to_json(&self.home, &thread::snapshot().1) } else { Value::Null },
                "models": if self.stage == Stage::Typing { self.models_json(h) } else { Value::Null },
                "partial": self.partial,
            });
        self.chat_publish(&mut state);
        h.set_state("assistant", state);
        self.speak_stream(h);
    }

    /// The chat (chat-ui): the session's earlier turns into the state (`chat`),
    /// the live one staying in its own fields (core assistant_ui::ChatLog)
    fn chat_publish(&mut self, state: &mut Value) {
        if !self.demo_image.1.is_empty() && self.demo_image.0 == self.request && state["image"].is_null() {
            state["image"] = json!(self.demo_image.1);
        }
        self.chat.observe(state);
        state["chat"] = self.chat.to_json();
    }

    /// The models the picker offers (registry.rs), the chosen one marked
    fn models_json(&self, h: &Host) -> Value {
        let cfg = h.cfg();
        let list = registry::list(cfg, &self.info.models);
        let chosen = registry::chosen(cfg, &list).map(|e| e.key).unwrap_or_default();
        json!(list.iter().take(8).map(|e| json!({"key": e.key, "name": e.name, "local": e.local, "chosen": e.key == chosen})).collect::<Vec<_>>())
    }

    fn setup_json(&self) -> Value {
        json!({
            "hasOllama": self.info.has_binary, "running": self.info.running, "models": self.info.models,
            "installing": self.installing, "pulling": self.pulling.clone().unwrap_or_default(),
            "progress": self.progress, "words": self.words, "error": self.setup_error, "managing": self.managing,
            "defaultModel": ollama::DEFAULT_MODEL, "defaultLabel": ollama::DEFAULT_MODEL_LABEL, "sizeGb": ollama::DEFAULT_MODEL_GB,
        })
    }

    /// A new session: nothing of the last one is kept
    fn fresh(&mut self, source: &str) {
        self.session += 1;
        self.source = source.to_string();
        self.request.clear();
        self.steps.clear();
        self.answer.clear();
        self.links.clear();
        self.error.clear();
        self.messages.clear();
        self.turn_start = 0;
        self.cloud_turns.clear();
        self.exchanges.clear();
        self.queue.clear();
        self.current = None;
        self.confirm = None;
        self.direct = false;
        self.consent.clear();
        self.waiting.clear();
        self.backend = "";
        self.model_name.clear();
        self.private = false;
        self.draft.clear();
        self.suggest.clear();
        self.turn_at = None;
        self.acted = false;
        look::forget(&std::mem::take(&mut self.image));
        self.pinned = false;
        self.home = home::Ctx::default();
    }

    /// A new session's place (the setting as it opens; it stays there until it closes)
    fn place(&mut self, h: &mut Host) {
        self.mode = place_mode(self.pinned);
        // (in the centre it's Spotlight's window: opened here, unless it's
        // Spotlight that's turning into it, Super+Space held)
        if self.mode == "centre" && self.source != "hold" && self.source != "demo-hold" {
            h.ask("panels.show", json!(["spotlight", ""]));
        }
    }

    /// The model loaded and the prompt's start read ahead as the assistant
    /// opens, so the first answer starts at once (once in 4 minutes at most)
    fn warm(&mut self, h: &mut Host) {
        let base = ollama::base(h.cfg());
        if !ollama::is_local(&base) {
            return;
        }
        let now = tessera_core::util::now_ms() as u64;
        if now.saturating_sub(WARM_AT.load(Ordering::Relaxed)) < 240_000 {
            return;
        }
        WARM_AT.store(now, Ordering::Relaxed);
        let pref = ollama::preferred(h.cfg(), feature_of(&self.source));
        let sys = vec![system_message(h.cfg())];
        // (the same tools every turn will send: none when they're off)
        let tools = tools::plan(h.cfg()).0;
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            let Some(model) = local_model(&base, &pref) else { return };
            let t0 = std::time::Instant::now();
            let tools = if takes_tools(&base, &model) { tools } else { json!([]) };
            let r = ollama::warm(&base, &model, &sys, &tools);
            send(Box::new(Inner::Warmed { model, ms: t0.elapsed().as_millis() as u64, r }));
        });
    }

    /// The window in front, noted (Tessera's own, as the island, don't count)
    fn note_front(&mut self, h: &Host) {
        let Some(c) = h.st.shell.get::<tessera_core::services::clients::Windows>().and_then(|w| w.active_client().map(|c| c.class.clone())) else { return };
        if !c.is_empty() && !tessera_core::wm::own_window(&c.to_lowercase()) {
            self.front = c;
        }
    }

    fn open(&mut self, h: &mut Host, source: &str) {
        match self.stage {
            Stage::Idle => {
                self.fresh(source);
                self.place(h);
                self.stage = Stage::Typing;
                eprintln!("tessera-ui: assistant: open source={source} mode={}", self.mode);
                self.read_home(h);
            }
            // (a running request goes on; its card stays)
            Stage::Thinking | Stage::Confirm | Stage::Consent => return,
            _ => self.stage = Stage::Typing,
        }
        self.refresh(h);
        self.warm(h);
        // (the voice loaded too, for a spoken answer: tts.rs)
        h.ask("tts.warm", json!([]));
        self.publish(h);
    }

    /// What's around as it opens (the selection, the clipboard, the app in
    /// front, whether it's private, the hour), read on a thread: the
    /// centre's suggestions (home.rs)
    fn read_home(&mut self, h: &mut Host) {
        let front = self.front.clone();
        let private = tessera_core::services::ai::private::is_private(h.cfg(), &front);
        let app = if front.is_empty() { String::new() } else { tessera_core::util::desktop_name(&front).unwrap_or_else(|| front.clone()) };
        let hour = tessera_core::util::now("%H").trim().parse::<u32>().unwrap_or(12);
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            let (selection, clipboard) = if private { (String::new(), String::new()) } else { (tessera_core::selection::paste_text(true), tessera_core::selection::paste_text(false)) };
            send(Box::new(Inner::Home(home::Ctx { selection, clipboard, app, private, hour })));
        });
    }

    /// Pin to island: the conversation moves from the centre to the island
    /// and stays there, open, until it's closed
    fn pin(&mut self, h: &mut Host) {
        if self.stage == Stage::Idle || self.pinned {
            return;
        }
        self.pinned = true;
        self.mode = place_mode(true);
        eprintln!("tessera-ui: assistant: pinned to the island ({})", self.stage.word());
        self.publish(h);
    }

    fn toggle(&mut self, h: &mut Host, source: &str) {
        if matches!(self.stage, Stage::Idle | Stage::Answer | Stage::Error) {
            self.open(h, source);
        } else {
            self.close(h);
        }
    }

    fn ask(&mut self, h: &mut Host, text: &str, source: &str) {
        let text: String = text.trim().chars().filter(|c| !c.is_control() || *c == '\n').take(MOST).collect();
        if text.is_empty() {
            return;
        }
        // (a new question: whatever was being read stops)
        self.hush(h, "question");
        // (asked by voice: its speech begins now, before the words: speak.rs)
        self.expect_speech(h, source);
        if matches!(self.stage, Stage::Thinking | Stage::Confirm | Stage::Consent) {
            self.stop(h);
        }
        let quiet = matches!(Source::from_tag(source), Source::Sidebar | Source::Search);
        if quiet && (self.stage != Stage::Idle || !self.quiet()) {
            // (asked in the sidebar or Search: the island's card, if it showed, closes)
            if self.stage != Stage::Idle && !self.quiet() {
                self.close(h);
            }
            self.fresh(source);
        } else if !quiet && self.quiet() {
            // (the island asked after the sidebar: its own session)
            self.fresh(source);
            self.stage = Stage::Idle;
        }
        if self.stage == Stage::Idle && !quiet {
            self.fresh(source);
            self.place(h);
        }
        if !source.is_empty() {
            self.source = source.to_string();
        }
        self.request = text.clone();
        self.draft.clear();
        self.suggest.clear();
        self.steps.clear();
        self.answer.clear();
        self.links.clear();
        self.error.clear();
        self.consent.clear();
        self.confirm = None;
        self.direct = false;
        self.queue.clear();
        self.current = None;
        // (marked private: for the rest of this session)
        self.private |= tessera_core::services::ai::private::is_private(h.cfg(), &self.front);
        self.acted = false;
        self.budget = turn::Budget::new(tools::max_steps(h.cfg()));
        self.gen += 1;
        // (a new run: its surface hears it from the start)
        self.run += 1;
        self.sent_steps.clear();
        self.sent_stage = Stage::Idle;
        self.sent_answer.clear();
        self.cloud_cancel.store(0, Ordering::SeqCst);
        // (the conversation: the prompt first, the same all day so Ollama
        // reads it once; then the one thread every surface shares, bounded
        // (thread.rs); the time in a note just before the request)
        let sys = system_message(h.cfg());
        let (_, shared, _) = thread::snapshot();
        self.messages = turn::request_messages(sys, &shared, &text, &tessera_core::util::now("%H:%M"));
        // (where this request's own turns begin: its question)
        self.turn_start = self.messages.len() - 1;
        // (asked by voice: answer short and plain, to be heard: speak.rs's
        // note, said inside the question: as a system message Ollama would
        // have put it at the prompt's start, before the tools, and every
        // voice turn read the whole prompt again)
        if let Some(n) = speak::voice_note(&self.source) {
            let note = n["content"].as_str().unwrap_or("").to_string();
            if let Some(q) = self.messages.last_mut() {
                let with = format!("{}\n\n({note})", q["content"].as_str().unwrap_or(""));
                q["content"] = json!(with);
            }
        }
        self.waiting = text.clone();
        self.stage = Stage::Thinking;
        // (the fast path: what intent.rs understands runs at once, without the
        // model; typed or said: voice's own rules ran first for what was said)
        if tools::tools_on(h.cfg()) && self.fast(h, &text) {
            return;
        }
        // (a cloud model chosen on purpose, in the one picker: asked about, then sent)
        if registry::wants_cloud(h.cfg()) {
            self.publish(h);
            return self.no_local(h);
        }
        self.local(h, true);
        self.publish(h);
    }

    /// The fast path (intent.rs): true when it took the request
    fn fast(&mut self, h: &mut Host, text: &str) -> bool {
        let t = {
            let apps = h.st.shell.get::<tessera_core::services::apps::Apps>().map(|a| a.entries.clone()).unwrap_or_default();
            let has_app = |n: &str| intent::find_app(&apps, n).is_some() || exec::app_entry(h, n).is_some();
            intent::parse(text, &has_app)
        };
        let Some(t) = t else { return false };
        let t = match act::resolve(h, &t) {
            Ok(t) => t,
            // (a browser that isn't here: said at once; an app that isn't: the model's)
            Err(e) if matches!(t, Tool::WebOpen { .. }) => {
                self.direct = true;
                eprintln!("tessera-ui: assistant: ask source={} {} route=direct action=web.open (no such browser)", self.source, gist(text));
                self.finish(h, e);
                return true;
            }
            Err(_) => return false,
        };
        let name = tools::action_name(&t);
        eprintln!("tessera-ui: assistant: ask source={} {} route=direct action={name}", self.source, gist(text));
        self.direct = true;
        match tools::decide(&t, &self.request, self.private) {
            Decision::Run => self.exec(h, t, tools::tool_name(&name)),
            Decision::Ask(q, yes) => {
                self.steps.push(Step { icon: tools::icon(&t), text: tools::chip(&t), state: "ask" });
                self.confirm = Some((t, tools::tool_name(&name), q, yes.to_string()));
                self.stage = Stage::Confirm;
                self.publish(h)
            }
            Decision::Refuse(why) => self.finish(h, why),
        }
        true
    }

    /// The next turn of the local model (a thread)
    ///
    /// Streamed: its words show as they come (`Inner::Partial`). The same
    /// tools go with every turn, the last one too (tools.rs: a list that
    /// changed made Ollama read the whole prompt again). A watch gives it up
    /// after turn::TURN_LIMIT_S with an error row. Each turn is logged: the
    /// route, the model, the request's size, the timings (the prompt's new
    /// tokens: what Ollama read again) and what went wrong.
    fn local(&mut self, h: &mut Host, with_tools: bool) {
        let base = ollama::base(h.cfg());
        let pref = ollama::preferred(h.cfg(), feature_of(&self.source));
        let msgs = self.messages.clone();
        let options = speak::voice_options(&self.source);
        // (none when "Let the assistant use tools" is off: it only chats)
        let tools = tools::plan(h.cfg()).0;
        self.turn += 1;
        self.turn_at = Some(std::time::Instant::now());
        let (gen, turn) = (self.gen, self.turn);
        let bytes = serde_json::to_string(&msgs).map(|s| s.len()).unwrap_or(0) + serde_json::to_string(&tools).map(|s| s.len()).unwrap_or(0);
        eprintln!(
            "tessera-ui: assistant: turn {turn} route=local source={} {} model-pref={} tools=[{}] messages={} request-bytes={bytes}",
            self.source,
            gist(&self.request),
            if pref.is_empty() { "(default)" } else { pref.as_str() },
            if with_tools { format!("all {}", tools::names().len()) } else { "all, for the answer".into() },
            msgs.len(),
        );
        self.local_cancel.store(gen, Ordering::SeqCst);
        let cancel = self.local_cancel.clone();
        let send = h.sender(NAME);
        let s2 = send.clone();
        std::thread::spawn(move || {
            let stop = || cancel.load(Ordering::SeqCst) != gen;
            let mut on = |w: &str| s2(Box::new(Inner::Partial { gen, text: w.to_string() }));
            match local_turn(&base, &pref, &msgs, &tools, &options, &stop, &mut on) {
                Ok((model, r, t)) => send(Box::new(Inner::Reply { gen, turn, model, r: Ok(r), t })),
                Err((Some(e), model)) => send(Box::new(Inner::Reply { gen, turn, model, r: Err(e), t: Timing::default() })),
                Err((None, _)) => send(Box::new(Inner::NoLocal { gen, why: "no local model".into() })),
            }
        });
        // (the watch: never "Thinking…" for ever)
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(turn::TURN_LIMIT_S));
            send(Box::new(Inner::Timeout { gen, turn }));
        });
    }

    /// A turn's watch went off while it still waits: given up, an error row
    fn timeout(&mut self, h: &mut Host, gen: u64, turn: u64) {
        let waiting = self.stage == Stage::Thinking && self.backend != "cloud" && self.current.is_none();
        if !turn::timed_out(waiting, self.gen, self.turn, gen, turn) {
            return;
        }
        let model = if self.model_name.is_empty() { "The model on this computer".to_string() } else { self.model_name.clone() };
        eprintln!("tessera-ui: assistant: turn {turn} timed out after {} s (model {model}); given up", turn::TURN_LIMIT_S);
        // (its thread stops reading, and Ollama stops writing)
        self.gen += 1;
        self.local_cancel.store(0, Ordering::SeqCst);
        self.queue.clear();
        self.answer.clear();
        self.error = turn::too_slow(&model);
        self.stage = Stage::Error;
        self.messages.truncate(self.turn_start);
        self.publish(h);
    }

    /// No model here: the sidebar's, after asking; or setting one up
    fn no_local(&mut self, h: &mut Host) {
        let m = registry::cloud(h.cfg());
        let route = no_model_route(self.private, m.configured(), self.quiet());
        eprintln!("tessera-ui: assistant: no model on this computer; route={route:?}");
        if route == NoModel::Private {
            // (asked from an app marked private: never to the cloud, not even asked)
            self.answer = format!("Nothing was sent: this was asked from an app marked private. {}", no_model_words());
            self.stage = Stage::Answer;
            self.messages.truncate(self.turn_start);
        } else if route == NoModel::Cloud {
            // (the one question: cloud_ask.rs; each feature keeps its own "Don't ask again")
            if !cloud_ask::needs_ask(h.cfg(), cloud_ask::Feature::of_source(&self.source), &m, false) {
                self.send_cloud(h);
            } else {
                self.consent = m.name.clone();
                self.stage = Stage::Consent;
            }
        } else if route == NoModel::Error {
            // (the sidebar and Search show it as an error row: the island offers the setup)
            self.error = format!("{} Or add a cloud model there.", no_model_words());
            self.stage = Stage::Error;
            self.messages.truncate(self.turn_start);
        } else {
            // (the setup: its Download button; the words go with it, so no
            // surface is left waiting in silence)
            self.error = no_model_words();
            self.stage = Stage::Setup;
            self.refresh(h);
        }
        self.publish(h);
    }

    fn consent(&mut self, h: &mut Host, yes: bool, always: bool) {
        if self.stage != Stage::Consent {
            return;
        }
        self.consent.clear();
        if !yes {
            // (nothing sent; the question stays on the card)
            self.answer = cloud_ask::NOT_SENT.into();
            self.stage = Stage::Answer;
            self.messages.truncate(self.turn_start);
            return self.publish(h);
        }
        if always {
            if let Some((k, v)) = cloud_ask::never_write(cloud_ask::Feature::of_source(&self.source)) {
                crate::screen::util::cfg_set(k, v);
            }
        }
        self.send_cloud(h);
        self.publish(h);
    }

    /// The sidebar's model, without tools (Ai.qml's quick answer, with the conversation so far)
    fn send_cloud(&mut self, h: &mut Host) {
        if self.private {
            return;
        }
        let cfg = h.cfg().clone();
        let m = registry::cloud(&cfg);
        eprintln!("tessera-ui: assistant: route=cloud model={} {}", m.name, gist(&self.request));
        self.backend = "cloud";
        self.model_name = m.name.clone();
        self.stage = Stage::Thinking;
        self.steps.push(Step { icon: "sparkle", text: format!("Asking {}", m.name), state: "run" });
        // (the one thread, bounded, then the request: no tools)
        self.cloud_turns = turn::cloud_messages(&thread::snapshot().1, &self.request);
        let turns = self.cloud_turns.clone();
        let gen = self.gen;
        self.cloud_cancel.store(gen, Ordering::SeqCst);
        let cancel = self.cloud_cancel.clone();
        let cached = h.st.shell.get::<Keys>().cloned();
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            let fail = |e: String| send(Box::new(Inner::CloudFailed(gen, e)));
            let cred = models::credential_provider(&m);
            let mut ks = cached.unwrap_or_default();
            if m.auth != "none" && !ks.has(&cred, &m.key) {
                let mut slots: Vec<String> = keys::SLOTS.iter().map(|s| s.to_string()).collect();
                slots.push(m.key.clone());
                ks.merge(Keys::load(&slots));
            }
            if m.auth != "none" && !ks.has(&cred, &m.key) {
                return fail(format!("Add your {} {} in Settings → AI first.", models::provider_name(&m.provider), models::credential_label(&m).to_lowercase()));
            }
            let opts = Opts { system: prompt::system(&cfg["ai"], true), max_tokens: Some(1024), thinking: Some(false), effort: Some("low".into()) };
            let req = match models::build_request(&m, &turns, &opts, &Settings::from(&cfg["ai"]), &ks.get(&cred, &m.key)) {
                Ok(r) => r,
                Err(e) => return fail(e),
            };
            let s = send.clone();
            stream(req, models::protocol(&m).to_string(), gen, cancel, move |e| s(Box::new(Inner::Cloud(e))));
        });
    }

    fn reply(&mut self, h: &mut Host, turn: u64, model: String, r: Result<Reply, String>, t: Timing) {
        self.backend = "local";
        self.model_name = model;
        match &r {
            Ok(rep) => eprintln!(
                "tessera-ui: assistant: turn {turn} done model={} in {} ms (first words {} ms; Ollama: {} new prompt tokens of {} read in {} ms, writing {} ms, loading {} ms) -> {}",
                self.model_name,
                t.ms,
                t.first_ms,
                t.new_tokens,
                t.prompt_tokens,
                t.prompt_ms,
                t.eval_ms,
                t.load_ms,
                if rep.calls.is_empty() { format!("answer {} chars", rep.content.chars().count()) } else { format!("{} tool call(s): {}", rep.calls.len(), rep.calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(",")) },
            ),
            Err(e) => eprintln!("tessera-ui: assistant: turn {turn} failed model={} after {} ms: {e}", self.model_name, self.turn_at.map_or(0, |t| t.elapsed().as_millis())),
        }
        let reply = match r {
            Ok(r) => r,
            Err(e) => {
                self.answer.clear();
                self.error = e;
                self.stage = Stage::Error;
                self.messages.truncate(self.turn_start);
                return self.publish(h);
            }
        };
        match self.budget.next(&reply) {
            turn::Next::Answer(text) => self.finish(h, text),
            turn::Next::Tools(calls) | turn::Next::ToolsThenFinish(calls) => {
                // (words streamed before its tool calls aren't the answer)
                self.answer.clear();
                self.messages.push(turn::assistant_turn(&reply.content, &calls));
                self.queue = calls.into();
                self.run_next(h);
            }
            turn::Next::Finish => {
                self.answer.clear();
                if !reply.content.is_empty() {
                    self.messages.push(turn::assistant_turn(&reply.content, &[]));
                }
                self.messages.push(turn::finish_note(self.budget.limit));
                self.local(h, false);
                self.publish(h);
            }
        }
    }

    /// The next tool call of this turn; none left: the model's next turn
    fn run_next(&mut self, h: &mut Host) {
        while let Some(c) = self.queue.pop_front() {
            let action = match tools::parse(&c.name, &c.args).and_then(|t| act::resolve(h, &t)) {
                Ok(a) => a,
                Err(e) => {
                    self.messages.push(turn::tool_turn(&c.name, &format!("Error: {e}")));
                    continue;
                }
            };
            match tools::decide(&action, &self.request, self.private) {
                Decision::Run => return self.exec(h, action, c.name),
                Decision::Ask(q, yes) => {
                    self.steps.push(Step { icon: tools::icon(&action), text: tools::chip(&action), state: "ask" });
                    self.confirm = Some((action, c.name, q, yes.to_string()));
                    self.stage = Stage::Confirm;
                    return self.publish(h);
                }
                Decision::Refuse(why) => {
                    self.steps.push(Step { icon: tools::icon(&action), text: tools::chip(&action), state: "no" });
                    self.messages.push(turn::tool_turn(&c.name, &why));
                }
            }
        }
        if self.budget.finishing {
            self.messages.push(turn::finish_note(self.budget.limit));
            self.local(h, false);
        } else {
            self.local(h, true);
        }
        self.stage = Stage::Thinking;
        self.publish(h);
    }

    fn exec(&mut self, h: &mut Host, tool: Tool, name: String) {
        self.stage = Stage::Thinking;
        self.steps.push(Step { icon: tools::icon(&tool), text: tools::chip(&tool), state: "run" });
        self.current = Some((name, self.steps.len() - 1, tool.clone()));
        // (it acts on the desktop: the conversation moves into the island,
        // pinned, before it runs; once a run: EVENTS.md `acted`)
        if tools::acts(&tool) && !self.acted {
            self.acted = true;
            let label = assist::running_label(&tools::chip(&tool));
            let e = AssistEvent::Acted { run: self.run, tool: tools::action_name(&tool), label };
            h.tell(self.origin().part(), json!({"assist": e.to_json()}));
        }
        let gen = self.gen;
        let send = h.sender(NAME);
        if let Tool::Look { question, window } = &tool {
            self.publish(h);
            return self.look(h, question.clone(), *window);
        }
        let front = self.front.to_lowercase();
        match act::run(h, &tool, &front, move |got| send(Box::new(Inner::ToolDone { gen, got }))) {
            exec::Out::Now(got) => self.tool_done(h, got),
            exec::Out::Later => self.publish(h),
        }
    }

    /// A look at the screen (look.rs): captured in memory once the centre
    /// has moved out of the way, shown to a vision model here, its words
    /// streamed (the answer itself on the fast path)
    fn look(&mut self, h: &mut Host, question: String, window: bool) {
        let gen = self.gen;
        let cfg = h.cfg().clone();
        let fail = |h: &mut Host, me: &mut Assistant, why: String| me.tool_done(h, exec::Got::fail(why));
        let front = self.front.to_lowercase();
        if tessera_core::services::ai::private::is_private(&cfg, &front) {
            let name = tessera_core::util::desktop_name(&self.front).unwrap_or_else(|| self.front.clone());
            return fail(h, self, format!("I can't look at {name}: it's marked private."));
        }
        if h.state("locked").as_bool().unwrap_or(false) {
            return fail(h, self, "The screen is locked, so I don't look at it.".into());
        }
        let base = ollama::base(&cfg);
        if !ollama::is_local(&base) {
            return fail(h, self, "Looking at the screen needs a model on this computer (Ollama), and it isn't local.".into());
        }
        let chat = ollama::preferred(&cfg, feature_of(&self.source));
        let chosen = cfg["ai"]["visionModel"].as_str().unwrap_or("").to_string();
        let (run, direct) = (self.run, self.direct);
        self.local_cancel.store(gen, Ordering::SeqCst);
        let cancel = self.local_cancel.clone();
        let send = h.sender(NAME);
        eprintln!("tessera-ui: assistant: look window={window} (the capture stays in memory)");
        std::thread::spawn(move || {
            let done = |got: exec::Got| send(Box::new(Inner::ToolDone { gen, got }));
            let pulled = ollama::pulled(&base).unwrap_or_default();
            let chat_model = local_model(&base, &chat).unwrap_or_default();
            // (one model for everything: the chat model looks too when it can see)
            let chat_sees = !chat_model.is_empty() && abilities(&base, &chat_model).1;
            let Some(model) = look::pick(&pulled, &chosen, &chat_model, chat_sees) else {
                return done(exec::Got::fail(format!("There's no model here that can see. Download {} in Settings → AI & Sidebar → Models.", ollama::pretty(look::DEFAULT))));
            };
            // (the centre moves into the island first, out of the picture)
            std::thread::sleep(std::time::Duration::from_millis(600));
            let f = look::front().unwrap_or_default();
            if tessera_core::services::ai::private::is_private(&cfg, &f.class) {
                let name = tessera_core::util::desktop_name(&f.class).unwrap_or(f.class);
                return done(exec::Got::fail(format!("I can't look at {name}: it's marked private.")));
            }
            // (shrunk by grim itself to MAX_SIDE on its longest side: in memory, and a
            // vision model's time grows with the pixels)
            let whole = !window || f.geo.is_empty();
            let (w, hh) = if whole { f.output_size } else { f.window_size };
            let scale = look::scale_for(w, hh, look::max_side());
            let t0 = std::time::Instant::now();
            // (every window in it, before and after: look.rs)
            let corner = if whole { (0.0, 0.0) } else { f.corner };
            let before = on_screen::apps_now(&f.output);
            let jpeg = match look::capture(&look::grim_args((!whole).then_some(f.geo.as_str()), &f.output, scale)) {
                Ok(j) => j,
                Err(e) => return done(exec::Got::fail(e)),
            };
            let apps = on_screen::both(before, on_screen::apps_now(&f.output));
            if let Some(k) = on_screen::kept_here(&cfg, &apps, (corner.0 as f32, corner.1 as f32, w as f32, hh as f32)) {
                return done(exec::Got::fail(look::refusal(k)));
            }
            if let Some(p) = look::thumbnail(&jpeg, run) {
                send(Box::new(Inner::LookImage { gen, path: p }));
            }
            let stop = || cancel.load(Ordering::SeqCst) != gen;
            let s2 = send.clone();
            let mut on = |w: &str| {
                if direct {
                    s2(Box::new(Inner::LookPartial { gen, text: w.to_string() }))
                }
            };
            match look::ask(&base, &model, &question, window, &jpeg, &stop, &mut on) {
                Ok((text, ms)) => {
                    eprintln!("tessera-ui: assistant: look answered by {model} in {ms} ms ({} chars; captured {:.0}x{:.0} at scale {scale:.2}, {} KB, {} ms in all)", text.chars().count(), w * scale, hh * scale, jpeg.len() / 1024, t0.elapsed().as_millis());
                    done(if text.is_empty() { exec::Got::fail("The vision model gave no answer.") } else { exec::Got::ok(text) })
                }
                Err(e) => done(exec::Got::fail(e)),
            }
        });
    }

    fn tool_done(&mut self, h: &mut Host, got: exec::Got) {
        let Some((name, i, tool)) = self.current.take() else { return };
        if let Some(s) = self.steps.get_mut(i) {
            s.state = if got.ok { "done" } else { "fail" };
        }
        for l in got.links {
            if !self.links.iter().any(|x| x.1 == l.1) {
                self.links.push(l);
            }
        }
        if std::mem::take(&mut self.direct) {
            // (a command run at once: its own words are the answer, no model
            // asked; what reads (a look) says what it found)
            let words = if got.ok && !tools::reads(&tool) && !matches!(tool, Tool::Look { .. }) { tools::done_words(&tool) } else { got.text };
            return self.finish(h, words);
        }
        self.messages.push(turn::tool_turn(&name, if got.text.is_empty() { "(nothing)" } else { &got.text }));
        self.run_next(h);
    }

    fn confirm(&mut self, h: &mut Host, yes: bool) {
        if self.stage != Stage::Confirm {
            return;
        }
        let Some((action, name, _, _)) = self.confirm.take() else { return };
        // (the step that asked becomes the one that runs, or the one you said no to)
        if let Some(i) = self.steps.iter().rposition(|s| s.state == "ask") {
            self.steps.remove(i);
        }
        if yes {
            self.exec(h, action, name);
        } else {
            self.steps.push(Step { icon: tools::icon(&action), text: tools::chip(&action), state: "no" });
            if std::mem::take(&mut self.direct) {
                return self.finish(h, "Not done.".into());
            }
            self.messages.push(turn::tool_turn(&name, "The user said no. Don't do it, and don't ask again."));
            self.run_next(h);
        }
    }

    /// The answer
    fn finish(&mut self, h: &mut Host, text: String) {
        let done: Vec<(String, bool)> = self.steps.iter().map(|s| (s.text.clone(), s.state == "done")).collect();
        let text = if text.trim().is_empty() { turn::report(&done, self.budget.limit, self.budget.finishing) } else { turn::tidy(&text) };
        // (a claim with nothing done: "Wi-Fi is now disabled" with no tool
        // called (Ministral 3, 28 Nov). What the fast path understands is
        // done for real; anything else is said honestly)
        let text = match (self.backend == "local" && !self.direct && self.steps.is_empty()).then(|| turn::dishonest(&self.request, &text)).flatten() {
            Some(true) => {
                eprintln!("tessera-ui: assistant: the model claimed an action it didn't call; {}", if tools::tools_on(h.cfg()) { "the fast path tries it" } else { "said it wasn't done" });
                let request = self.request.clone();
                if tools::tools_on(h.cfg()) && self.fast(h, &request) {
                    return;
                }
                turn::NOT_DONE.to_string()
            }
            Some(false) => {
                eprintln!("tessera-ui: assistant: the model made up what only a tool knows; said it didn't check");
                turn::NOT_CHECKED.to_string()
            }
            None => text,
        };
        self.messages.push(turn::assistant_turn(&text, &[]));
        for u in turn::links_in(&text) {
            if !self.links.iter().any(|x| x.1 == u) {
                self.links.push((site(&u), u));
            }
        }
        self.exchanges.push((self.request.clone(), text.clone()));
        eprintln!("tessera-ui: assistant: answered ({} chars, {} step(s)) {} ms after it was asked", text.chars().count(), self.steps.len(), self.turn_at.map_or(0, |t| t.elapsed().as_millis()));
        // (into the one thread, tagged with where it was asked: the sidebar
        // adds its own; nothing from an app marked private)
        if self.origin() != Source::Sidebar && !self.private {
            let steps: Vec<String> = self.steps.iter().filter(|s| s.state == "done").map(|s| s.text.clone()).collect();
            let model = if self.backend == "local" { ollama::pretty(&self.model_name) } else { self.model_name.clone() };
            h.say(thread::append_line(self.origin().tag(), &self.request, &text, &model, &steps));
        }
        self.answer = text;
        self.waiting.clear();
        self.stage = Stage::Answer;
        self.publish(h);
    }

    fn stop(&mut self, h: &mut Host) {
        if !matches!(self.stage, Stage::Thinking | Stage::Confirm | Stage::Consent | Stage::Listening) {
            return;
        }
        self.gen += 1;
        self.cloud_cancel.store(0, Ordering::SeqCst);
        self.local_cancel.store(0, Ordering::SeqCst);
        eprintln!("tessera-ui: assistant: stopped");
        self.queue.clear();
        self.current = None;
        self.confirm = None;
        self.direct = false;
        self.consent.clear();
        for s in &mut self.steps {
            if s.state == "run" || s.state == "ask" {
                s.state = "no";
            }
        }
        // (what it was doing is dropped from the conversation: a follow-up starts clean)
        self.messages.truncate(self.turn_start);
        if self.answer.is_empty() {
            self.answer = "Stopped.".into();
        }
        self.stay_quiet();
        self.stage = Stage::Answer;
        self.publish(h);
    }

    /// Closed: the card's session goes (what was said stays in the one thread)
    fn close(&mut self, h: &mut Host) {
        self.hush(h, "close");
        self.gen += 1;
        self.cloud_cancel.store(0, Ordering::SeqCst);
        self.local_cancel.store(0, Ordering::SeqCst);
        self.fresh("");
        self.stage = Stage::Idle;
        self.publish(h);
    }

    fn sidebar(&mut self, h: &mut Host) {
        let Some((q, a)) = self.exchanges.last().cloned() else { return };
        if self.private {
            // (the sidebar's model may be a cloud one: nothing of a private app's session goes there)
            self.error = "Asked from an app marked private: it stays here.".into();
            return self.publish(h);
        }
        // (already in the sidebar's chat: the one thread; continue there)
        let _ = (q, a);
        h.ask("sidebar.tab", json!([0]));
        h.ask("panels.show", json!(["sidebar", ""]));
        self.close(h);
    }

    // ── The panel's suggestions ─────────────────────────────────────────

    /// The words in the bar changed: what the panel offers for them
    fn draft(&mut self, h: &mut Host, text: &str) {
        if self.stage != Stage::Typing {
            return;
        }
        let text: String = text.chars().filter(|c| !c.is_control()).take(MOST).collect();
        // (from an app marked private: no sidebar row, as nothing goes to the cloud)
        let private = self.private || tessera_core::services::ai::private::is_private(h.cfg(), &self.front);
        let apps = h.st.shell.get::<tessera_core::services::apps::Apps>().map(|a| a.entries.clone()).unwrap_or_default();
        self.suggest = suggest::build(&text, &apps, private, &self.icons);
        self.draft = text;
        self.publish(h);
    }

    /// A row picked: a suggestion is asked as if typed (voice's rules, the
    /// same confirmations); a search opens where it searches, and the
    /// assistant closes
    fn pick(&mut self, h: &mut Host, id: &str, words: &str) {
        if let Some(say) = id.strip_prefix("say:") {
            return self.ask(h, say, "island");
        }
        let q: String = words.trim().chars().filter(|c| !c.is_control()).take(MOST).collect();
        if q.is_empty() {
            return;
        }
        match id {
            "web" => {
                // ("search the web for cats": cats)
                let q = match crate::screen::voice_intent::parse(&q) {
                    Some(Action::WebSearch { query }) if !query.is_empty() => query,
                    _ => q,
                };
                tessera_core::weblink::open_quick(&tessera_core::weblink::search::url(h.cfg(), &q));
            }
            "files" => h.ask("panels.search", json!([q])),
            "store" => {
                h.ask("panels.openAppStore", json!([null]));
                h.tell("appstore", json!({"search": suggest::store_words(&q)}));
            }
            "settings" => {
                h.ask("panels.openSettings", json!([]));
                h.command("search", "settings", None, json!({"query": q}));
            }
            "sidebar" => {
                let private = self.private || tessera_core::services::ai::private::is_private(h.cfg(), &self.front);
                if private {
                    return;
                }
                // (in the sidebar's box, not sent: you send it there)
                h.command("draft", "sidebar", None, json!({"text": q}));
                h.ask("sidebar.tab", json!([0]));
                h.ask("panels.show", json!(["sidebar", ""]));
            }
            _ => return,
        }
        self.close(h);
    }

    // ── Setting it up ───────────────────────────────────────────────────

    fn refresh(&mut self, h: &mut Host) {
        let base = ollama::base(h.cfg());
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            let running = ollama::is_local(&base) && ollama::version(&base).is_some();
            let models = if running { ollama::tags(&base).unwrap_or_default().into_iter().map(|m| m.name).collect() } else { Vec::new() };
            send(Box::new(Inner::Status(Info { has_binary: tessera_core::util::on_path("ollama"), running, models })));
        });
    }

    /// One click: Ollama installed if it isn't (the system's packages, the
    /// password dialog), then the model downloaded
    fn setup(&mut self, h: &mut Host) {
        self.setup_error.clear();
        if !tessera_core::util::on_path("ollama") {
            self.install(h, false);
            return;
        }
        let pref = ollama::preferred(h.cfg(), ollama::Feature::Assistant);
        let name = if pref.is_empty() { ollama::DEFAULT_MODEL.to_string() } else { pref };
        self.pull(h, &name, false);
    }

    /// Ollama from the system's packages (Software Update's install, with its
    /// password dialog: never a script from the web); `only`: nothing
    /// downloaded after it (Settings → Models' Install)
    fn install(&mut self, h: &mut Host, only: bool) {
        self.setup_error.clear();
        if tessera_core::util::on_path("ollama") {
            return self.refresh(h);
        }
        if !self.installing {
            self.installing = true;
            self.install_only = only;
            self.words = "Installing Ollama…".into();
            // (the system host tells `assistant.installDone` when its job ends)
            h.ask("system.update", json!(["--install", "ollama"]));
        }
        self.publish(h);
    }

    /// `quiet`: a download from Settings → Models (it doesn't become the
    /// assistant's model)
    fn pull(&mut self, h: &mut Host, name: &str, quiet: bool) {
        if self.pulling.is_some() || !ollama::name_ok(name) {
            return;
        }
        self.pulling = Some(name.to_string());
        self.pull_quiet = quiet;
        self.progress = 0.0;
        self.words = "Starting the download…".into();
        self.setup_error.clear();
        self.pull_stop = Arc::new(AtomicBool::new(false));
        let stop = self.pull_stop.clone();
        let base = ollama::base(h.cfg());
        let send = h.sender(NAME);
        let name = name.to_string();
        std::thread::spawn(move || {
            let r = ensure_server(&base).and_then(|_| {
                let s2 = send.clone();
                let n2 = name.clone();
                ollama::pull(&base, &name, &|| stop.load(Ordering::Relaxed), &mut |p| s2(Box::new(Inner::Pull { name: n2.clone(), fraction: p.fraction(), words: p.words() })))
            });
            ollama::forget_pulled();
            send(Box::new(Inner::PullDone { name, r }));
        });
        self.publish(h);
    }

    fn pull_done(&mut self, h: &mut Host, name: String, r: Result<(), String>) {
        self.pulling = None;
        match r {
            Ok(()) => {
                self.progress = 1.0;
                self.words = "Ready".into();
                // (the one model setting, `ai.model`: automatic already picks the
                // small default first; a model set up from the island becomes the
                // chosen one only when another local one was chosen and is gone)
                let chosen = registry::chosen_key(h.cfg());
                if !self.pull_quiet && registry::local_name(&chosen).is_some_and(|n| !self.info.models.iter().any(|m| ollama::same_tag(m, n))) {
                    crate::screen::util::cfg_set("ai.model", json!(registry::local_key(&name)));
                }
                self.info.models.push(name);
                self.refresh(h);
                // (what you asked before it was set up, asked now)
                if self.stage == Stage::Setup && !self.waiting.is_empty() {
                    let (w, src) = (std::mem::take(&mut self.waiting), self.source.clone());
                    self.messages.truncate(self.turn_start);
                    return self.ask(h, &w, &src);
                }
            }
            Err(e) => {
                self.progress = 0.0;
                self.words.clear();
                self.setup_error = if e == "Stopped" { String::new() } else { e };
            }
        }
        self.publish(h);
    }

    fn install_done(&mut self, h: &mut Host, ok: bool) {
        if !self.installing {
            return;
        }
        self.installing = false;
        self.words.clear();
        if ok && tessera_core::util::on_path("ollama") {
            self.info.has_binary = true;
            if std::mem::take(&mut self.install_only) {
                // (started, so the models page can list and download)
                return self.manage(h, "starting", None);
            }
            return self.setup(h);
        }
        self.install_only = false;
        self.setup_error = "Ollama wasn't installed.".into();
        self.publish(h);
    }

    /// Settings → Models' Start, Stop and Delete (a thread each), then what
    /// Ollama has read again
    fn manage(&mut self, h: &mut Host, what: &str, model: Option<String>) {
        if !self.managing.is_empty() {
            return;
        }
        if let Some(m) = &model {
            if !ollama::name_ok(m) {
                return;
            }
        }
        self.managing = what.to_string();
        self.setup_error.clear();
        let base = ollama::base(h.cfg());
        let send = h.sender(NAME);
        let what = what.to_string();
        std::thread::spawn(move || {
            let r = match what.as_str() {
                "starting" => ensure_server(&base),
                "stopping" => stop_server(&base),
                _ => ollama::delete(&base, model.as_deref().unwrap_or("")),
            };
            send(Box::new(Inner::Managed(r.err().unwrap_or_default())));
        });
        self.publish(h);
    }


    /// chat-ui's demo stages over the turn shown (true: handled):
    /// `partial [_, words]` listening with the words heard so far,
    /// `speaking` the answer read aloud, `image [_, file]` the screen look's
    /// thumbnail on the turn shown, `level [_, 0..1]` the voice's level
    fn demo_chat(&mut self, h: &mut Host, a: &[String]) -> bool {
        let arg = |i: usize| a.get(i).cloned().unwrap_or_default();
        match arg(0).as_str() {
            "partial" => {
                self.stage = Stage::Listening;
                self.partial = arg(2);
            }
            "speaking" => {
                if self.stage == Stage::Listening || self.stage == Stage::Typing {
                    self.stage = Stage::Answer;
                }
                self.spoken.speaking = true;
            }
            "image" => self.demo_image = (self.request.clone(), arg(2)),
            "level" => {
                let v = arg(2).parse::<f64>().unwrap_or(0.0).clamp(0.0, 1.0);
                h.tell("menubar", json!({"assistantLevel": v}));
                return true;
            }
            // (the centre's composer: words as if typed, a key as if pressed:
            // `demo type _ <words>`, `demo key _ tab|down|enter`; wtype can't in
            // the sandbox, its first key comes as Escape there)
            "type" => {
                h.tell("spotlight", json!({"assistantType": arg(2)}));
                return true;
            }
            "key" => {
                h.tell("spotlight", json!({"assistantKey": arg(2)}));
                return true;
            }
            _ => return false,
        }
        self.publish(h);
        true
    }

    fn act(&mut self, h: &mut Host, f: &str, a: &[String]) {
        let arg = |i: usize| a.get(i).cloned().unwrap_or_default();
        let yes = |i: usize| a.get(i).is_some_and(|s| s == "true" || s == "yes" || s == "1");
        self.note_front(h);
        // (the sidebar's or Search's request runs while the island is asked
        // for: Esc leaves it be; the island opening takes over, stopping it)
        if self.quiet() && self.stage != Stage::Idle {
            match f {
                "escape" => return,
                "toggle" | "open" | "listen" => {
                    self.stop(h);
                    self.fresh("");
                    self.stage = Stage::Idle;
                }
                _ => {}
            }
        }
        match f {
            // New chat (the card's button or menu; the sidebar's pencil does the same):
            // the one thread starts again; nothing else does
            "newChat" => {
                h.command("newChat", "sidebar", None, json!({}));
                self.exchanges.clear();
                look::forget(&std::mem::take(&mut self.image));
                if matches!(self.stage, Stage::Answer | Stage::Error) {
                    self.stage = Stage::Typing;
                    self.request.clear();
                    self.answer.clear();
                    self.steps.clear();
                    self.links.clear();
                    self.error.clear();
                }
                self.publish(h);
            }
            // the centre's header: Pin to island, Open in sidebar; its mic
            "pin" => self.pin(h),
            "toSidebar" => {
                if self.private {
                    self.error = "Asked from an app marked private: it stays here.".into();
                    return self.publish(h);
                }
                for (call, args) in to_sidebar_calls(false) {
                    h.ask(call, args);
                }
                self.close(h);
            }
            "mic" => {
                // (the mic button: voice listens and stops when you do; clicked
                // again, it stops: voice.rs, voice2)
                h.ask("voice.mic", json!([]));
            }
            // a suggestion of the centre's home, and an exchange picked up again
            "starter" => {
                let q = home::prompt(&arg(0), &self.home);
                if !q.is_empty() {
                    self.ask(h, &q, "centre");
                }
            }
            "recall" => {
                let i = arg(0).parse::<usize>().unwrap_or(usize::MAX);
                if let Some((q, a)) = home::recent(&thread::snapshot().1, 2).get(i).cloned() {
                    self.request = q;
                    self.answer = a;
                    self.steps.clear();
                    self.links.clear();
                    self.error.clear();
                    self.stage = Stage::Answer;
                    self.publish(h);
                }
            }
            // the model picker of the centre's bar: the one choice (registry.rs)
            "chooseModel" => {
                let key = arg(0);
                let list = registry::list(h.cfg(), &self.info.models);
                if let Some(e) = list.iter().find(|e| e.key == key) {
                    for (k, v) in registry::choose(&e.key, !e.local) {
                        tessera_core::cfgfile::set_config(k, v);
                    }
                    self.publish(h);
                }
            }
            "toggle" => self.toggle(h, &arg(0)),
            "open" => self.open(h, a.first().map(String::as_str).filter(|s| !s.is_empty()).unwrap_or("keys")),
            "ask" => {
                let src = arg(1);
                self.ask(h, &arg(0), if src.is_empty() { "keys" } else { src.as_str() })
            }
            // voice (voice commands' hold-to-talk and wake word): listening, then the words
            "listen" => {
                if self.stage == Stage::Idle {
                    self.fresh(&arg(0));
                    self.place(h);
                    self.warm(h);
                }
                self.stage = Stage::Listening;
                self.publish(h);
            }
            // Esc anywhere (keybinds.lua's global Escape, non-consuming): it
            // closes, whatever it's doing (a request running is dropped)
            "escape" => {
                if self.stage != Stage::Idle {
                    eprintln!("tessera-ui: assistant: closed with Esc ({})", self.stage.word());
                    self.close(h);
                }
            }
            // `tessera-ui ipc call assistant demo <stage> [request] [answer]`:
            // a request's states without a model (the sandbox's visual checks)
            "demo" => {
                if self.stage == Stage::Idle {
                    self.fresh("demo");
                    self.place(h);
                }
                // (chat-ui's: states over the turn shown, kept as it is)
                if self.demo_chat(h, a) {
                    return;
                }
                self.spoken.speaking = false;
                self.gen += 1;
                self.request = arg(1);
                self.answer.clear();
                self.error.clear();
                self.steps.clear();
                match arg(0).as_str() {
                    "thinking" => self.stage = Stage::Thinking,
                    // (a tool step running: its words, the live status line)
                    "step" => {
                        self.steps.push(Step { icon: "globe", text: arg(2), state: "run" });
                        self.stage = Stage::Thinking;
                    }
                    "streaming" => {
                        self.answer = arg(2);
                        self.stage = Stage::Thinking;
                    }
                    "error" => {
                        self.error = arg(2);
                        self.stage = Stage::Error;
                    }
                    "listening" => self.stage = Stage::Listening,
                    "typing" => self.stage = Stage::Typing,
                    // (an inline Allow: a changing tool's question; Allow runs the weather, harmless)
                    "confirm" => {
                        let chip = if arg(3).is_empty() { "Closing Firefox".to_string() } else { arg(3) };
                        self.steps.push(Step { icon: "app-window", text: chip, state: "ask" });
                        self.confirm = Some((Tool::Act(Action::Weather), "weather".into(), arg(2), "Allow".into()));
                        self.stage = Stage::Confirm;
                    }
                    // (it acts on the desktop: the centre flies into the island)
                    "acted" => {
                        // (as a real acting tool does: the engine marks the run, so the chat moves)
                        self.acted = true;
                        self.steps.push(Step { icon: "app-window", text: if arg(2).is_empty() { "Opening Zen…".into() } else { arg(2) }, state: "run" });
                        self.stage = Stage::Thinking;
                    }
                    _ => {
                        self.answer = arg(2);
                        self.backend = "local";
                        self.model_name = ollama::DEFAULT_MODEL.into();
                        self.stage = Stage::Answer;
                        // (a step done before it: `demo answer <q> <a> <step words> [icon]`)
                        if !arg(3).is_empty() {
                            let icon: &'static str = match arg(4).as_str() {
                                "globe" => "globe",
                                "timer" => "timer",
                                "magnifying-glass" => "magnifying-glass",
                                "cloud-sun" => "cloud-sun",
                                "calendar-blank" => "calendar-blank",
                                "speaker-high" => "speaker-high",
                                "monitor" => "monitor",
                                _ => "app-window",
                            };
                            self.steps.push(Step { icon, text: arg(3), state: "done" });
                        }
                    }
                }
                self.publish(h);
            }
            "heard" => {
                let t = arg(0);
                if t.trim().is_empty() {
                    // (nothing heard: back to what it showed, or closed)
                    if self.exchanges.is_empty() {
                        self.close(h);
                    } else {
                        self.stage = Stage::Answer;
                        self.publish(h);
                    }
                } else {
                    self.ask(h, &t, "voice");
                }
            }
            // the words heard so far while it listens (voice2's streaming recognizer: EVENTS.md "Chat UI")
            "partial" => {
                if self.stage == Stage::Listening {
                    self.partial = arg(0).chars().filter(|c| !c.is_control()).take(MOST).collect();
                    self.publish(h);
                }
            }
            "level" => {
                let v = arg(0).parse::<f64>().unwrap_or(0.0).clamp(0.0, 1.0);
                h.tell("menubar", json!({"assistantLevel": v}));
            }
            "stop" => {
                self.hush(h, "button");
                self.stop(h)
            }
            // (Search closed or its text changed: its own request stops, never the island's)
            "stopFrom" => {
                if self.origin() == Source::from_tag(&arg(0)) {
                    self.stop(h);
                }
            }
            "close" | "notNow" => self.close(h),
            // the card's Read aloud / Stop, and the speech saying what it reads (speak.rs)
            "read" => self.read_aloud(h),
            "spoken" => {
                let on = arg(0) == "assistant";
                if on != self.spoken.speaking {
                    self.spoken.speaking = on;
                    self.publish(h);
                }
            }
            "followUp" => {
                if matches!(self.stage, Stage::Answer | Stage::Error) {
                    self.stage = Stage::Typing;
                    self.publish(h);
                }
            }
            "copy" => {
                if !self.answer.is_empty() {
                    tessera_core::util::pipe_to(&["wl-copy"], self.answer.clone().into_bytes());
                }
            }
            "sidebar" => self.sidebar(h),
            "openLink" => {
                let u = arg(0);
                if web_link(&u) {
                    tessera_core::weblink::open_quick(&u);
                }
            }
            "confirm" => self.confirm(h, yes(0)),
            "consent" => self.consent(h, yes(0), yes(1)),
            "setup" => self.setup(h),
            // (a second argument "quiet": from Settings → Models, not the assistant's model)
            "pull" => self.pull(h, &arg(0), arg(1) == "quiet"),
            "install" => self.install(h, true),
            "serve" => self.manage(h, "starting", None),
            "stopServe" => self.manage(h, "stopping", None),
            "delete" => self.manage(h, "deleting", Some(arg(0))),
            "cancelPull" => self.pull_stop.store(true, Ordering::Relaxed),
            "refresh" => self.refresh(h),
            "useModel" => {
                let n = arg(0);
                // (the one model setting: registry.rs; "" automatic)
                if n.is_empty() || ollama::name_ok(&n) {
                    crate::screen::util::cfg_set("ai.model", json!(if n.is_empty() { String::new() } else { registry::local_key(&n) }));
                }
            }
            "installDone" => self.install_done(h, a.first().map(|s| s == "ok" || s == "true").unwrap_or(true)),
            "draft" => self.draft(h, &arg(0)),
            "pick" => self.pick(h, &arg(0), &arg(1)),
            other => eprintln!("tessera-ui: host: no assistant call {other}"),
        }
    }
}

impl Service for Assistant {
    fn name(&self) -> &'static str {
        NAME
    }
    fn calls(&self) -> &'static [&'static str] {
        &["assistant"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["assistant"]
    }
    fn start(&mut self, h: &mut Host) {
        // (the cloud model's credentials; and what the tools read)
        h.st.shell.want("ai");
        h.st.shell.want("apps");
        h.st.shell.want("audio");
        h.st.shell.want("brightness");
        h.st.shell.want("calendar");
        h.st.shell.want("clients");
        // (the file manager's icon for "Search files")
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            let out = std::process::Command::new("xdg-mime").args(["query", "default", "inode/directory"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
            if let Ok(o) = out {
                let id = String::from_utf8_lossy(&o.stdout).trim().trim_end_matches(".desktop").to_string();
                if !id.is_empty() {
                    send(Box::new(Inner::FileManager(id)));
                }
            }
        });
        self.publish(h);
    }
    /// The model picked in the centre's home is read back from the config a
    /// moment after it's written: its button said the old one until then
    fn config_changed(&mut self, h: &mut Host) {
        if self.stage == Stage::Typing {
            self.publish(h);
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let f = call.strip_prefix("assistant.").unwrap_or("");
        let a: Vec<String> = args.as_array().map(|l| l.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect()).unwrap_or_default();
        self.act(h, f, &a);
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        if func == "status" {
            return Some(json!({"stage": self.stage.word(), "model": self.model_name, "backend": self.backend, "mode": self.mode, "answer": self.answer, "error": self.error}).to_string());
        }
        self.act(h, func, args);
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(inner) = msg.downcast::<Inner>() else { return };
        match *inner {
            Inner::Home(c) => {
                if self.stage != Stage::Idle {
                    self.home = c;
                    self.publish(h);
                }
            }
            Inner::Reply { gen, turn, model, r, t } => {
                if gen == self.gen && self.stage == Stage::Thinking {
                    self.reply(h, turn, model, r, t);
                } else {
                    eprintln!("tessera-ui: assistant: turn {turn} came back after it was stopped or closed ({} ms); dropped", t.ms);
                }
            }
            Inner::Partial { gen, text } => {
                // (the words so far, while no tool runs)
                if gen == self.gen && self.stage == Stage::Thinking && self.current.is_none() && text != self.answer {
                    self.answer = text;
                    self.publish(h);
                }
            }
            Inner::Timeout { gen, turn } => self.timeout(h, gen, turn),
            Inner::Warmed { model, ms, r } => match r {
                Ok(()) => eprintln!("tessera-ui: assistant: warmed {model} in {ms} ms"),
                Err(e) => {
                    WARM_AT.store(0, Ordering::Relaxed);
                    eprintln!("tessera-ui: assistant: warming {model} failed after {ms} ms: {e}");
                }
            },
            Inner::NoLocal { gen, why } => {
                if gen == self.gen && self.stage == Stage::Thinking {
                    if tessera_core::env::is_set("DEBUG") {
                        eprintln!("debug: assistant: {why}");
                    }
                    self.no_local(h);
                }
            }
            Inner::ToolDone { gen, got } => {
                if gen == self.gen {
                    self.tool_done(h, got);
                }
            }
            Inner::LookImage { gen, path } => {
                if gen == self.gen && self.stage != Stage::Idle {
                    look::forget(&std::mem::replace(&mut self.image, path));
                    self.publish(h);
                } else {
                    look::forget(&path);
                }
            }
            Inner::LookPartial { gen, text } => {
                if gen == self.gen && self.stage == Stage::Thinking && text != self.answer {
                    self.answer = text;
                    self.publish(h);
                }
            }
            Inner::Cloud(Event::Update { gen, text, .. }) => {
                if gen == self.gen && self.stage == Stage::Thinking {
                    self.answer = text;
                    self.publish(h);
                }
            }
            Inner::Cloud(Event::Done { gen, status, parser, body }) => {
                if gen != self.gen || self.stage != Stage::Thinking {
                    return;
                }
                if let Some(s) = self.steps.iter_mut().rev().find(|s| s.state == "run") {
                    s.state = if status == 200 { "done" } else { "fail" };
                }
                let m = registry::cloud(h.cfg());
                if status != 200 {
                    self.error = crate::ai::error_text(&m, status, &body);
                    self.answer.clear();
                    self.cloud_turns.pop();
                    self.stage = Stage::Error;
                    return self.publish(h);
                }
                let text = parser.text.clone();
                self.cloud_turns.push(json!({"role": "assistant", "text": text}));
                self.finish(h, text);
            }
            Inner::CloudFailed(gen, e) => {
                if gen == self.gen && self.stage == Stage::Thinking {
                    self.error = e;
                    self.cloud_turns.pop();
                    self.stage = Stage::Error;
                    self.publish(h);
                }
            }
            Inner::Status(i) => {
                self.info = i;
                self.publish(h);
            }
            Inner::Pull { name, fraction, words } => {
                if self.pulling.as_deref() == Some(name.as_str()) {
                    self.progress = fraction;
                    self.words = words;
                    self.publish(h);
                }
            }
            Inner::PullDone { name, r } => self.pull_done(h, name, r),
            Inner::Managed(e) => {
                self.managing.clear();
                self.setup_error = e;
                self.refresh(h);
                self.publish(h);
            }
            Inner::FileManager(id) => {
                let icon = h.st.shell.get::<tessera_core::services::apps::Apps>().and_then(|a| a.entries.iter().find(|e| e.id == id).map(|e| e.icon.clone()));
                if let Some(i) = icon.filter(|i| !i.is_empty()) {
                    self.icons.files = i;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {

    /// Every call the assistant panel's buttons send has its handler here
    /// (29 Nov, "none of the buttons works": core assistant_ui HOST_CALLS)
    #[test]
    fn the_panels_calls_have_handlers() {
        let src = include_str!("mod.rs");
        for c in tessera_core::assistant_ui::HOST_CALLS {
            let arm = [format!("\"{c}\" =>"), format!("\"{c}\" |"), format!("| \"{c}\" =>")];
            assert!(arm.iter().any(|a| src.contains(a.as_str())), "no handler for assistant.{c}");
        }
    }
    use super::*;

    #[test]
    fn the_model_chosen_then_the_default_then_any() {
        let l = vec!["llama3.2:latest".to_string(), "qwen2.5:3b".to_string()];
        assert_eq!(choose(&l, "llama3.2"), Some("llama3.2:latest".into()));
        assert_eq!(choose(&l, "mistral"), Some("qwen2.5:3b".into()));
        assert_eq!(choose(&l, ""), Some("qwen2.5:3b".into()));
        assert_eq!(choose(&l[..1], ""), Some("llama3.2:latest".into()));
        assert_eq!(choose(&[], "x"), None);
    }

    #[test]
    fn voice_has_its_own_model_and_question() {
        assert_eq!(feature_of("voice"), ollama::Feature::Voice);
        assert_eq!(feature_of("keys"), ollama::Feature::Assistant);
        assert_eq!(cloud_ask::Feature::of_source("voice").no_ask_key(), Some("voice.cloudNoAsk"));
        assert_eq!(cloud_ask::Feature::of_source("island").no_ask_key(), Some("assistant.cloudNoAsk"));
        // (Stop asks only this user's ollama processes to end)
        assert_eq!(uid_of("Name:\tollama\nUid:\t1000\t1000\t1000\t1000\n"), Some(1000));
        assert_eq!(uid_of(""), None);
        // (names are checked before Ollama is asked: ollama.rs)
        assert!(!ollama::name_ok("-rf"));
    }

    #[test]
    fn where_it_shows_and_what_the_log_keeps() {
        // always the centre; the island once pinned there
        assert_eq!(place_mode(false), "centre");
        assert_eq!(place_mode(true), "island");
        // Open in sidebar: the sidebar on the one thread; nothing for a private app's session
        let c = to_sidebar_calls(false);
        assert_eq!(c[0], ("sidebar.tab", json!([0])));
        assert_eq!(c[1], ("panels.show", json!(["sidebar", ""])));
        assert!(to_sidebar_calls(true).is_empty());
        // (the log says how long a request was, never what it said)
        assert_eq!(gist("Hello."), "6 chars");
    }

    #[test]
    fn every_request_starts_the_same_so_ollama_reads_it_once() {
        // (28 Nov: 233-423 "new prompt tokens" a turn, 3-8 s, because the
        // tools offered changed with the words, and small talk had none; now
        // every request of every surface starts with the same system prompt
        // and the same tools, and the warm-up reads exactly that start)
        use tessera_core::services::ai::thread::Turn;
        let cfg = json!({"today": {"name": "Monish Kumar"}});
        let sys = system_message(&cfg);
        assert!(sys["content"].as_str().unwrap().contains("You're talking with Monish."));
        let hello = ollama::stream_body("qwen3:4b-instruct", &turn::request_messages(sys.clone(), &[], "Hello.", "03:30"), tools::schema());
        let shared = vec![Turn::new("user", "Open YouTube on Zen browser.", "centre"), Turn::new("assistant", "Opened YouTube in Zen.", "centre")];
        let weather = ollama::stream_body("qwen3:4b-instruct", &turn::request_messages(sys.clone(), &shared, "What's the weather like?", "03:31"), tools::schema());
        assert_eq!(hello["tools"], weather["tools"], "the same tools, small talk too");
        assert_eq!(hello["messages"][0], weather["messages"][0], "the same system prompt");
        assert_eq!(hello["options"], weather["options"], "the same options: another num_ctx reloads the model");
        assert_eq!(hello["think"], json!(false));
        // (a sidebar question already in the thread isn't sent twice)
        let mut t = shared.clone();
        t.push(Turn::new("user", "Hello.", "sidebar"));
        let m = turn::request_messages(sys.clone(), &t, "Hello.", "03:30");
        assert_eq!(m.iter().filter(|x| x["content"] == "Hello.").count(), 1);
        // (and its runs stay out of the island: the events go to the sidebar)
        assert_eq!(Source::from_tag("sidebar").part(), "sidebar");
        assert_eq!(Source::from_tag("search").part(), "spotlight");
        assert_eq!(cloud_ask::Feature::of_source("sidebar"), cloud_ask::Feature::Sidebar);
        assert_eq!(user_name(&json!({"today": {"name": "  "}})).contains(' '), false);
    }

    #[test]
    fn no_model_here_is_said_plainly_with_the_download() {
        // (every way without a model ends in words, never silence)
        assert_eq!(no_model_route(true, true, false), NoModel::Private);
        assert_eq!(no_model_route(false, true, true), NoModel::Cloud);
        assert_eq!(no_model_route(false, false, true), NoModel::Error);
        assert_eq!(no_model_route(false, false, false), NoModel::Setup);
        let w = no_model_words();
        assert!(w.starts_with("No AI model is installed on this computer."), "{w}");
        assert!(w.contains("Download") && w.contains(ollama::DEFAULT_MODEL_LABEL), "{w}");
        // (the setup is told to the surface as words too)
        match setup_event(7) {
            AssistEvent::Error { run, message } => assert_eq!((run, message), (7, w)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stages_as_the_card_reads_them() {
        assert_eq!(Stage::Idle.word(), "");
        assert_eq!(Stage::Thinking.word(), "thinking");
        // (the light's phases read the same words)
        use tessera_core::edgefx::assist::Phase;
        assert_eq!(Phase::from_stage(Stage::Listening.word()), Phase::Listening);
        assert_eq!(Phase::from_stage(Stage::Confirm.word()), Phase::Thinking);
        assert_eq!(Phase::from_stage(Stage::Answer.word()), Phase::Done);
        assert_eq!(Phase::from_stage(Stage::Typing.word()), Phase::Off);
    }
}
