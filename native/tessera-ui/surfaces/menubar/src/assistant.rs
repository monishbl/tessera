//! The assistant in the island (host-desktop assistant/ says what's
//! happening: the shell's state `assistant`), drawn as the new Siri: the
//! island grows into a wide bar with the words in it (ui/assistant.slint's
//! AsstBar), and a results panel sits under it (AsstPanel): its rows are
//! `panel`'s (the Tessera row: the answer, what it's doing, its questions;
//! the suggestions and "Search in apps" the host makes as you type), moved
//! through with `nav` and run with `run_call`. Both are drawn in the
//! island's own window, grown for them (`window_h`): one surface, one
//! keyboard focus (the bar's field), the island's springs, the screen the
//! island is on (the focused one). And its light.
//!
//! The light is Circle to Search's edge light (tessera_core::edgefx, the
//! style chosen in Settings → Appearance → Circle to Search → Edge light):
//! while it listens, its strength follows your voice (the level the host
//! passes on, 20 a second); while it thinks, a steady flow; done, it fades.
//! Settings → Assistant → Light: "full" draws it round the screen the island
//! is on (AsstLight, a layer over everything that never takes the pointer);
//! "island" only a glow round the island. Battery saver and Reduce motion: a
//! still, faint frame. The light's window exists only while it shows.

use crate::ui;
use serde_json::Value;
use slint::ComponentHandle;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tessera_core::edgefx::assist::{self, Phase, Strength};
use tessera_core::edgefx::{Fx, Style};
use tessera_core::icons::glyph;
use tessera_core::wayland::{Spec, State, Surface};

pub const LIGHT_NS: &str = "tessera:assistant";

/// Settings → Assistant → Light: round the screen (the default), or the island only
pub fn full_light(cfg: &Value) -> bool {
    cfg["assistant"]["light"].as_str().unwrap_or("full") != "island"
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

/// The card's view from the host's state; `here`: this screen's island takes the typing
pub fn view(a: &Value, here: bool) -> ui::AsstView {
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
    ui::AsstView {
        stage: s(a, "stage").into(),
        request: s(a, "request").into(),
        answer: s(a, "answer").into(),
        error: s(a, "error").into(),
        confirm: s(a, "confirm").into(),
        yes: s(a, "yes").into(),
        consent: s(a, "consent").into(),
        long: a["long"].as_bool().unwrap_or(false),
        footer: footer.into(),
        here,
        setup_title: (if has { "Download a model to answer here" } else { "Set up the assistant" }).into(),
        setup_detail: if has {
            format!("{label} (about {gb:.1} GB) runs on this computer: nothing you ask leaves it.")
        } else {
            format!("Install Ollama and download {label} (about {gb:.1} GB). It runs on this computer: nothing you ask leaves it. Installing asks for your password.")
        }
        .into(),
        busy_setup: installing || pulling,
        progress: if installing { -1.0 } else { setup["progress"].as_f64().unwrap_or(0.0) as f32 },
        words: (if installing { "Installing Ollama…".to_string() } else { s(setup, "words") }).into(),
        setup_error: s(setup, "error").into(),
        icon_sparkle: glyph("sparkle").into(),
        icon_send: glyph("arrow-up").into(),
        icon_close: glyph("x").into(),
        icon_stop: glyph("stop").into(),
        icon_copy: glyph("copy").into(),
        icon_sidebar: glyph("sidebar-simple").into(),
        icon_link: glyph("arrow-square-out").into(),
        icon_mic: glyph("microphone").into(),
        icon_follow: glyph("arrow-bend-down-right").into(),
    }
}

/// The steps as chips
pub fn steps(a: &Value) -> Vec<ui::AsstStep> {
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
                    ui::AsstStep { icon: glyph(x["icon"].as_str().unwrap_or("sparkle")).into(), text: s(x, "text").into(), state: state.into(), mark: mark.into() }
                })
                .collect()
        })
        .unwrap_or_default()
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
        "consent" => rows.push(PanelRow::new("consent", TESSERA, format!("Send to {}?", s(a, "consent")), "There's no model on this computer.")),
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
/// (`base`) nor taller than the screen less a margin; and, open, it doesn't
/// shrink back (`now`) until the assistant closes (`need` 0)
pub fn window_h(base: u32, need: f32, screen_h: f32, now: u32) -> u32 {
    if !(need > 0.0) {
        return base;
    }
    let most = (screen_h - 24.0).max(base as f32) as u32;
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
        "openLink" => ("assistant.openLink".into(), json!([arg])),
        w => (format!("assistant.{w}"), json!([])),
    }
}

// ── The light ───────────────────────────────────────────────────────────

/// What the drawing thread reads (and the window's side writes)
#[derive(Default)]
struct Run {
    stop: AtomicBool,
    phase: AtomicU8,
    /// the voice, 0..1 (f32 bits)
    level: AtomicU32,
    /// its last frame is on screen (it draws the next only then)
    shown: AtomicBool,
}

