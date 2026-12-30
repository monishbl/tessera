//! Search (rust.surfaces: spotlight): apps, actions, files, sums and answers,
//! conversions, definitions, emoji, commands, the clipboard, and the "Just
//! ask" hand-off to the AI, as you type. Search itself (the view and its
//! controller) is search.rs and ui/search.slint, shared with the Overview,
//! which hosts the same Search as you type in it; this is its own window. Glass: a floating glass field, the
//! results in a second glass panel below; Material: the docked search view,
//! segmented lists under a hero card. Compare shell/modules/spotlight/
//! (SpotlightGlass.qml, SearchView.qml, SearchModel.qml and their rows) and
//! shell/services/Search.qml.
//!
//! It opens as the QML one did, through Panels ("spotlight": its shortcut,
//! the menu bar's search button, `qs ipc call`): RustUi.qml forwards the
//! open and close, and it says when it closed itself.
//!
//! The ranking is Rust's (rank.rs: Search.query's order, tested as pure
//! functions); the rows only the QML shell knows (plain-language requests,
//! the calendar, contacts, notes, screenshots, the App Store, the clipboard,
//! Chromecasts) come from it on stdin (`{"to":"spotlight","extras":…}`,
//! asked with `search.query`) and run there by key (`search.run`). The AI's
//! quick answer runs in the shell too (`ai.quickAsk`; its progress arrives
//! as `{"quick":…}` lines).
//!
//! Not like the QML yet, where Slint can't do the same:
//! - Material's icons are Material Symbols in the font's default fill (Slint
//!   can't set the FILL axis); shapes are polar outlines near the QML's
//!   shader shapes (cookie, sunny), not the same curves;
//! - the AI answer is CommonMark through Slint's StyledText (no headings,
//!   tables or code boxes, which the QML's rich text draws); links open only
//!   when they're https (the shell's launch.open);
//! - springs are Slint's spring() easing with the QML SpringAnimation's ω and
//!   ζ (Qt steps 16 ms: ω = √(62.5·spring), ζ = 62.5·damping / 2ω); the rows'
//!   entrance is that spring's closed form, staggered as the QML's;
//! - no tooltips on the field's buttons; Glass's Tab to the buttons is a
//!   focus ring the panel draws (the field keeps the keyboard);
//! - Material's loading row shows the shared Busy arc, not the QML's
//!   morphing loading indicator.
//! And one not Slint's: apps with exactly the same score keep the order of
//! the desktop-file scan; Quickshell's list is in hash order (not the same
//! from one run to the next), so such ties can come out in another order.

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod layout;
pub mod local;
pub mod providers;
pub mod quitting;
pub mod web;
pub mod reading;
pub mod search;
// (Search's ranking lives in tessera-core: the Overview ranks with it too)
pub use tessera_core::rank;
pub use search::{glass_fill, parse_extras, sub_line};

// (for search_view!, expanded in other crates)
#[doc(hidden)]
pub use slint as __slint;
#[doc(hidden)]
pub use tessera_core as __core;

crate::search_view!(ui, SpotlightPanel);
// (the assistant's view, steps and rows for this crate's ui types: its centre mode here)
tessera_core::asst_view!(ui);

use search::{Search, View};
use tessera_core::services::hypr::Glass;
use tessera_core::shell::{Command, Part};
use tessera_core::wayland::{Spec, State, Surface};
use slint::ComponentHandle;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use tessera_core::assistant_ui::{self as asst, Nav, PanelRow};
use tessera_core::rows::Rows;
use tessera_core::services::bridge::ShellState;

const NAME: &str = "spotlight";
pub const NS: &str = "tessera:spotlight";

/// The window's own messages (Search's are search::Msg)
enum W {
    Dismissed,
    Closed,
    /// make the window ahead, so the first open draws at once
    Prepare,
    /// Super+Space was held long enough: the assistant
    HoldDone,
    /// the hold's light inside the field: its next frame
    HoldTick,
    /// Search has flown up into the island (island mode): it closes
    FlyDone,
    /// the assistant's bar and rows (centre mode): a key, the words typed, a press, a row
    AsstKey(String),
    AsstDraft(String),
    AsstAct(String, String),
    AsstPick(i32),
    LogoTick,
}

/// How long Super+Space is held for the assistant (the glow goes once round
/// the field over it; 450 ms until 28 Nov: too quick to tell from a tap)
pub const HOLD_MS: u64 = 800;

/// The hold's length: HOLD_MS, or TESSERA_ASSIST_HOLD_MS (100-20000; a
/// slower hold, for the sandbox's pictures of it filling)
pub fn hold_ms() -> u64 {
    static H: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *H.get_or_init(|| std::env::var("TESSERA_ASSIST_HOLD_MS").ok().and_then(|v| v.parse().ok()).filter(|v| (100..=20_000).contains(v)).unwrap_or(HOLD_MS))
}

/// A key press counts for a hold only if Search opens this soon after it
const HOLD_OPEN_MS: u128 = 400;


