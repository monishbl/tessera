//! The assistant in the island (host-desktop assistant/ says what's
//! happening: the shell's state `assistant`), drawn as the new Siri: the
//! island grows out of its own shape, on its springs, into one container
//! (ui/assistant.slint): its bar with the words in it (AsstBar, ✕ at its
//! end), a hairline, and under it the results (AsstPanel, flat inside the
//! island's shape: one background, one glass): the Tessera row (the
//! answer, what it's doing, its questions), the suggestions and "Search in
//! apps" the host makes as you type. The rows are core's assistant_ui
//! (`panel`, moved through with `nav`, run with `run_call`), the same as
//! Spotlight's centre mode. While it's open the island's window covers the
//! screen (`window_h`) and holds the keyboard: a press outside closes it,
//! and so do Esc and ✕. Shown "In the centre" (Settings → AI & Sidebar →
//! Assistant), Spotlight's window draws it instead and the island stays.
//!
//! The light is exactly Circle to Search's edge light (tessera_core::edgefx,
//! the style chosen in Settings → Appearance → Circle to Search → Edge
//! light, at its spread, from its origin, on its clock). The assistant
//! changes only its opacity: your voice while it listens (smoothed), a
//! gentle breathe while it thinks, a fade when done. Settings → Assistant →
//! Light: "full" draws it round the screen (AsstLight, a layer over
//! everything that never takes the pointer); "island" only a glow round the
//! island. Battery saver and Reduce motion: one still frame. The light's
//! window exists only while it shows.

use crate::ui;
use serde_json::Value;
use slint::ComponentHandle;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tessera_core::edgefx::assist::{self, Phase};
use tessera_core::edgefx::{Fx, Style};
use tessera_core::icons::glyph;
use tessera_core::wayland::{Spec, State, Surface};

pub const LIGHT_NS: &str = "tessera:assistant";

/// Settings → Assistant → Light: round the screen (the default), or the island only
pub fn full_light(cfg: &Value) -> bool {
    cfg["assistant"]["light"].as_str().unwrap_or("full") != "island"
}

// The card's view, its steps and its rows: core's assistant_ui (the same
// for Spotlight's centre mode), for this crate's `ui` types
tessera_core::asst_view!(ui);

/// The card's view from the host's state; `here`: this screen's island takes the typing
pub fn view(a: &Value, here: bool) -> ui::AsstView {
    asst_view(a, here)
}

/// The steps as chips
pub fn steps(a: &Value) -> Vec<ui::AsstStep> {
    asst_steps(a)
}

// ── The results panel: tessera_core::assistant_ui (shared with Spotlight's centre mode) ──

pub use tessera_core::assistant_ui::*;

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
        Phase::Ripple => 4,
    }
}

