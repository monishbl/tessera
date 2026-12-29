//! Text actions (Panels' "textActions", Super+Alt+G): select text anywhere,
//! press the key, and a small popover near the pointer offers what fits the
//! selection (pick.rs):
//!   Open link      when the text is a web address
//!   Search Google  the chosen engine, where links from Tessera open (the
//!                  quick-look browser by default): Super+Shift+G's own path
//!                  (tessera_core::selection)
//!   Define         Spotlight's dictionary (tessera_spotlight::providers)
//!   Translate      into your language (Settings' textActions.translateTo,
//!                  else the system's)
//!   Summarise, Rewrite (shorter, friendlier, fix grammar)
//!                  AI, local first, cloud fallback, asking before anything
//!                  goes to a cloud model (route.rs)
//!   Copy as plain text
//! A result shows in the popover with Copy, and Replace when the selection
//! is in an editable field (text-source.py asks the app's accessibility
//! tree; when that can't be known, only Copy). Replace types the result
//! back with wtype, over the selection.
//!
//! The selection is read with `wl-paste --primary`, else the clipboard. A
//! private app's text (ai.privateApps, password managers) never leaves the
//! computer: no Search or Define there, AI only on a local model.
//!
//! Keyboard first (nav.rs): arrows, Enter, Esc. Standalone only (the QML
//! shell has no twin): Panels opens it as it does the emoji picker.

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

#[allow(unused_imports)]
use tessera_core::*;

pub mod nav;
pub mod pick;
pub mod route;

use nav::{Do, Key, Nav, Screen};
use pick::{Action, Context, Rewrite};
use route::{Engine, Facts, Route};
use serde_json::{json, Value};
use slint::{ComponentHandle, SharedString};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::Any;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tessera_core::services::ai::models::{self, Model, Opts, Settings};
use tessera_core::services::ai::{keys::Keys, stream, Event};
use tessera_core::services::hypr::{self, Glass};
use tessera_core::shell::{Command, Part};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};

const NAME: &str = "textactions";
pub const NS: &str = "tessera:textActions";
const PANEL_W: f64 = 320.0;
/// The tallest it gets (a long result scrolls inside): where it opens is
/// worked out for this, so it never grows off the screen
const PANEL_MAX_H: f64 = 440.0;
/// The key, for the words that name it
pub fn shortcut() -> String {
    tessera_core::mainkey::said("SUPER ALT G")
}

/// Can a result be put back where the selection is?
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Editable {
    Yes,
    No,
    #[default]
    Unknown,
}

/// text-source.py's answer
pub fn editable_of(out: &str) -> Editable {
    match out.trim() {
        "editable" => Editable::Yes,
        "readonly" => Editable::No,
        _ => Editable::Unknown,
    }
}

/// What was there as it opened (read off the UI thread)
#[derive(Clone, Debug, Default)]
pub struct Source {
    pub text: String,
    /// the pointer (global layout coordinates)
    pub pointer: Option<(f64, f64)>,
    /// the focused window: its address and class
    pub window: String,
    pub class: String,
    pub editable: Editable,
    /// the models Ollama has (None: not running)
    pub pulled: Option<Vec<String>>,
    /// translate-shell is installed
    pub has_trans: bool,
}

/// What a result is of
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Define(String),
    Translate,
    Summarise,
    Rewrite(Rewrite),
}

impl Job {
    pub fn title(&self, language: &str) -> String {
        match self {
            Job::Define(w) => w.clone(),
            Job::Translate => language.to_string(),
            Job::Summarise => "Summary".into(),
            Job::Rewrite(r) => r.title().into(),
        }
    }

    pub fn instruction(&self, language: &str) -> String {
        match self {
            Job::Define(_) => String::new(),
            Job::Translate => format!("Translate the text into {language}. Keep its meaning, tone and formatting. Reply with the translation only."),
            Job::Summarise => "Summarise the text in a few short sentences, in its own language. Reply with the summary only.".into(),
            Job::Rewrite(r) => r.instruction().into(),
        }
    }

    /// Its result can replace the selection (a definition can't)
    pub fn replaces(&self) -> bool {
        !matches!(self, Job::Define(_))
    }
}

/// The panel's left and its top (or bottom, `above`) on a screen (origin
/// ox, oy; size sw, sh): below and right of the pointer, flipped where
/// there's no room; centred when the pointer isn't on this screen
pub fn place(screen: (f64, f64, f64, f64), pointer: Option<(f64, f64)>, w: f64, h: f64) -> (f64, f64, bool) {
    let (ox, oy, sw, sh) = screen;
    let (gap, edge) = (12.0, 8.0);
    let on = pointer.filter(|(px, py)| *px >= ox && *px < ox + sw && *py >= oy && *py < oy + sh);
    let Some((px, py)) = on else {
        return (((sw - w) / 2.0).round(), ((sh - h) / 2.0).max(edge).round(), false);
    };
    let (lx, ly) = (px - ox, py - oy);
    let mut x = lx + gap;
    if x + w > sw - edge {
        x = lx - w - gap;
    }
    let x = x.min(sw - w - edge).max(edge).round();
    if ly + gap + h <= sh - edge {
        (x, (ly + gap).round(), false)
    } else if ly - gap - h >= edge {
        (x, (ly - gap).round(), true)
    } else {
        // (no room either way: as low as it fits)
        (x, (sh - edge - h).max(edge).round(), false)
    }
}