/// Super+Space's hold, as it goes: the key down (`down`, when) and Search
/// open; the indicator runs from the key going down; let go before its end,
/// it stops (Search stays); held to its end, it's the assistant
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hold {
    pub down: Option<u128>,
    pub filling: bool,
}

impl Hold {
    /// The key went down (Search opening, or already open): true when the fill starts now
    pub fn press(&mut self, now: u128, open: bool) -> bool {
        self.down = Some(now);
        self.filling = open;
        self.filling
    }
    /// Search opened: a press just before it starts the fill
    pub fn opened(&mut self, now: u128) -> bool {
        if let Some(d) = self.down {
            if !self.filling && now.saturating_sub(d) <= HOLD_OPEN_MS {
                self.filling = true;
                return true;
            }
            if !self.filling {
                self.down = None;
            }
        }
        false
    }
    /// What's left of the fill (ms) from `now`
    pub fn left(&self, now: u128) -> u64 {
        self.down.map_or(hold_ms(), |d| hold_ms().saturating_sub(now.saturating_sub(d) as u64))
    }
    /// The key let go: true when it stopped a fill (Search stays)
    pub fn release(&mut self) -> bool {
        let was = self.down.is_some();
        *self = Hold::default();
        was
    }
    /// The fill's end came: true when it's still held (the assistant now)
    pub fn done(&mut self) -> bool {
        let held = self.filling && self.down.is_some();
        *self = Hold::default();
        held
    }
}

/// The assistant in this window (centre mode), and Search flying into the island
#[derive(Default)]
struct AsstHere {
    /// centre mode on: the field is the assistant's bar
    ai: bool,
    flying: bool,
    stage: String,
    draft: String,
    sel: i32,
    panel: Vec<PanelRow>,
    steps: Rows<ui::AsstStep>,
    rows: Rows<ui::AsstRow>,
    icons: HashMap<String, Option<slint::Image>>,
    /// the chat's rows; the words last sent to Read aloud (that reply shows it speaks)
    msgs: Rows<ui::AsstMsg>,
    spoken: String,
    /// the voice's newest levels (the composer's waveform)
    wave: Option<asst::LevelBars>,
    wave_rows: Rows<f32>,
    /// when it acts on the desktop it moves into the island (once a run)
    mover: asst::MoveOnAct,
    /// Tessera's icon in the header (core assistant_logo.rs): its frames, the
    /// style and look they're for, the clock that asks for the next; the level
    logo: Option<tessera_core::assistant_logo::LogoAnim>,
    logo_for: String,
    logo_timer: slint::Timer,
    level: f32,
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::SpotlightPanel,
    view: Rc<SearchUi>,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
}

pub struct Spotlight {
    win: Option<Win>,
    open: bool,
    search: Search,
    prep: slint::Timer,
    hold: Hold,
    hold_timer: slint::Timer,
    fly_timer: slint::Timer,
    asst: AsstHere,
    /// the hold's light (option G): its pictures inside the field, where its ripple goes
    hold_g: Option<HoldG>,
    hold_tick: slint::Timer,
}

/// The hold's light (option G, 29 Nov: edgefx::hold): the edge light's
/// pattern drawn at the field's size from its centre, as the hold goes;
/// the ripple's plan and origin for the menu bar's light
struct HoldG {
    fx: Option<tessera_core::edgefx::Fx>,
    reach: f32,
    /// the field's width the pictures are drawn at (Search may still be
    /// opening, its field growing: drawn again at its width when it changes)
    w: f32,
    style: tessera_core::edgefx::Style,
    t0: std::time::Instant,
    hold_ms: u64,
    plan: tessera_core::edgefx::hold::Plan,
    to: tessera_core::edgefx::hold::Reach,
    origin: (f32, f32),
    output: String,
    reduce: bool,
}