fn phase_u8(p: Phase) -> u8 {
    match p {
        Phase::Off => 0,
        Phase::Listening => 1,
        Phase::Thinking => 2,
        Phase::Done => 3,
    }
}

fn phase_of(v: u8) -> Phase {
    match v {
        1 => Phase::Listening,
        2 => Phase::Thinking,
        3 => Phase::Done,
        _ => Phase::Off,
    }
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::AsstLight,
    run: Arc<Run>,
    region_set: bool,
}

#[derive(Default)]
pub struct Light {
    win: Option<Win>,
    pub phase: Phase,
    since: Option<Instant>,
    level: f32,
    end: Option<slint::Timer>,
}

impl Light {
    /// The assistant's stage, the screen its island is on (the focused one)
    pub fn follow(&mut self, st: &mut State, stage: &str, output: &str, still: bool, end: impl FnMut() + 'static) {
        let phase = Phase::from_stage(stage);
        if phase != self.phase {
            self.phase = phase;
            self.since = Some(Instant::now());
            if phase != Phase::Listening {
                self.level = 0.0;
            }
        }
        let full = full_light(&st.shell.cfg);
        let want = full && matches!(phase, Phase::Listening | Phase::Thinking | Phase::Done);
        // (done: it fades, then the window goes; still, at once)
        if phase == Phase::Done && self.win.is_some() && self.end.is_none() {
            let t = slint::Timer::default();
            t.start(slint::TimerMode::SingleShot, Duration::from_secs_f32(if still { 0.0 } else { assist::FADE_S + 0.05 }), end);
            self.end = Some(t);
        }
        if phase != Phase::Done {
            self.end = None;
        }
        if !want || phase == Phase::Off {
            return self.drop_win(st);
        }
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            self.drop_win(st);
        }
        if self.win.is_none() && phase != Phase::Done {
            self.make(st, output, still);
        }
        if let Some(w) = &self.win {
            w.run.phase.store(phase_u8(phase), Ordering::Relaxed);
        }
    }

    /// The voice's level (while listening)
    pub fn level(&mut self, v: f32) {
        self.level = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        if let Some(w) = &self.win {
            w.run.level.store(self.level.to_bits(), Ordering::Relaxed);
        }
    }

    /// Island only: the glow round the island now (its blur, its alpha)
    pub fn island_glow(&self, cfg: &Value, still: bool) -> (f32, f32) {
        if full_light(cfg) {
            return (0.0, 0.0);
        }
        // (done: none; the island's own animation fades it)
        let since = self.since.map_or(0.0, |t| t.elapsed().as_secs_f32());
        let s = if self.phase == Phase::Done { Strength::default() } else { assist::strength(self.phase, self.level, since, still) };
        assist::island_glow(s)
    }

    /// Its window's input region: nothing (every press goes through)
    pub fn after_frame(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            if !w.region_set && w.surface.mapped.get() {
                st.set_input_region(&w.surface, Some(&[]));
                w.region_set = true;
            }
        }
    }

    /// Done fading (or gone): the window goes
    pub fn ended(&mut self, st: &mut State) {
        self.end = None;
        if matches!(self.phase, Phase::Done | Phase::Off) {
            self.drop_win(st);
        }
    }

    pub fn drop_win(&mut self, st: &mut State) {
        self.end = None;
        if let Some(w) = self.win.take() {
            w.run.stop.store(true, Ordering::Relaxed);
            let _ = w.ui.hide();
            w.surface.hide();
            st.drop_surface(&w.surface);
        }
    }

    pub fn surface(&self) -> Option<&Rc<Surface>> {
        self.win.as_ref().map(|w| &w.surface)
    }

    fn make(&mut self, st: &mut State, output: &str, still: bool) {
        let Some(wl) = st.output_named(output) else { return };
        let (sw, sh) = crate::surfaces::kit::screen_named(st, output).unwrap_or((1920.0, 1080.0));
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: LIGHT_NS,
            output: Some((&wl, output)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        let ui = ui::AsstLight::new().expect("AsstLight");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let style = Style::chosen(st.shell.cfg["circle"]["glow"].as_str().unwrap_or(""));
        ui.set_edge_style(style.index());
        let th = ui.global::<ui::Theme>();
        let material = th.get_material();
        let pal = material.then(|| [th.get_m3_primary(), th.get_m3_tertiary(), th.get_m3_secondary(), th.get_m3_primary().mix(&th.get_m3_tertiary(), 0.5)]);
        if let Some(p) = pal {
            ui.set_c1(p[0]);
            ui.set_c2(p[1]);
            ui.set_c3(p[2]);
        }
        ui.set_strength(0.0);
        let _ = ui.show();
        let run = Arc::new(Run::default());
        run.phase.store(phase_u8(self.phase), Ordering::Relaxed);
        run.level.store(self.level.to_bits(), Ordering::Relaxed);
        run.shown.store(true, Ordering::Relaxed);
        let weak = ui.as_weak();
        let r = run.clone();
        std::thread::spawn(move || draw(r, weak, style, pal, (sw, sh), still));
        self.win = Some(Win { output: output.to_string(), surface, ui, run, region_set: false });
    }
}