/// Where along the panel (its left at `x`) the pointer is, for it to grow out
/// of: the near corner; its middle when it opened in the screen's
pub fn origin_x(screen: (f64, f64, f64, f64), pointer: Option<(f64, f64)>, x: f64, w: f64) -> f64 {
    let (ox, oy, sw, sh) = screen;
    pointer.filter(|(px, py)| *px >= ox && *px < ox + sw && *py >= oy && *py < oy + sh).map_or(w / 2.0, |(px, _)| (px - ox - x).clamp(0.0, w))
}

/// An HTTP failure in words: what happened and how to fix it
pub fn error_text(m: &Model, status: u16, body: &str) -> String {
    let j: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = j["error"]["message"].as_str().or_else(|| j[0]["error"]["message"].as_str()).or_else(|| j["error"].as_str()).unwrap_or("");
    let p = models::provider_name(&m.provider);
    match status {
        0 if m.provider == "ollama" => "Couldn't reach Ollama. Check that it's running, then try again.".into(),
        0 => format!("Couldn't reach {p}. Check your internet connection, then try again."),
        200 => "The model sent nothing back. Try again.".into(),
        401 | 403 => format!("Your {p} credential was rejected. Check it in Settings → AI."),
        402 => format!("There's a billing problem on your {p} account."),
        404 => format!("The model “{}” isn't available. Check it in Settings → AI.", m.id),
        429 => format!("Rate limited by {p}. Wait a moment and try again."),
        s if s >= 500 => format!("{p} is having trouble right now. Try again in a moment."),
        _ if !msg.is_empty() => msg.to_string(),
        s => format!("Request failed ({s})."),
    }
}

/// A definition as the result's text
pub fn definition_text(d: &tessera_core::rank::Definition) -> String {
    let mut out = String::new();
    if !d.phonetic.is_empty() {
        out += &d.phonetic;
        out += "\n";
    }
    if !d.part.is_empty() {
        let mut c = d.part.chars();
        out += &c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
        out += ". ";
    }
    out += &d.text;
    out
}

/// The system's language (LC_ALL, LC_MESSAGES, LANG)
fn env_lang() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty()).unwrap_or_default()
}

/// The chosen model (`ai.model`), else the first set up (the sidebar's)
fn chosen(list: &[Model], cfg: &Value) -> Option<Model> {
    let want = cfg["ai"]["model"].as_str().unwrap_or("");
    list.iter().find(|m| m.key == want).or(list.first()).cloned()
}

