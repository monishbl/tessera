//! The assistant in the island (host-desktop assistant/ says what's
//! happening: the shell's state `assistant`): its card (ui/assistant.slint's
//! AsstCard, open by itself while it's on, as dictation's) and its light.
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

/// Its links (at most three)
pub fn links(a: &Value) -> Vec<ui::AsstLink> {
    a["links"].as_array().map(|l| l.iter().take(3).map(|x| ui::AsstLink { title: s(x, "title").into(), url: s(x, "url").into() }).collect()).unwrap_or_default()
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
        assert_eq!(links(&a).len(), 3);
        assert_eq!(view(&json!({"backend": "cloud", "model": "Claude"}), false).footer, "Sent to Claude");
        assert!(steps(&json!({})).is_empty());
    }
}