impl Default for Spotlight {
    fn default() -> Self {
        Self {
            win: None,
            open: false,
            search: Search::new(NAME),
            prep: slint::Timer::default(),
            hold: Hold::default(),
            hold_timer: slint::Timer::default(),
            fly_timer: slint::Timer::default(),
            asst: AsstHere { sel: -1, ..Default::default() },
            hold_g: None,
            hold_tick: slint::Timer::default(),
        }
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

impl Spotlight {
    fn send(st: &State) -> impl Fn(Box<dyn Any + Send>) + Clone + 'static {
        st.shell.sender(NAME)
    }

    /// The window on this output (made the first time; kept while closed)
    fn window(&mut self, st: &mut State, output: &str) -> bool {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.win.take().unwrap();
            self.search.attach(st, None);
            Glass::clear_now(&w.output, NS);
            st.drop_surface(&w.surface);
        }
        if self.win.is_some() {
            return true;
        }
        let Some(wl_output) = st.output_named(output) else { return false };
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
        let ui = ui::SpotlightPanel::new().expect("SpotlightPanel");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let view = Rc::new(SearchUi::new(&ui));
        {
            let ctx = self.search.key_ctx();
            view.wire(self.search.sender(st), Rc::new(move |text: &str, shift: bool, ctrl: bool| search::handles(ctx.get(), text, shift, ctrl)));
        }
        {
            let to = Self::send(st);
            ui.on_dismissed(move || to(Box::new(W::Dismissed)));
        }
        {
            let to = Self::send(st);
            ui.on_closed(move || to(Box::new(W::Closed)));
        }
        // the assistant's bar and rows (centre mode)
        {
            let to = Self::send(st);
            ui.on_asst_key(move |k| to(Box::new(W::AsstKey(k.to_string()))));
            let to = Self::send(st);
            ui.on_asst_edited(move |t| to(Box::new(W::AsstDraft(t.to_string()))));
            let to = Self::send(st);
            ui.on_asst_act(move |w, x| to(Box::new(W::AsstAct(w.to_string(), x.to_string()))));
            let to = Self::send(st);
            ui.on_asst_pick(move |i| to(Box::new(W::AsstPick(i))));
            ui.set_asst_steps(self.asst.steps.model());
            ui.set_asst_rows(self.asst.rows.model());
            ui.set_asst_msgs(self.asst.msgs.model());
            ui.set_asst_wave(self.asst.wave_rows.model());
        }
        ui.show().expect("show spotlight");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: output.into(), surface, ui, view: view.clone(), a11y, glass_sent: String::new() });
        self.search.attach(st, Some(view as Rc<dyn View>));
        // (Expand's window grows from the web panel's place on this screen)
        self.search.set_screen(output);
        true
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        let output = screen.or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        if !self.window(st, &output) {
            return;
        }
        self.open = true;
        self.search.activate(st);
        let w = self.win.as_ref().unwrap();
        // (a fresh Search: not flying, no hold yet)
        w.ui.set_fly(false);
        w.ui.global::<ui::SearchState>().set_holding(false);
        self.asst.flying = false;
        w.view.open();
        w.view.set_list_y(0.0);
        w.ui.set_shown(true);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        w.surface.show(0, 0);
        // (Super+Space went down just before: its hold fills now)
        if self.hold.opened(now_ms()) {
            self.start_fill(st);
        }
        // (the assistant open in the centre: it's drawn here)
        self.asst_sync(st);
    }

    /// Super+Space down: Search opens (Panels), and the hold starts
    fn hold_down(&mut self, st: &mut State) {
        if self.asst.ai || self.asst.flying {
            return;
        }
        if self.hold.press(now_ms(), self.open) {
            self.start_fill(st);
        }
    }

    /// The hold starts (option G, search.slint HoldG): the field's rim glows
    /// up with it, and inside it the edge light's own pattern (the style
    /// chosen) spreads from the centre, drawn here at the field's size each
    /// frame; the menu bar's light window is made ahead for the ripple. Its
    /// end, still held, is the assistant
    fn start_fill(&mut self, st: &State) {
        use tessera_core::edgefx::{hold, Fx, Style};
        let Some(w) = &self.win else { return };
        let left = self.hold.left(now_ms());
        w.ui.global::<ui::SearchState>().set_hold_time(left as i64);
        w.ui.global::<ui::SearchState>().set_holding(true);
        let to = Self::send(st);
        self.hold_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(left.max(1)), move || to(Box::new(W::HoldDone)));
        // the light: the style, where it goes, the motion settings
        let cfg = &st.shell.cfg;
        let style = Style::chosen(cfg["circle"]["glow"].as_str().unwrap_or(""));
        let reach = hold::Reach::from_cfg(cfg["assistant"]["light"].as_str().unwrap_or("full"));
        let reduce = st.shell.look.reduce_motion;
        let ms = tessera_core::edgefx::assist::ripple_ms(std::env::var("TESSERA_ASSIST_RIPPLE_MS").ok().as_deref(), false);
        let plan = hold::plan(style, reach, reduce, tessera_core::saver::on(), ms);
        let (gx, gy, gw) = (w.ui.get_search_g_x(), w.ui.get_search_g_top(), w.ui.get_search_g_w());
        let origin = (gx + gw / 2.0, gy + 28.0);
        let th = w.ui.global::<ui::Theme>();
        let pal = th.get_material().then(|| [th.get_m3_primary(), th.get_m3_tertiary(), th.get_m3_secondary(), th.get_m3_primary().mix(&th.get_m3_tertiary(), 0.5)]);
        let ss = w.ui.global::<ui::SearchState>();
        ss.set_hold_inner(plan.inner);
        ss.set_hold_bloom(!reduce && hold::inner_style(style).is_none());
        let fx = plan.inner.then(|| {
            let mut fx = Fx::default();
            fx.palette(pal);
            fx.setup_units(style, gw.max(56.0), 56.0, gw.max(56.0) / 2.0, 28.0, hold::FIELD_UNIT);
            fx
        });
        let reach_t = fx.as_ref().map_or(0.5, |f| f.reach_t());
        // (the island's ripple in the style's colours)
        let (c1, c2) = match pal {
            Some(p) => (p[0], p[1]),
            None => (slint::Color::from_rgb_u8(0x3d, 0x82, 0xff), slint::Color::from_rgb_u8(0xa4, 0x63, 0xff)),
        };
        w.ui.set_ripple_c1(c1);
        w.ui.set_ripple_c2(c2);
        if reach == hold::Reach::Screen {
            let _ = st.tx.send(tessera_core::Msg::Part("menubar", Box::new(serde_json::json!({"assistantRipple": {"stage": "ready", "screen": w.output, "x": origin.0, "y": origin.1, "still": reduce}}))));
        }
        let output = w.output.clone();
        self.hold_g = Some(HoldG { fx, reach: reach_t, w: gw, style, t0: std::time::Instant::now(), hold_ms: left.max(1), plan, to: reach, origin, output, reduce });
        self.hold_frame();
        if plan.inner {
            let to = Self::send(st);
            self.hold_tick.start(slint::TimerMode::Repeated, Duration::from_millis(16), move || to(Box::new(W::HoldTick)));
        }
    }

    /// The hold's light inside the field now: the style's opening run by
    /// the hold's progress (edgefx::hold::inner_t)
    fn hold_frame(&mut self) {
        let (Some(g), Some(w)) = (&mut self.hold_g, &self.win) else { return };
        // (the field's width now: Search opening, it grows to it)
        let gw = w.ui.get_search_g_w();
        if (gw - g.w).abs() > 1.0 && gw > 56.0 {
            if let Some(fx) = &mut g.fx {
                fx.setup_units(g.style, gw, 56.0, gw / 2.0, 28.0, tessera_core::edgefx::hold::FIELD_UNIT);
                g.reach = fx.reach_t();
            }
            g.w = gw;
        }
        let Some(fx) = &g.fx else { return };
        let p = g.t0.elapsed().as_millis() as f32 / g.hold_ms as f32;
        let (soft, dots) = fx.frame(tessera_core::edgefx::hold::inner_t(p, g.reach), tessera_core::edgefx::SPREAD);
        let ss = w.ui.global::<ui::SearchState>();
        ss.set_hold_soft(slint::Image::from_rgba8_premultiplied(soft));
        ss.set_hold_dots(dots.map(slint::Image::from_rgba8_premultiplied).unwrap_or_default());
    }

    /// The hold over (let go, done, closed): its pictures stop
    fn hold_stop(&mut self) {
        self.hold_tick.stop();
    }

    /// The key let go: before the fill's end, Search stays as it is; the
    /// rim and the inner light fade out (160 ms), the light made ahead goes
    fn hold_up(&mut self, st: &State) {
        if self.hold.release() {
            self.hold_timer.stop();
            self.hold_stop();
            if let Some(w) = &self.win {
                w.ui.global::<ui::SearchState>().set_holding(false);
            }
            if let Some(g) = self.hold_g.take() {
                if g.to == tessera_core::edgefx::hold::Reach::Screen {
                    let _ = st.tx.send(tessera_core::Msg::Part("menubar", Box::new(serde_json::json!({"assistantRipple": {"stage": "cancel"}}))));
                }
            }
        }
    }

    /// Held to the end: the assistant, always in the centre: the field
    /// becomes its bar in place, ready to type into at once, and the light
    /// breaks out of it as one ripple (option G): round the screen, the menu
    /// bar's light window draws the style's opening from the field's centre
    /// and lands as the edge light; to the island, an outline travels up to
    /// its place and the island glows; off, nothing past the field.
    fn hold_done(&mut self, st: &mut State) {
        use tessera_core::edgefx::hold::Reach;
        if !self.hold.done() || !self.open {
            return;
        }
        self.hold_stop();
        let Some(w) = &self.win else { return };
        w.ui.global::<ui::SearchState>().set_holding(false);
        self.asst.ai = true;
        w.ui.set_ai(true);
        tessera_core::shell::ask("assistant.open", serde_json::json!(["hold"]));
        let Some(g) = self.hold_g.take() else { return };
        let ms = g.plan.ripple_ms;
        if g.to != Reach::Off {
            let _ = st.tx.send(tessera_core::Msg::Part("menubar", Box::new(serde_json::json!({"assistantRipple": {"stage": "go", "screen": g.output, "x": g.origin.0, "y": g.origin.1, "ms": ms, "still": g.reduce}}))));
        }
        if g.plan.ripple_island {
            w.ui.set_ripple_time(ms as i64);
            w.ui.set_ripple_n(w.ui.get_ripple_n() + 1);
        }
        eprintln!("tessera-ui: spotlight: Super+Space held: the assistant (centre; light {:?}, ripple {ms} ms)", g.to);
    }

    fn asst_state(st: &State) -> serde_json::Value {
        st.shell.get::<ShellState>().map(|s| s.get("assistant").clone()).unwrap_or_default()
    }

    /// The host's state `assistant` (centre mode): drawn here, or this
    /// window closes with it
    fn asst_sync(&mut self, st: &mut State) {
        let a = Self::asst_state(st);
        let stage = a["stage"].as_str().unwrap_or("").to_string();
        let centre = asst::mode_of(&a) == "centre";
        if centre && !stage.is_empty() && self.open && !self.asst.ai && !self.asst.flying {
            // (opened by its shortcut, by voice, or from Settings: the field becomes its bar)
            self.asst.ai = true;
            if let Some(w) = &self.win {
                w.ui.set_ai(true);
            }
        }
        if !self.asst.ai {
            return;
        }
        if !self.asst.logo_timer.running() {
            self.logo_start(st);
        }
        // (pinned to the island, by its button or because it acted: the
        // conversation flies there, the existing centre-to-island morph; this
        // closes as it lands)
        if !centre && !stage.is_empty() {
            self.fly_to_island(st);
            return;
        }
        // (it acts on the desktop: it moves into the island, pinned, and stays open there)
        if self.asst.mover.check(&a) {
            eprintln!("tessera-ui: spotlight: the assistant acted: into the island");
            tessera_core::shell::ask("assistant.pin", serde_json::json!([]));
        }
        if stage.is_empty() {
            // (closed elsewhere: Esc anywhere, its ✕, a row that opens elsewhere)
            if self.asst.stage.is_empty() {
                // (asked for, not open yet: it opens in a moment)
                return;
            }
            self.asst.ai = false;
            self.asst.stage.clear();
            self.close(true);
            return;
        }
        if stage != self.asst.stage {
            // (the composer keeps what's typed until it's sent: the draft too)
            self.asst.sel = -1;
            self.asst.stage = stage;
        }
        self.asst_rows(&a);
        self.asst.steps.set(asst_steps(&a));
        if !asst::speaking(&a) {
            self.asst.spoken.clear();
        }
        self.asst.msgs.set(asst_msgs(&a, &self.asst.spoken));
        if a["stage"].as_str() != Some("listening") && !asst::speaking(&a) {
            if let Some(w) = self.asst.wave.as_mut() {
                w.clear();
                self.asst.wave_rows.set(w.bars());
            }
        }
        if let Some(w) = &self.win {
            w.ui.set_asst(asst_view(&a, true));
            w.ui.set_asst_sel(self.asst.sel);
        }
    }

    /// Into the island (pinned, or it acted): Search's place docks at the
    /// island's (the top of this screen, in the middle, the island chat's
    /// width), the centre fading as it lands; then this closes
    fn fly_to_island(&mut self, st: &mut State) {
        if self.asst.flying {
            return;
        }
        self.asst.ai = false;
        self.asst.stage.clear();
        if self.win.is_none() {
            self.close(true);
            return;
        }
        let w = self.win.as_ref().unwrap();
        let (sw, _) = w.surface.logical_size();
        let iw = 480f32.min(sw as f32 - 32.0).max(200.0);
        w.ui.set_fly_w(iw);
        w.ui.set_fly_x(((sw as f32 - iw) / 2.0).round());
        w.ui.set_fly_y(3.0);
        w.ui.set_fly(true);
        self.asst.flying = true;
        let to = Self::send(st);
        let ms = if st.shell.look.reduce_motion { 1 } else { 340 };
        self.fly_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), move || to(Box::new(W::FlyDone)));
        eprintln!("tessera-ui: spotlight: the assistant flies into the island");
    }

    /// Tessera's icon: made for the chosen light style and look, then a
    /// frame every 40 ms while the assistant shows here (Reduce motion, or
    /// battery saver: one still frame)
    fn logo_start(&mut self, st: &State) {
        let Some(w) = &self.win else { return };
        let th = w.ui.global::<ui::Theme>();
        let style = tessera_core::edgefx::Style::chosen(st.shell.cfg["circle"]["glow"].as_str().unwrap_or(""));
        let material = th.get_material();
        let key = format!("{style:?}{material}{:?}", th.get_m3_primary());
        if self.asst.logo.is_none() || self.asst.logo_for != key {
            let pal = material.then(|| [th.get_m3_primary(), th.get_m3_tertiary(), th.get_m3_secondary(), th.get_m3_primary().mix(&th.get_m3_tertiary(), 0.5)]);
            self.asst.logo = Some(tessera_core::assistant_logo::LogoAnim::new(tessera_core::assistant_logo::LogoFx::new(style, pal)));
            self.asst.logo_for = key;
        }
        let still = st.shell.look.reduce_motion || tessera_core::saver::on();
        if let Some(l) = self.asst.logo.as_mut() {
            l.restart();
            w.ui.set_asst_logo(if still { l.still() } else { l.tick("idle", 0.0) });
        }
        if !still && !self.asst.logo_timer.running() {
            let to = Self::send(st);
            self.asst.logo_timer.start(slint::TimerMode::Repeated, Duration::from_millis(40), move || to(Box::new(W::LogoTick)));
        }
    }

    fn logo_tick(&mut self, st: &State) {
        if !(self.asst.ai || self.asst.flying) || !self.open {
            self.asst.logo_timer.stop();
            return;
        }
        let a = Self::asst_state(st);
        let mode = asst::voice_mode(&a);
        let level = if matches!(mode, "listening" | "speaking") { self.asst.level } else { 0.0 };
        if let (Some(l), Some(w)) = (self.asst.logo.as_mut(), &self.win) {
            w.ui.set_asst_logo(l.tick(mode, level));
        }
    }

    /// The voice's level (listening) or the answer's (read aloud): the orb, the mic, the waveform
    fn asst_level(&mut self, l: f32) {
        self.asst.level = l.clamp(0.0, 1.0);
        let w = self.asst.wave.get_or_insert_with(|| asst::LevelBars::new(16));
        w.push(l);
        self.asst.wave_rows.set(w.bars());
        if let Some(win) = &self.win {
            win.ui.set_asst_level(l);
        }
    }

    /// The rows for the state and the words typed (an app's icon looked up once by name)
    fn asst_rows(&mut self, a: &serde_json::Value) {
        // (the home's: what you type offers suggestions and "Search in apps"; a chat has none)
        let rows = asst::home_rows(a, &self.asst.draft);
        let icons = &mut self.asst.icons;
        let drawn = asst_rows(&rows, |name| icons.entry(name.to_string()).or_insert_with(|| tessera_core::icon_theme::find(name, None).and_then(|p| slint::Image::load_from_path(&p).ok())).clone());
        if self.asst.sel >= rows.len() as i32 {
            self.asst.sel = -1;
        }
        self.asst.panel = rows;
        self.asst.rows.set(drawn);
    }

    /// A row run (Enter on it, or a click)
    fn asst_run(&mut self, st: &State, i: usize) {
        let Some(r) = self.asst.panel.get(i) else { return };
        let a = Self::asst_state(st);
        let busy = a["setup"]["installing"].as_bool().unwrap_or(false) || a["setup"]["pulling"].as_str().is_some_and(|p| !p.is_empty());
        if let Some((call, args)) = asst::run_call(r, &self.asst.draft, busy) {
            tessera_core::shell::ask(&call, args);
        }
    }

    fn asst_message(&mut self, st: &mut State, m: W) {
        match m {
            W::AsstKey(k) => {
                let selectable: Vec<bool> = self.asst.panel.iter().map(|r| r.selectable()).collect();
                match asst::nav(&selectable, self.asst.sel, &k) {
                    Nav::Move(i) => {
                        self.asst.sel = i;
                        if let Some(w) = &self.win {
                            w.ui.set_asst_sel(i);
                        }
                    }
                    Nav::Run(i) => self.asst_run(st, i),
                    Nav::Ask => {
                        // (the composer's Enter, at any stage: no Follow-up any more)
                        if let Some((call, args)) = asst::send_call(&self.asst.draft, "centre") {
                            tessera_core::shell::ask(&call, args);
                        }
                    }
                    Nav::Close => tessera_core::shell::ask("assistant.close", serde_json::json!([])),
                    Nav::None => {}
                }
            }
            W::AsstDraft(text) => {
                if text != self.asst.draft {
                    self.asst.draft = text.clone();
                    self.asst.sel = -1;
                    let a = Self::asst_state(st);
                    self.asst_rows(&a);
                    if let Some(w) = &self.win {
                        w.ui.set_asst_sel(-1);
                    }
                    tessera_core::shell::ask("assistant.draft", serde_json::json!([text]));
                }
            }
            W::AsstAct(w, x) => {
                // (Show more and the island's fold: nothing for the host; the centre grows by itself)
                if asst::local_act(&w) {
                    return;
                }
                // (a reply's Copy: its words, here)
                if w == "copyText" {
                    if !x.is_empty() {
                        tessera_core::util::pipe_to(&["wl-copy"], x.into_bytes());
                    }
                    return;
                }
                // (Read aloud: that reply's words, else the answer's)
                let x = if w == "speak" && x.is_empty() { Self::asst_state(st)["answer"].as_str().unwrap_or("").to_string() } else { x };
                if w == "speak" {
                    self.asst.spoken = x.clone();
                }
                let (call, args) = asst::call_for(&w, &x);
                tessera_core::shell::ask(&call, args);
            }
            W::AsstPick(i) => {
                if let Ok(i) = usize::try_from(i) {
                    self.asst_run(st, i);
                }
            }
            _ => {}
        }
    }

    /// Close it (`tell`: it closed itself, so the shell's Panels follows)
    fn close(&mut self, tell: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        self.hold = Hold::default();
        self.hold_timer.stop();
        self.hold_stop();
        self.hold_g = None;
        // (the assistant in it closes with it: a click outside, Esc, the keyboard gone elsewhere)
        if self.asst.ai {
            self.asst.ai = false;
            self.asst.stage.clear();
            tessera_core::shell::ask("assistant.close", serde_json::json!([]));
        }
        self.search.deactivate();
        if let Some(w) = &self.win {
            w.ui.set_shown(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.layer.commit();
            // (closed before its first frame: it never moved, so no closing
            // animation will call closed(); it stayed mapped, an invisible
            // layer taking every click)
            if w.ui.get_openness() <= 0.001 {
                w.surface.hide();
                w.ui.set_ai(false);
            }
        }
        if tell {
            crate::shell::closed(NAME);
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
            // (Search as it was, for the next time)
            w.ui.set_ai(false);
            w.ui.set_fly(false);
            w.ui.global::<ui::SearchState>().set_holding(false);
        }
        self.asst.flying = false;
    }

    /// Search closed itself (a row run, Esc, a link opened)
    fn after_search(&mut self) {
        if self.search.take_done() {
            self.close(true);
        }
    }
}