/// Read what's there: the selection, the pointer, the focused window and
/// whether its text is editable, which models Ollama has. Blocking: on a thread
fn gather(cfg: &Value) -> Source {
    let ollama = tessera_core::services::ai::ollama::base(cfg);
    std::thread::scope(|s| {
        let pulled = s.spawn(|| tessera_core::services::ai::ollama::pulled(&ollama));
        let text = tessera_core::selection::read();
        let json = |cmd: &str| hypr::request(cmd).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        let cur = json("j/cursorpos");
        let pointer = cur["x"].as_f64().zip(cur["y"].as_f64());
        let active = json("j/activewindow");
        let window = active["address"].as_str().unwrap_or("").to_string();
        let class = active["class"].as_str().unwrap_or("").to_string();
        let pid = active["pid"].as_i64().unwrap_or(0);
        let editable = match tessera_core::services::apps::shell_file("shell/assets/scripts/text-source.py") {
            Some(script) if pid > 0 => std::process::Command::new("timeout")
                .arg("2")
                .arg("python3")
                .arg(script)
                .arg(pid.to_string())
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .map(|o| editable_of(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or_default(),
            _ => Editable::Unknown,
        };
        let has_trans = tessera_core::util::on_path("trans");
        let pulled = pulled.join().unwrap_or(None);
        Source { text, pointer, window, class, editable, pulled, has_trans }
    })
}

/// Its own messages (Msg::Part("textactions", …))
enum M {
    Ready(u64, Source),
    Key(String, bool),
    Hovered(i32),
    Activate(i32),
    Press(i32),
    ToggleDontAsk,
    Back,
    Ai(Event),
    /// a request that never started (no credential, a bad record)
    Failed(u64, String),
    /// Define's or translate-shell's answer
    Done(u64, Result<String, String>),
    Dismissed,
    Closed,
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::TextActions,
    glass_sent: String,
    /// the actions and the buttons, in place (rows.rs): remade at every
    /// hover, a press just after the pointer came was lost
    rows: tessera_core::rows::Rows<ui::TaRow>,
    buttons: tessera_core::rows::Rows<SharedString>,
    /// the screen's origin and size (logical)
    screen: (f64, f64, f64, f64),
}

#[derive(Default)]
pub struct TextActions {
    win: Option<Win>,
    open: bool,
    opening: u64,
    src: Source,
    /// the selection, clipped (pick::clip)
    text: String,
    cx: Context,
    lang_code: String,
    actions: Vec<Action>,
    nav: Nav,
    /// the result: what it's of, the answer (or why there's none)
    job: Option<Job>,
    answer: String,
    failed: bool,
    busy: bool,
    note: String,
    /// the ask's: what waits for Send, and its switch
    pending: Option<(Job, Engine)>,
    dont_ask: bool,
    /// the buttons shown (their words: what a press does)
    buttons: Vec<&'static str>,
    /// the model a request went to (its errors' words)
    model: Option<Model>,
    /// the result read aloud (host tts.rs): 0 no, 1 asked, 2 reading
    reading: u8,
    gen: u64,
    cancel: Arc<AtomicU64>,
}

impl TextActions {
    fn send(st: &State) -> impl Fn(Box<dyn Any + Send>) + Clone + 'static {
        st.shell.sender(NAME)
    }

    /// The window on this output (made the first time, kept while closed)
    fn window(&mut self, st: &mut State, output: &str) -> bool {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.win.take().unwrap();
            Glass::clear_now(&w.output, NS);
            w.surface.hide();
            st.drop_surface(&w.surface);
        }
        let Some(wl_output) = st.output_named(output) else { return false };
        let info = st.outputs.info(&wl_output);
        let (ox, oy) = info.as_ref().and_then(|i| i.logical_position).unwrap_or((0, 0));
        let (sw, sh) = info.as_ref().and_then(|i| i.logical_size).unwrap_or((1920, 1080));
        if let Some(w) = &mut self.win {
            w.screen = (ox as f64, oy as f64, sw as f64, sh as f64);
            return true;
        }
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((&wl_output, output)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        let ui = ui::TextActions::new().expect("TextActions");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
        let to = Self::send(st);
        {
            let to = to.clone();
            ui.on_key(move |text, shift| {
                let ok = Key::of(&text).is_some();
                if ok {
                    to(Box::new(M::Key(text.to_string(), shift)));
                }
                ok
            });
        }
        macro_rules! on {
            ($set:ident, |$($a:ident),*| $m:expr) => {{
                let to = to.clone();
                ui.$set(move |$($a),*| to(Box::new($m)));
            }};
        }
        on!(on_hovered, |i| M::Hovered(i));
        on!(on_activate, |i| M::Activate(i));
        on!(on_press, |i| M::Press(i));
        on!(on_toggle_dont_ask, | | M::ToggleDontAsk);
        on!(on_back, | | M::Back);
        on!(on_dismissed, | | M::Dismissed);
        on!(on_closed, | | M::Closed);
        let (rows, buttons) = (tessera_core::rows::Rows::new(), tessera_core::rows::Rows::new());
        ui.set_rows(rows.model());
        ui.set_buttons(buttons.model());
        ui.show().expect("show text actions");
        self.win = Some(Win { output: output.into(), surface, ui, rows, buttons, glass_sent: String::new(), screen: (ox as f64, oy as f64, sw as f64, sh as f64) });
        true
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        let output = screen.filter(|s| !s.is_empty()).or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        if !self.window(st, &output) {
            return;
        }
        // (the AI credentials, read once: a cloud model's key)
        st.shell.want("ai");
        self.stop();
        self.open = true;
        self.opening += 1;
        self.job = None;
        self.pending = None;
        self.answer.clear();
        let (to, n, cfg) = (Self::send(st), self.opening, st.shell.cfg.clone());
        std::thread::spawn(move || to(Box::new(M::Ready(n, gather(&cfg)))));
    }

    /// What was there is read: the actions, near the pointer
    fn ready(&mut self, st: &mut State, n: u64, src: Source) {
        if !self.open || n != self.opening {
            return;
        }
        let text = pick::clip(&src.text);
        if text.is_empty() {
            tessera_core::util::notify("Tessera", "edit-select-all", "low", "Nothing selected", &format!("Select some text, then press {}.", shortcut()));
            return self.close(true);
        }
        let cfg = &st.shell.cfg;
        let (code, language) = pick::target_language(cfg["textActions"]["translateTo"].as_str().unwrap_or(""), &env_lang());
        let engine = tessera_core::weblink::search::name(tessera_core::weblink::search::engine(cfg)).to_string();
        self.cx = Context { private: tessera_core::services::ai::private::is_private(cfg, &src.class), engine, language };
        self.lang_code = code;
        self.actions = pick::actions(&text, &self.cx);
        self.dont_ask = false;
        self.text = text;
        self.src = src;
        self.show_list(false);
        let Some(w) = &self.win else { return };
        let (x, y, above) = place(w.screen, self.src.pointer, PANEL_W, PANEL_MAX_H);
        w.ui.set_panel_x(x as f32);
        w.ui.set_anchor_y(y as f32);
        w.ui.set_above(above);
        w.ui.set_origin_x(origin_x(w.screen, self.src.pointer, x, PANEL_W) as f32);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        st.set_input_region(&w.surface, None);
        w.surface.show(0, 0);
        w.ui.set_shown(true);
        w.ui.invoke_focus_keys();
    }

    fn show_list(&mut self, sub: bool) {
        self.stop();
        if self.reading > 0 {
            self.reading = 0;
            shell::ask("tts.stop", json!(["close"]));
        }
        self.job = None;
        self.pending = None;
        self.buttons.clear();
        let n = if sub { Rewrite::ALL.len() } else { self.actions.len() };
        self.nav.show_list(n, sub);
        self.push();
    }

    /// Everything into the window
    fn push(&self) {
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        ui.set_preview(pick::preview(&self.text).into());
        ui.set_sub(self.nav.sub);
        ui.set_screen(match self.nav.screen {
            Screen::List => 0,
            Screen::Ask => 1,
            Screen::Result => 2,
        });
        let rows: Vec<ui::TaRow> = if self.nav.sub {
            Rewrite::ALL.iter().map(|r| ui::TaRow { text: r.label().into(), more: false }).collect()
        } else {
            self.actions.iter().map(|a| ui::TaRow { text: pick::label(*a, &self.cx).into(), more: *a == Action::Rewrite }).collect()
        };
        w.rows.set(rows);
        ui.set_hot(self.nav.hot as i32);
        match self.nav.screen {
            Screen::List => {}
            Screen::Ask => {
                let (title, line) = self.pending.as_ref().map(|(_, e)| route::ask_words(e)).unwrap_or_default();
                ui.set_heading(title.into());
                ui.set_body(line.into());
                ui.set_note("".into());
                ui.set_busy(false);
                ui.set_error(false);
            }
            Screen::Result => {
                ui.set_heading(self.job.as_ref().map(|j| j.title(&self.cx.language)).unwrap_or_default().into());
                ui.set_body(self.answer.as_str().into());
                ui.set_note(self.note.as_str().into());
                ui.set_busy(self.busy);
                ui.set_error(self.failed);
            }
        }
        ui.set_dont_ask(self.dont_ask);
        let b: Vec<SharedString> = self.buttons.iter().map(|b| SharedString::from(*b)).collect();
        w.buttons.set(b);
        ui.set_button(self.nav.button as i32);
    }

    /// A result's buttons: none while it works, Back after a failure, Copy
    /// (and Replace, where the selection can be typed over) after an answer
    fn result_buttons(&self) -> Vec<&'static str> {
        if self.busy {
            Vec::new()
        } else if self.failed {
            vec!["Back"]
        } else {
            let mut v = vec!["Copy"];
            if self.src.editable == Editable::Yes && self.job.as_ref().is_some_and(Job::replaces) {
                v.push("Replace");
            }
            // (read aloud: Stop while it reads)
            v.push(if self.reading > 0 { "Stop" } else { "Read aloud" });
            v
        }
    }

    /// Read aloud / Stop (host tts.rs: a translation in its language's voice)
    fn read_aloud(&mut self) {
        if self.reading > 0 {
            shell::ask("tts.stop", json!(["button"]));
            self.reading = 0;
        } else {
            let lang = if matches!(self.job, Some(Job::Translate)) { self.lang_code.clone() } else { String::new() };
            shell::ask("tts.toggle", json!(["textactions", self.answer, "textactions", lang]));
            self.reading = 1;
        }
        self.settle_buttons();
        self.push();
    }

    fn settle_buttons(&mut self) {
        self.buttons = self.result_buttons();
        self.nav.set_buttons(self.buttons.len());
    }

    fn activate(&mut self, st: &mut State, i: usize, by_right: bool) {
        if self.nav.sub {
            if by_right {
                return;
            }
            if let Some(r) = Rewrite::ALL.get(i) {
                self.run(st, Job::Rewrite(*r));
            }
            return;
        }
        let Some(&a) = self.actions.get(i) else { return };
        if by_right && a != Action::Rewrite {
            return;
        }
        let text = self.text.clone();
        match a {
            Action::OpenLink => {
                if let Some(u) = pick::as_link(&text) {
                    tessera_core::weblink::open(&u);
                }
                self.close(true);
            }
            Action::Search => {
                let cfg = st.shell.cfg.clone();
                self.close(true);
                std::thread::spawn(move || {
                    tessera_core::selection::search(&cfg, &text);
                });
            }
            Action::Define => {
                let word = pick::word_to_define(&text).unwrap_or(text);
                self.define(st, word);
            }
            Action::Translate => self.run(st, Job::Translate),
            Action::Summarise => self.run(st, Job::Summarise),
            Action::Rewrite => self.show_list(true),
            Action::CopyPlain => {
                copy(pick::plain_text(&self.src.text));
                self.close(true);
            }
        }
    }

    /// A result screen, working
    fn begin(&mut self, job: Job, note: String) -> u64 {
        self.stop();
        self.job = Some(job);
        self.pending = None;
        self.answer.clear();
        self.failed = false;
        self.busy = true;
        self.note = note;
        self.gen += 1;
        self.cancel = Arc::new(AtomicU64::new(self.gen));
        self.nav.show(Screen::Result, 0);
        self.settle_buttons();
        self.push();
        self.gen
    }

    fn fail(&mut self, job: Job, why: String) {
        self.begin(job, String::new());
        self.finish(Err(why));
    }

    fn finish(&mut self, r: Result<String, String>) {
        self.busy = false;
        match r {
            Ok(t) => {
                // (into the one thread, tagged "text actions": never a private app's text)
                if !self.cx.private && !t.trim().is_empty() {
                    if let Some(job) = self.job.as_ref().filter(|j| !matches!(j, Job::Define(_))) {
                        let excerpt: String = self.text.chars().take(200).collect();
                        let more = if self.text.chars().count() > 200 { "…" } else { "" };
                        let what = if *job == Job::Translate { format!("Translate into {}", self.cx.language) } else { job.title(&self.cx.language) };
                        let q = format!("{what}: “{excerpt}{more}”");
                        let model = self.model.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| "Google Translate".into());
                        tessera_core::shell::ask("ai.append", json!(["textactions", q, t, model]));
                    }
                }
                self.answer = t;
                self.failed = false;
            }
            Err(e) => {
                self.answer = e;
                self.failed = true;
            }
        }
        self.settle_buttons();
        self.push();
    }

    fn define(&mut self, st: &State, word: String) {
        let gen = self.begin(Job::Define(word.clone()), "Dictionary".into());
        let to = Self::send(st);
        std::thread::spawn(move || {
            let d = tessera_spotlight::providers::define(&word);
            let r = if d.missing { Err(format!("No definition found for “{word}”.")) } else { Ok(definition_text(&d)) };
            to(Box::new(M::Done(gen, r)));
        });
    }

    /// An AI action (or Translate): where it goes, asked first when that's off the computer
    fn run(&mut self, st: &mut State, job: Job) {
        let cfg = &st.shell.cfg;
        let list = models::read(&cfg["ai"]["models"]);
        let sel = chosen(&list, cfg);
        use tessera_core::services::ai::ollama;
        let wanted = ollama::preferred(cfg, ollama::Feature::TextActions);
        let url = ollama::base(cfg);
        let facts = Facts {
            chosen: sel.as_ref(),
            models: &list,
            pulled: self.src.pulled.as_deref(),
            wanted: &wanted,
            ollama_url: &url,
            private: self.cx.private,
            translate: job == Job::Translate,
            has_trans: self.src.has_trans,
        };
        let r = route::decide(&facts);
        let ask = route::needs_ask(&cfg, &r);
        match r {
            Route::Blocked(why) => self.fail(job, why),
            Route::Cloud(e) if ask => {
                self.stop();
                self.pending = Some((job, e));
                self.dont_ask = false;
                self.buttons = vec!["Send", "Not now"];
                self.nav.show(Screen::Ask, 2);
                self.push();
            }
            Route::Local(e) => self.start(st, job, e, true),
            Route::Cloud(e) => self.start(st, job, e, false),
        }
    }

    fn start(&mut self, st: &State, job: Job, e: Engine, local: bool) {
        let note = if local { format!("{} · on this computer", e.name()) } else { format!("{} · {}", e.name(), e.provider()) };
        let gen = self.begin(job.clone(), note);
        self.model = match &e {
            Engine::Model(m) => Some(m.clone()),
            Engine::TranslateShell => None,
        };
        let to = Self::send(st);
        let text = self.text.clone();
        match e {
            Engine::TranslateShell => {
                let target = self.lang_code.clone();
                std::thread::spawn(move || {
                    let out = std::process::Command::new("timeout").args(["30", "trans", "-brief", "-no-ansi", "-t", &target, "--", &text]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
                    let r = match out {
                        Ok(o) if o.status.success() && !o.stdout.is_empty() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
                        _ => Err("Couldn't translate. Check your internet connection, then try again.".to_string()),
                    };
                    to(Box::new(M::Done(gen, r)));
                });
            }
            Engine::Model(m) => {
                let cfg = st.shell.cfg.clone();
                let cached = st.shell.get::<Keys>().cloned();
                let cancel = self.cancel.clone();
                let prompt = route::prompt(&job.instruction(&self.cx.language), &text);
                // (on a thread: a credential not read yet is looked up in the keyring)
                std::thread::spawn(move || {
                    let cred = models::credential_provider(&m);
                    let mut ks = cached.unwrap_or_default();
                    if m.auth != "none" && !ks.has(&cred, &m.key) {
                        let mut slots: Vec<String> = tessera_core::services::ai::keys::SLOTS.iter().map(|s| s.to_string()).collect();
                        slots.push(m.key.clone());
                        ks.merge(Keys::load(&slots));
                    }
                    if m.auth != "none" && !ks.has(&cred, &m.key) {
                        let why = format!("Add your {} {} in Settings → AI, then try again.", models::provider_name(&m.provider), models::credential_label(&m).to_lowercase());
                        return to(Box::new(M::Failed(gen, why)));
                    }
                    let opts = Opts { system: route::SYSTEM.into(), max_tokens: Some(2048), thinking: Some(false), effort: Some("low".into()) };
                    let turns = [json!({"role": "user", "text": prompt})];
                    match models::build_request(&m, &turns, &opts, &Settings::from(&cfg["ai"]), &ks.get(&cred, &m.key)) {
                        Ok(req) => {
                            let t = to.clone();
                            let model = m.clone();
                            stream(req, models::protocol(&model).to_string(), gen, cancel, move |e| t(Box::new(M::Ai(e))));
                        }
                        Err(e) => to(Box::new(M::Failed(gen, e))),
                    }
                });
            }
        }
    }

    /// The request in flight stops (its answer, if any, is dropped)
    fn stop(&mut self) {
        self.cancel.store(0, Ordering::SeqCst);
        self.gen += 1;
        self.busy = false;
    }

    fn back(&mut self) {
        match self.nav.screen {
            Screen::List if self.nav.sub => self.show_list(false),
            Screen::List => self.close(true),
            Screen::Ask | Screen::Result => self.show_list(false),
        }
    }

    fn press(&mut self, st: &mut State, i: usize) {
        let Some(&b) = self.buttons.get(i) else { return };
        match b {
            "Copy" => {
                copy(self.answer.clone());
                self.close(true);
            }
            "Replace" => {
                let (text, window, class) = (self.answer.clone(), self.src.window.clone(), self.src.class.clone());
                self.close(true);
                std::thread::spawn(move || type_back(&text, &window, &class));
            }
            "Send" => {
                if self.dont_ask {
                    tessera_core::cfgfile::set_config("textActions.dontAskCloud", json!(true));
                }
                if let Some((job, e)) = self.pending.take() {
                    self.start(st, job, e, false);
                }
            }
            "Not now" | "Back" => self.show_list(false),
            "Read aloud" | "Stop" => self.read_aloud(),
            _ => {}
        }
    }

    fn key(&mut self, st: &mut State, text: &str, shift: bool) {
        let Some(k) = Key::of(text) else { return };
        match self.nav.key(k, shift) {
            Do::Nothing => {}
            Do::Moved => self.push(),
            Do::Activate(i) => self.activate(st, i, k == Key::Right),
            Do::Back => self.back(),
            Do::Close => self.close(true),
            Do::Press(i) => self.press(st, i),
            Do::ToggleDontAsk => {
                self.dont_ask = !self.dont_ask;
                self.push();
            }
        }
    }

    /// Close it (`tell`: it closed itself, so the shell's Panels follows)
    fn close(&mut self, tell: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        self.stop();
        self.pending = None;
        // (what it read goes with it)
        if self.reading > 0 {
            self.reading = 0;
            shell::ask("tts.stop", json!(["close"]));
        }
        if let Some(w) = &self.win {
            // (closed before it showed: no animation will call closed())
            let never_shown = !w.ui.get_shown();
            w.ui.set_shown(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.layer.commit();
            // (or told to show, and closed before its first frame: it never moved)
            if never_shown || w.ui.get_openness() <= 0.001 {
                w.surface.hide();
            }
        }
        if tell {
            tessera_core::shell::closed(NAME);
        }
    }

    fn closed(&mut self, st: &mut State) {
        if self.open {
            return;
        }
        if let Some(w) = &mut self.win {
            w.surface.hide();
            st.shell.glass.set(&w.output, NS, &[]);
            w.glass_sent.clear();
        }
    }

    fn ai(&mut self, e: Event) {
        match e {
            Event::Update { gen, text, .. } => {
                if gen == self.gen && self.busy {
                    self.answer = text;
                    self.push();
                }
            }
            Event::Done { gen, status, parser, body } => {
                if gen != self.gen || !self.busy {
                    return;
                }
                let answer = pick::clean_answer(&parser.text);
                let model = self.model.clone().unwrap_or_else(Model::none);
                if status == 200 && !answer.is_empty() {
                    self.finish(Ok(answer));
                } else {
                    self.finish(Err(error_text(&model, status, &body)));
                }
            }
        }
    }
}

/// Copy to the clipboard (off the UI thread)
fn copy(text: String) {
    if text.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        tessera_core::util::pipe_to_wait(&["wl-copy"], text.as_bytes());
    });
}