fn phase_of(v: u8) -> Phase {
    match v {
        1 => Phase::Listening,
        2 => Phase::Thinking,
        3 => Phase::Done,
        4 => Phase::Ripple,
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
    /// the hold's ripple landing as the light: until when, and its end
    ripple_until: Option<Instant>,
    ripple_end: Option<slint::Timer>,
}

impl Light {
    /// Super+Space held to its end (spotlight's ring crossing the screen,
    /// told by the host: `assistantRipple`): the light comes in as the ring
    /// lands at the edges, holds a moment and fades (AsstLight
    /// `ripple-glow`), unless the assistant works by then (listening,
    /// thinking), when it stays as it does
    pub fn ripple(&mut self, st: &mut State, output: &str, ms: u64, still: bool, end: impl FnMut() + 'static) {
        if !full_light(&st.shell.cfg) {
            return;
        }
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            self.drop_win(st);
        }
        let last = Duration::from_millis(ms) + Duration::from_secs_f32(assist::RIPPLE_S);
        self.ripple_until = Some(Instant::now() + last);
        if matches!(self.phase, Phase::Off | Phase::Done | Phase::Ripple) {
            self.phase = Phase::Ripple;
            self.since = Some(Instant::now());
            self.end = None;
        }
        if self.win.is_none() {
            self.make(st, output, still);
        }
        if let Some(w) = &self.win {
            w.run.phase.store(phase_u8(self.phase), Ordering::Relaxed);
            w.ui.set_ripple_time(ms as i64);
            w.ui.set_ripple_n(w.ui.get_ripple_n() + 1);
        }
        let t = slint::Timer::default();
        t.start(slint::TimerMode::SingleShot, last, end);
        self.ripple_end = Some(t);
    }

    fn rippling(&self) -> bool {
        self.ripple_until.is_some_and(|t| Instant::now() < t)
    }

    /// The assistant's stage, the screen its island is on (the focused one)
    pub fn follow(&mut self, st: &mut State, stage: &str, output: &str, still: bool, end: impl FnMut() + 'static) {
        let phase = Phase::from_stage(stage);
        // (the ripple's light still landing and fading, the assistant not working: it stays)
        if matches!(phase, Phase::Off | Phase::Done) && self.phase == Phase::Ripple && self.rippling() && self.win.is_some() {
            return;
        }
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

    /// Island only: the glow round the island now (its blur, its alpha):
    /// the same glow always, only its opacity follows the assistant
    pub fn island_glow(&self, cfg: &Value, still: bool) -> (f32, f32) {
        if full_light(cfg) {
            return (0.0, 0.0);
        }
        // (done: none; the island's own animation fades it)
        let since = self.since.map_or(0.0, |t| t.elapsed().as_secs_f32());
        let o = if self.phase == Phase::Done { 0.0 } else { assist::opacity(self.phase, self.level, since, 9.0, 0.0, still) };
        assist::island_glow(o)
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
        if self.phase == Phase::Ripple && !self.rippling() {
            self.phase = Phase::Off;
            self.ripple_end = None;
        }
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
        // (over everything, the whole screen, never the keyboard; and never
        // the pointer: its input region is empty, after_frame)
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
        // (its input region empty before it's first shown: 29 Nov, made with the
        // whole screen's for its first frames, it took the pointer from the
        // assistant's panel under it, and every button there was dead)
        st.set_input_region(&surface, Some(&[]));
        let ui = ui::AsstLight::new().expect("AsstLight");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        // (Circle to Search's style, for this renderer: the bands on the CPU)
        let style = Style::chosen(st.shell.cfg["circle"]["glow"].as_str().unwrap_or(""));
        ui.set_edge_style(style.index());
        ui.set_reduce_motion(still);
        let th = ui.global::<ui::Theme>();
        let material = th.get_material();
        let pal = material.then(|| [th.get_m3_primary(), th.get_m3_tertiary(), th.get_m3_secondary(), th.get_m3_primary().mix(&th.get_m3_tertiary(), 0.5)]);
        if let Some(p) = pal {
            ui.set_c1(p[0]);
            ui.set_c2(p[1]);
            ui.set_c3(p[2]);
            ui.set_c4(p[3]);
        }
        ui.set_level(0.0);
        let _ = ui.show();
        let run = Arc::new(Run::default());
        run.phase.store(phase_u8(self.phase), Ordering::Relaxed);
        run.level.store(self.level.to_bits(), Ordering::Relaxed);
        run.shown.store(true, Ordering::Relaxed);
        let weak = ui.as_weak();
        let r = run.clone();
        std::thread::spawn(move || draw(r, weak, style, pal, (sw, sh), still));
        self.win = Some(Win { output: output.to_string(), surface, ui, run, region_set: true });
    }
}

/// The drawing thread, Circle to Search's (screentools circle.rs start_fx):
/// the pictures at its spread from its origin (the bottom centre, as from
/// a key), a frame each 16 ms for the first two seconds then each 50 ms, its
/// clock twice as fast while the AI works; a frame waits until the last is
/// on screen. The one thing of the assistant's: the whole light's opacity
/// (`level`), the voice smoothed while it listens, a breathe while it
/// thinks, a fade when done (edgefx::assist::opacity). Still: one frame.
fn draw(run: Arc<Run>, weak: slint::Weak<ui::AsstLight>, style: Style, pal: Option<[slint::Color; 4]>, size: (f32, f32), still: bool) {
    let mut fx = Fx::default();
    fx.palette(pal);
    if style != Style::Bands {
        fx.setup(style, size.0, size.1, size.0 / 2.0, size.1);
    }
    let mut t = if still { 2.5f32 } else { 0.0 };
    let born = Instant::now();
    let mut last = Instant::now();
    let (mut phase, mut phase_at) = (Phase::Off, Instant::now());
    let mut voice = 0.0f32;
    // (the opacity when it was last drawn: Done fades from it)
    let (mut shown_o, mut done_from) = (0.0f32, 0.0f32);
    let mut drawn_phase = None;
    while !run.stop.load(Ordering::Relaxed) {
        if !run.shown.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        let now_phase = phase_of(run.phase.load(Ordering::Relaxed));
        if now_phase != phase {
            if now_phase == Phase::Done {
                done_from = shown_o;
            }
            phase = now_phase;
            phase_at = Instant::now();
        }
        let since = phase_at.elapsed().as_secs_f32();
        if assist::gone(phase, since, still) && phase != Phase::Off {
            // (faded out: one last empty frame)
            let w = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_level(0.0);
                }
            });
            break;
        }
        if still && drawn_phase == Some(phase) {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        drawn_phase = Some(phase);
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32().min(0.1);
        last = now;
        voice = if phase == Phase::Listening { assist::smooth(voice, f32::from_bits(run.level.load(Ordering::Relaxed)), dt) } else { 0.0 };
        let o = assist::opacity(phase, voice, since, born.elapsed().as_secs_f32(), done_from, still);
        shown_o = o;
        let pics = (style != Style::Bands).then(|| fx.frame(t, tessera_core::edgefx::SPREAD));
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
                    ui.set_level(o);
                }
                None => r.stop.store(true, Ordering::Relaxed),
            }
            r.shown.store(true, Ordering::Release);
        });
        if still {
            continue;
        }
        let gap = if t > 2.0 { 50 } else { 16 };
        if let Some(rest) = Duration::from_millis(gap).checked_sub(now.elapsed()) {
            std::thread::sleep(rest);
        }
        t += dt * if phase == Phase::Thinking { 2.0 } else { 1.0 };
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



}