impl Part for Spotlight {
    // (the window it keeps while closed, made ahead and left unmapped)
    fn prewarm(&mut self, st: &mut State) {
        let Some(out) = st.likely_output() else { return };
        if self.win.is_none() && !self.open && self.window(st, &out) {
            if let Some(w) = &self.win {
                w.surface.hide();
            }
        }
    }

    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        self.search.start(st);
        let to = Self::send(st);
        self.prep.start(slint::TimerMode::SingleShot, Duration::from_millis(1500), move || to(Box::new(W::Prepare)));
    }

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => {
                self.open(st, cmd.screen.clone());
                // (with text typed in: `panels.search`, `tessera-ui ipc call panels search "…"`)
                if self.open {
                    if let Some(q) = cmd.args["query"].as_str().filter(|q| !q.is_empty()) {
                        if let Some(w) = &self.win {
                            w.view.set_text_end(q);
                        }
                        self.search.edited(st, q.to_string());
                    }
                }
            }
            "close" => self.close(false),
            // Super+Space down, and let go (host-shell shortcuts.rs)
            "hold" => self.hold_down(st),
            "holdUp" => self.hold_up(st),
            _ => {}
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        if let Some(w) = &mut self.win {
            if look {
                st.shell.apply_theme(&w.ui.global::<ui::Theme>());
                w.glass_sent.clear();
            }
        }
        self.search.config_changed(st);
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.glass_sent.clear();
        }
        self.search.plugin_changed(st);
    }

    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<ShellState>() {
            self.asst_sync(st);
        }
        self.search.data(st, what);
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // A line from the shell: its rows for a query, the AI's progress
        let msg = match msg.downcast::<serde_json::Value>() {
            Ok(v) => {
                // (the voice's or the answer's level, from the menu bar: the centre's orb)
                // (and voice commands' level, host voice.rs: voice2, EVENTS.md "Voice")
                if let Some(l) = v.get("assistantLevel").or_else(|| v.get("voiceLevel")).and_then(|l| l.as_f64()) {
                    self.asst_level(l as f32);
                    return;
                }
                // (the sandbox's demo, host assistant `demo type|key`: words into the
                // composer as if typed, a key as if pressed; wtype can't: its
                // first key lands as Escape there)
                if let Some(t) = v.get("assistantType").and_then(|t| t.as_str()) {
                    if let Some(w) = &self.win {
                        w.ui.invoke_asst_type(t.into());
                    }
                    return;
                }
                if let Some(k) = v.get("assistantKey").and_then(|t| t.as_str()) {
                    let k = k.to_string();
                    self.asst_message(st, W::AsstKey(k));
                    return;
                }
                // (ai-brain's "acted on the desktop", as an event: EVENTS.md "Chat UI")
                if v["assist"]["kind"].as_str() == Some("acted") {
                    let a = Self::asst_state(st);
                    if self.asst.ai && self.asst.mover.event(&a, v["assist"]["run"].as_u64().unwrap_or(0)) {
                        tessera_core::shell::ask("assistant.pin", serde_json::json!([]));
                    }
                    return;
                }
                // (the words so far as you speak: for the composer, chat-ui's to show)
                if v.get("voicePartial").is_some() {
                    return;
                }
                self.search.shell_line(st, &v);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<search::Msg>() {
            Ok(m) => {
                self.search.message(st, *m);
                self.after_search();
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<W>() else { return };
        match *m {
            W::Dismissed => self.close(true),
            W::Closed => self.closed(st),
            W::HoldDone => self.hold_done(st),
            W::HoldTick => self.hold_frame(),
            W::FlyDone => {
                // (landed in the island: Search closes behind it)
                if self.asst.flying {
                    self.close(true);
                }
            }
            m @ (W::AsstKey(_) | W::AsstDraft(_) | W::AsstAct(..) | W::AsstPick(_)) => self.asst_message(st, m),
            W::LogoTick => self.logo_tick(st),
            W::Prepare => {
                // (made, then hidden at once: left shown, its full-screen
                // layer took every click on that screen)
                if self.win.is_none() && !self.open {
                    if let Some(o) = st.outputs_now().first().map(|o| o.1.clone()) {
                        if self.window(st, &o) {
                            if let Some(w) = &self.win {
                                w.surface.hide();
                            }
                        }
                    }
                }
            }
        }
    }

    fn keyboard_left(&mut self, _st: &mut State, s: &Rc<Surface>) {
        // (flying into the island: the app it opened takes the keyboard; it lands first)
        if self.asst.flying {
            return;
        }
        if self.open && self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.close(true);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let was = self.open;
            self.close(was);
            let w = self.win.take().unwrap();
            self.search.attach(st, None);
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            let name = s.output.clone();
            self.output_removed(st, &name);
        }
    }

    /// Glass: the field's and the results' glass for the plugin, as they
    /// move; the accessibility tree
    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !w.surface.mapped.get() || !st.shell.plugin || st.shell.look.material {
            return;
        }
        let o = w.ui.get_openness().clamp(0.0, 1.0);
        let shapes = if w.ui.get_asst_on() {
            // (the assistant in the centre: one container, one glass shape, Search's corners)
            vec![tessera_core::theme::glass_shape(&st.shell.look, w.ui.get_asst_x(), w.ui.get_asst_y(), w.ui.get_asst_w(), w.ui.get_asst_h(), 28.0, o * w.ui.get_fly_o(), 1.0)]
        } else {
            // (flying into the island: its glass fades as it lands)
            let fade = w.ui.get_fly_o();
            let mut s = search::glass_shapes(&*w.view, &st.shell.look);
            for g in &mut s {
                g[17] *= fade;
            }
            s
        };
        let key = tessera_core::theme::glass_key(&shapes);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, if o > 0.002 { &shapes } else { &[] });
            w.glass_sent = key;
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    fn stats(&self) {
        if let Some(w) = &self.win {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report("spotlight"));
        }
    }

    fn quit(&mut self, _: &mut State) {
        self.search.quit();
        if let Some(w) = &self.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_centres_home_changes_in_place() {
        use slint::Model;
        let state = |starter: &str| {
            serde_json::json!({"stage": "typing", "home": {"starters": [{"id": "a", "title": starter, "icon": "globe"}], "recent": [{"i": 0, "question": "q", "answer": "a"}]},
                "models": [{"key": "local:x", "name": "x", "local": true, "chosen": true}]})
        };
        let a = asst_view(&state("One"), true);
        let b = asst_view(&state("One"), true);
        // (the same models: nothing is made again under the pointer)
        assert!(a == b);
        let c = asst_view(&state("Two"), true);
        assert!(c.starters == a.starters && c.recent == a.recent && c.models == a.models);
        assert_eq!(c.starters.row_data(0).unwrap().title, "Two");
        assert_eq!(asst_view(&serde_json::json!({"stage": "typing"}), true).starters.row_count(), 0);
    }

    #[test]
    fn a_tap_is_search_a_hold_is_the_assistant() {
        // (pressed with Search closed: Panels opens it a moment later, and the fill starts then)
        let mut h = Hold::default();
        assert!(!h.press(1000, false));
        assert!(h.opened(1030));
        assert_eq!(h.left(1030), HOLD_MS - 30);
        // let go early: Search stays
        assert!(h.release());
        assert_eq!(h, Hold::default());
        assert!(!h.done(), "the fill's end after a release is nothing");
        // held to the end: the assistant
        let mut h = Hold::default();
        h.press(2000, false);
        h.opened(2010);
        assert_eq!(h.left(2000 + HOLD_MS as u128 + 50), 0);
        assert!(h.done());
        assert!(!h.done(), "once");
        // (a release with nothing held, every Space typed anywhere: nothing)
        let mut h = Hold::default();
        assert!(!h.release());
        // (Search opened long after the press, by something else: no fill)
        let mut h = Hold::default();
        h.press(0, false);
        assert!(!h.opened(5000));
        assert!(!h.done());
        // (already open when pressed: it fills at once)
        let mut h = Hold::default();
        assert!(h.press(10, true));
        assert!(!h.opened(20), "a second start");
        assert!(h.done());
    }

    #[test]
    fn the_hold_is_800_ms_and_a_tap_is_shorter() {
        assert_eq!(HOLD_MS, 800);
        // (the sandbox's slower hold aside, the hold is HOLD_MS)
        if std::env::var("TESSERA_ASSIST_HOLD_MS").is_err() {
            assert_eq!(hold_ms(), 800);
        }
        // the old 450 ms is now a tap: let go then, Search stays
        let mut h = Hold::default();
        assert!(h.press(0, true));
        assert_eq!(h.left(450), hold_ms() - 450);
        assert!(h.left(450) > 0, "450 ms is not yet a hold");
        assert!(h.release(), "let go before the end: a tap, Search stays");
        assert!(!h.done());
        // held a moment past 800 ms: the assistant
        let mut h = Hold::default();
        h.press(0, true);
        assert_eq!(h.left(hold_ms() as u128), 0);
        assert!(h.done());
        // just short of it: still a tap
        let mut h = Hold::default();
        h.press(0, true);
        assert_eq!(h.left(hold_ms() as u128 - 1), 1);
        assert!(h.release());
    }

    #[test]
    fn the_hold_ripples_about_half_a_second() {
        use tessera_core::edgefx::assist::{ripple_ms, RIPPLE_SHORT_MS};
        assert_eq!(ripple_ms(None, false), 500);
        assert_eq!(ripple_ms(None, true), RIPPLE_SHORT_MS);
    }
}