/// Type the result over the selection, in the window it came from: focus
/// goes back there, then wtype types it (reading it from its input, so no
/// text is taken for an option); without wtype, it's pasted. Blocking: on a thread
fn type_back(text: &str, window: &str, class: &str) {
    // (the layer gives up the keyboard first)
    std::thread::sleep(Duration::from_millis(140));
    if !window.is_empty() {
        let _ = hypr::request(&format!("dispatch hl.dsp.focus({{ window = \"address:0x{}\" }})", window.trim_start_matches("0x")));
    }
    std::thread::sleep(Duration::from_millis(60));
    // (several lines are pasted: wtype types a new line as Return, which
    // sends the message in a chat app, 24 Dec)
    if typed(text) && tessera_core::util::on_path("wtype") && tessera_core::util::pipe_to_wait(&["wtype", "-"], text.as_bytes()) {
        return;
    }
    if tessera_core::util::pipe_to_wait(&["wl-copy"], text.as_bytes()) {
        tessera_core::util::paste_shortcut(class);
    }
}

/// Text that can be typed: one line
fn typed(text: &str) -> bool {
    !text.contains(['\n', '\r'])
}

impl Part for TextActions {
    fn name(&self) -> &'static str {
        NAME
    }

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.open(st, cmd.screen.clone()),
            "close" => self.close(false),
            "toggle" => {
                if self.open {
                    self.close(true)
                } else {
                    self.open(st, cmd.screen.clone())
                }
            }
            _ => {}
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        if look {
            if let Some(w) = &mut self.win {
                st.shell.apply_theme(&w.ui.global::<ui::Theme>());
                w.glass_sent.clear();
            }
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.glass_sent.clear();
        }
    }

    // (read aloud: Stop back to Read aloud once it's said, host tts.rs's state)
    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        if self.reading == 0 || what != std::any::TypeId::of::<tessera_core::services::bridge::ShellState>() {
            return;
        }
        let ours = st.shell.get::<tessera_core::services::bridge::ShellState>().is_some_and(|s| s.str("tts.key") == "textactions");
        let was = self.reading;
        self.reading = match (self.reading, ours) {
            (_, true) => 2,
            (2, false) => 0,
            (r, false) => r,
        };
        if self.reading != was && self.reading == 0 && self.nav.screen == Screen::Result {
            self.settle_buttons();
            self.push();
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Ready(n, src) => self.ready(st, n, src),
            M::Key(t, shift) => self.key(st, &t, shift),
            M::Hovered(i) => {
                if self.nav.screen == Screen::List && i >= 0 && (i as usize) < self.nav.rows && i as usize != self.nav.hot {
                    self.nav.hot = i as usize;
                    self.push();
                }
            }
            M::Activate(i) => {
                if self.nav.screen == Screen::List && i >= 0 {
                    self.nav.hot = i as usize;
                    self.activate(st, i as usize, false);
                }
            }
            M::Press(i) => {
                if i >= 0 {
                    self.nav.button = i as usize;
                    self.press(st, i as usize);
                }
            }
            M::ToggleDontAsk => {
                self.dont_ask = !self.dont_ask;
                self.push();
            }
            M::Back => self.back(),
            M::Ai(e) => self.ai(e),
            M::Failed(gen, why) => {
                if gen == self.gen && self.busy {
                    self.finish(Err(why));
                }
            }
            M::Done(gen, r) => {
                if gen == self.gen && self.busy {
                    self.finish(r);
                }
            }
            M::Dismissed => self.close(true),
            M::Closed => self.closed(st),
        }
    }

    fn keyboard_left(&mut self, _st: &mut State, s: &Rc<Surface>) {
        // (another layer took the keyboard: it closes, as when clicked outside)
        if self.open && self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.close(true);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let was = self.open;
            self.close(was);
            let w = self.win.take().unwrap();
            w.surface.hide();
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            let name = s.output.clone();
            self.output_removed(st, &name);
        }
    }

    /// The panel's glass for the plugin, as it opens, grows and closes
    fn after_frame(&mut self, st: &mut State) {
        let Some(w) = &mut self.win else { return };
        if !w.surface.mapped.get() || !st.shell.plugin || st.shell.look.material {
            return;
        }
        let ui = &w.ui;
        let s = ui.get_body_scale();
        let (pw, ph) = (ui.get_panel_width(), ui.get_panel_height());
        // (out of the pointer: from its top, or its bottom when it opened above it)
        let (x, y, gw, gh) = theme::grown(ui.get_body_x(), ui.get_body_y(), pw, ph, s, ui.get_body_ox(), if ui.get_above() { ph } else { 0.0 });
        let o = ui.get_body_opacity();
        let r = ui.global::<ui::Theme>().get_radius_popover();
        let shapes = vec![theme::glass_shape(&st.shell.look, x, y, gw, gh, r * s, o, 1.0)];
        let key = theme::glass_key(&shapes);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, if o > 0.002 { &shapes } else { &[] });
            w.glass_sent = key;
        }
    }

    fn quit(&mut self, _: &mut State) {
        if let Some(w) = &self.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f64, f64, f64, f64) = (0.0, 0.0, 1920.0, 1080.0);

    #[test]
    fn opens_by_the_pointer() {
        // below and right of it
        assert_eq!(place(SCREEN, Some((400.0, 300.0)), 320.0, 440.0), (412.0, 312.0, false));
        // no room right: to its left; no room below: above it (its bottom there)
        assert_eq!(place(SCREEN, Some((1800.0, 900.0)), 320.0, 440.0), (1468.0, 888.0, true));
        // no room either way: as low as it fits
        assert_eq!(place((0.0, 0.0, 1920.0, 600.0), Some((100.0, 300.0)), 320.0, 440.0), (112.0, 152.0, false));
        // the pointer on another screen, or unknown: centred
        assert_eq!(place(SCREEN, Some((2500.0, 300.0)), 320.0, 440.0), (800.0, 320.0, false));
        assert_eq!(place(SCREEN, None, 320.0, 440.0), (800.0, 320.0, false));
        // a second screen's own coordinates
        assert_eq!(place((1920.0, 0.0, 1920.0, 1080.0), Some((2000.0, 100.0)), 320.0, 440.0), (92.0, 112.0, false));
    }

    #[test]
    fn grows_out_of_the_pointer() {
        // right of the pointer: its left corner; left of it: its right one
        assert_eq!(origin_x(SCREEN, Some((400.0, 300.0)), 412.0, 320.0), 0.0);
        assert_eq!(origin_x(SCREEN, Some((1800.0, 900.0)), 1468.0, 320.0), 320.0);
        // centred (no pointer, or on another screen): its middle
        assert_eq!(origin_x(SCREEN, None, 800.0, 320.0), 160.0);
        assert_eq!(origin_x(SCREEN, Some((2500.0, 300.0)), 800.0, 320.0), 160.0);
    }

    #[test]
    fn several_lines_are_pasted_not_typed() {
        assert!(typed("one line"));
        assert!(!typed("Hi Ada,\n\nthanks") && !typed("a\r\nb"));
    }

    #[test]
    fn replace_only_where_it_can_be_known() {
        assert_eq!(editable_of("editable\n"), Editable::Yes);
        assert_eq!(editable_of("readonly"), Editable::No);
        assert_eq!(editable_of(""), Editable::Unknown);
        assert_eq!(editable_of("unknown"), Editable::Unknown);
        let mut t = TextActions::default();
        t.job = Some(Job::Summarise);
        assert_eq!(t.result_buttons(), vec!["Copy", "Read aloud"]);
        t.src.editable = Editable::Yes;
        assert_eq!(t.result_buttons(), vec!["Copy", "Replace", "Read aloud"]);
        t.job = Some(Job::Define("word".into()));
        assert_eq!(t.result_buttons(), vec!["Copy", "Read aloud"]);
        // (while it reads: Stop)
        t.reading = 2;
        assert_eq!(t.result_buttons(), vec!["Copy", "Stop"]);
        t.reading = 0;
        t.failed = true;
        assert_eq!(t.result_buttons(), vec!["Back"]);
        t.busy = true;
        assert!(t.result_buttons().is_empty());
        t.src.editable = Editable::Unknown;
        t.busy = false;
        t.failed = false;
        t.job = Some(Job::Rewrite(Rewrite::Shorter));
        assert_eq!(t.result_buttons(), vec!["Copy", "Read aloud"]);
    }

    #[test]
    fn jobs_say_what_they_do() {
        assert_eq!(Job::Translate.title("German"), "German");
        assert!(Job::Translate.instruction("German").contains("into German"));
        assert_eq!(Job::Rewrite(Rewrite::FixGrammar).title(""), "Grammar fixed");
        assert!(Job::Summarise.instruction("").starts_with("Summarise"));
        assert!(!Job::Define("x".into()).replaces() && Job::Translate.replaces());
    }

    #[test]
    fn failures_in_words() {
        let ollama = tessera_core::services::ai::ollama::as_model("llama3.2");
        assert!(error_text(&ollama, 0, "").contains("Ollama"));
        let cloud = models::normalize(&json!({"provider": "anthropic", "id": "claude-x", "name": "Claude"}));
        assert!(error_text(&cloud, 0, "").contains("internet"));
        assert!(error_text(&cloud, 401, "").contains("Anthropic credential"));
        assert_eq!(error_text(&cloud, 400, r#"{"error":{"message":"Bad thing"}}"#), "Bad thing");
        assert_eq!(error_text(&cloud, 418, ""), "Request failed (418).");
        assert!(error_text(&cloud, 200, "").contains("nothing back"));
    }

    #[test]
    fn a_definition_reads_as_one_text() {
        let d = tessera_core::rank::Definition { word: "serendipity".into(), phonetic: "/ˌsɛɹ.ən.ˈdɪp.ɪ.ti/".into(), part: "noun".into(), text: "A happy accident.".into(), missing: false };
        assert_eq!(definition_text(&d), "/ˌsɛɹ.ən.ˈdɪp.ɪ.ti/\nNoun. A happy accident.");
        let d = tessera_core::rank::Definition { text: "Only this.".into(), ..Default::default() };
        assert_eq!(definition_text(&d), "Only this.");
    }
}