/// The drawing thread: a frame each 33 ms while it listens (your voice
/// moves it), each 50 ms while it thinks; a frame waits until the last is
/// on screen; still, one frame, drawn again only when the phase changes
fn draw(run: Arc<Run>, weak: slint::Weak<ui::AsstLight>, style: Style, pal: Option<[slint::Color; 4]>, size: (f32, f32), still: bool) {
    let mut fx = Fx::default();
    fx.palette(pal);
    if style != Style::Bands {
        // (from the island: the top of the screen, in the middle)
        fx.setup(style, size.0, size.1, size.0 / 2.0, 0.0);
    }
    // (the light's own clock: its entrance played once, then it flows)
    let mut t = if still { 2.5f32 } else { 0.0 };
    let mut last = Instant::now();
    let (mut phase, mut phase_at) = (Phase::Off, Instant::now());
    let mut drawn_phase = None;
    while !run.stop.load(Ordering::Relaxed) {
        if !run.shown.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        let now_phase = phase_of(run.phase.load(Ordering::Relaxed));
        if now_phase != phase {
            phase = now_phase;
            phase_at = Instant::now();
        }
        let since = phase_at.elapsed().as_secs_f32();
        if assist::gone(phase, since, still) && phase != Phase::Off {
            // (faded out: one last empty frame)
            let w = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_strength(0.0);
                }
            });
            break;
        }
        if still && drawn_phase == Some(phase) {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        drawn_phase = Some(phase);
        let level = f32::from_bits(run.level.load(Ordering::Relaxed));
        let s = assist::strength(phase, level, since, still);
        let pics = (style != Style::Bands).then(|| fx.frame(t, s.spread.max(0.05)));
        run.shown.store(false, Ordering::Release);
        let (w, r) = (weak.clone(), run.clone());
        let _ = slint::invoke_from_event_loop(move || {
            if r.stop.load(Ordering::Relaxed) {
                return;
            }
            match w.upgrade() {
                Some(ui) => {
                    if let Some((soft, dots)) = pics {
                        ui.set_soft(slint::Image::from_rgba8_premultiplied(soft));
                        if let Some(d) = dots {
                            ui.set_dots(slint::Image::from_rgba8_premultiplied(d));
                        }
                    }
                    ui.set_strength(s.opacity);
                    ui.set_spread(s.spread);
                }
                None => r.stop.store(true, Ordering::Relaxed),
            }
            r.shown.store(true, Ordering::Release);
        });
        if still {
            continue;
        }
        let gap = if phase == Phase::Listening || t < 2.0 { 33 } else { 50 };
        if let Some(rest) = Duration::from_millis(gap).checked_sub(last.elapsed()) {
            std::thread::sleep(rest);
        }
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32().min(0.1);
        last = now;
        t += dt * s.speed.max(0.2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_light_setting() {
        assert!(full_light(&json!({})));
        assert!(full_light(&json!({"assistant": {"light": "full"}})));
        assert!(!full_light(&json!({"assistant": {"light": "island"}})));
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
    fn the_card_from_the_state() {
        let a = json!({"stage": "answer", "request": "Weather?", "answer": "Sunny.", "backend": "local", "model": "qwen2.5:3b",
            "steps": [{"icon": "cloud-sun", "text": "Checking the weather", "state": "done"}, {"icon": "globe", "text": "Reading x.org", "state": "fail"}],
            "links": [{"title": "a", "url": "https://a"}, {"title": "b", "url": "https://b"}, {"title": "c", "url": "https://c"}, {"title": "d", "url": "https://d"}],
            "setup": {"hasOllama": false, "sizeGb": 1.9, "defaultLabel": "Qwen 2.5 3B Instruct"}});
        let v = view(&a, true);
        assert_eq!(v.stage, "answer");
        assert_eq!(v.footer, "On this computer · qwen2.5:3b");
        assert!(v.setup_detail.contains("1.9 GB") && v.setup_detail.contains("password"));
        let st = steps(&a);
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].mark, glyph("check"));
        assert_eq!(st[1].mark, glyph("warning"));
        // (the links are rows under the answer now, four at most)
        let p = panel(&a, "");
        assert_eq!(p.iter().filter(|r| r.kind == "link").count(), 4);
        assert_eq!(p[1].subtitle, "a");
        assert_eq!(view(&json!({"backend": "cloud", "model": "Claude"}), false).footer, "Sent to Claude");
        assert!(steps(&json!({})).is_empty());
    }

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
        assert_eq!(window_h(420, 2000.0, 1080.0, 420), 1056);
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
}
