//! The welcome card and the tour's card (rust.surfaces: welcome): one card,
//! start to finish (29 Nov, second design).
//!
//! Over the desktop, blurred (Glass: the glass plugin's blur; without it a
//! tint over Hyprland's blur; Material a scrim in its tone), one card the
//! size of Settings: hello, the look and light or dark (picked here; a look
//! switch restarts the shell and the card comes back at this step), a
//! wallpaper, What Tessera offers (categories on the left, a clip of the
//! real shell on the right), then Start using or Take a tour. The tour goes
//! on in the same card (host shell tour.rs, the shell's state `tour`): each
//! task's card, then Try it shrinks it up into the island, which guides the
//! task on the real desktop with no blur; the task done, the card grows back
//! out of the island for the next. The end: the blur shrinks into the card,
//! the Badge assembles over Start using Tessera, and it fades out.
//!
//! The card is on the overlay layer and has the keyboard while it's up;
//! there's no window at all while a task runs. The way out from anywhere:
//! Esc three times, Super+Esc (host shortcuts.rs), `ipc call tour escape`.
//! This part never changes the system: every choice is asked of the shell
//! (flow.rs's `Ask`, bridges.rs; the tour's buttons are `tour.act`).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

#[allow(unused_imports)]
use tessera_core::*;

pub use tessera_core::clip;
pub mod flow;
pub mod intro;
pub mod scene;

use flow::{Flow, Wall, OFFERS};
use scene::Scene;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::any::{Any, TypeId};
use std::rc::Rc;
use tessera_core::services::bridge::ShellState;
use tessera_core::shell::{self, Part};
use tessera_core::surfaces::kit::{hex, hm_short};
use tessera_core::wayland::{Spec, State, Surface};
use tessera_core::{picture, wallpaper};
tessera_core::gl_fn!(ui);

const NAME: &str = "welcome";
/// (tessera:…: Hyprland blurs it behind a Material scrim, rules.lua; the
/// glass plugin draws the Glass blur itself)
const NS: &str = "tessera:welcome";

struct ShellAsk;
impl flow::Ask for ShellAsk {
    fn ask(&mut self, call: &'static str, args: Value) {
        match call {
            "welcome.mode" | "welcome.wall" | "welcome.pick" | "welcome.later" | "welcome.finish" | "welcome.look" | "welcome.failed" => shell::ask(call, args),
            _ => {}
        }
    }
}

enum Msg {
    Next,
    Back,
    Later,
    Look(String),
    Mode(String),
    Wall(i32),
    Own,
    Offer(i32),
    Choose(bool),
    TourAct(String),
    EndGo,
    Escape,
    /// the card is up in the island now (Try it): the window goes
    Docked,
    Closed,
    Clock,
    Picture(u64, String, Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>>),
    Seed(u64, String),
    ClipFrame(u64, clip::Frame),
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Welcome,
    a11y: Option<tessera_core::a11y::A11y>,
    settled: bool,
    glass_sent: String,
    /// told the tour the card is on screen
    acked: bool,
}

#[derive(Default)]
pub struct Welcome {
    win: Option<Win>,
    flow: Option<Flow>,
    /// the welcome's steps are in the card
    card: bool,
    /// Take a tour pressed: the welcome's page stays until the tour's first card comes
    handoff: bool,
    walls: Vec<Wall>,
    gen: u64,
    clock: Option<slint::Timer>,
    showing: String,
    /// the tour's card as the shell's state says it
    scene: Scene,
    /// Start using or Set up later: the end begun here, its line
    local_end: Option<String>,
    /// the card is shrinking into the island
    docking: bool,
    /// the end card was put away; the state still says the end until it hears so
    gone: bool,
    clip_key: String,
    /// the wallpaper's own colour as last measured (Glass: `pictures`)
    wall_seed: Option<String>,
    clip_gen: u64,
    player: Option<clip::Player>,
    /// the intro's variant (welcome.intro: one per person) and its dots' timer
    intro: intro::Variant,
    intro_timer: Option<slint::Timer>,
}

fn mini_colors(seed: &str, dark: bool, style: &str) -> ui::MiniColors {
    let roles = tessera_core::theme::material_roles(seed, dark, style);
    let r = |k: &str| hex(roles.iter().find(|(n, _)| n == k).map_or("#808080", |(_, v)| v.as_str()));
    ui::MiniColors {
        primary: r("primary"),
        primary_container: r("primaryContainer"),
        on_primary_container: r("onPrimaryContainer"),
        secondary_container: r("secondaryContainer"),
        tertiary: r("tertiary"),
        tertiary_container: r("tertiaryContainer"),
        surface_container: r("surfaceContainer"),
        surface_container_high: r("surfaceContainerHigh"),
        surface_container_highest: r("surfaceContainerHighest"),
        on_surface: r("onSurface"),
        on_surface_variant: r("onSurfaceVariant"),
    }
}

/// The card fades out; once it has, `Closed` (a timer: a changed callback on
/// the animated opacity sees its end value at once, and the window went
/// before the fade was seen)
fn hide(w: &Win, st: &State) {
    w.ui.set_shown(false);
    let ms = if w.ui.get_still() { 200 } else { 460 };
    let tx = st.tx.clone();
    slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || {
        let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::Closed)));
    });
}

impl Welcome {
    /// The card is wanted: the welcome's steps, the tour's card, the end
    fn wanted(&self) -> bool {
        self.card || self.scene.card || self.local_end.is_some()
    }

    fn ending(&self) -> Option<String> {
        self.local_end.clone().or_else(|| self.scene.end.clone())
    }

    fn sync(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        ui.set_card_on(self.card);
        if let Some(f) = &self.flow {
            ui.set_step(f.step as i32);
            ui.set_title_text(f.title().into());
            ui.set_help(f.help().into());
            ui.set_look(f.look.clone().into());
            ui.set_material_available(f.material_available);
            ui.set_offer(f.offer as i32);
            let o = f.offer_now();
            ui.set_offer_title(o.name.into());
            ui.set_offer_text(tessera_core::mainkey::worded(o.text).into());
            let (at, n) = f.place();
            ui.set_step_at(at as i32);
            ui.set_intro_update(f.update);
            ui.set_step_count(n as i32);
            // (What Tessera offers, or What's new: the list for the step)
            let list = f.offers();
            if ui.get_offers().row_count() != list.len() || ui.get_offers().row_data(0).is_some_and(|r| r.name != list[0].name) {
                let offers: Vec<ui::WOffer> = list.iter().map(|o| ui::WOffer { name: o.name.into(), glyph: tessera_core::icons::glyph(o.glyph).into() }).collect();
                ui.set_offers(ModelRc::new(VecModel::from(offers)));
            }
        }
        ui.set_mode(flow::mode(&st.shell.cfg).into());
        let own = flow::own_wall(&st.shell.cfg, &self.walls);
        ui.set_own_selected(own);
        let model = ui.get_walls();
        for (i, wall) in self.walls.iter().enumerate() {
            if let Some(mut row) = model.row_data(i) {
                let sel = flow::is_wall(&st.shell.cfg, wall);
                if row.selected != sel {
                    row.selected = sel;
                    model.set_row_data(i, row);
                }
            }
        }
        // the tour's card (not while the welcome's own steps show)
        let s = &self.scene;
        // (while it shrinks into the island the card keeps the page it had)
        let tour = !self.card && (s.card || self.docking) && s.end.is_none() && self.local_end.is_none();
        ui.set_tour_on(tour);
        if tour && s.card {
            ui.set_tour_stage(s.stage.clone().into());
            ui.set_tour_title(s.title.clone().into());
            ui.set_tour_text(s.text.clone().into());
            let keys: Vec<slint::SharedString> = s.keys.iter().map(Into::into).collect();
            ui.set_tour_keys(ModelRc::new(VecModel::from(keys)));
            let tips: Vec<ui::WTip> = s.tips.iter().map(|(a, r)| ui::WTip { act: a.into(), result: r.into() }).collect();
            ui.set_tour_tips(ModelRc::new(VecModel::from(tips)));
            ui.set_tour_extra(s.extra);
            ui.set_tour_at(s.at);
            ui.set_tour_total(s.total);
        }
        ui.set_plugin_glass(st.shell.plugin && !st.shell.look.material);
        // (the end card's small link: the extras, once the tour is done)
        ui.set_tour_more(s.more && self.local_end.is_none());
        let end = self.ending();
        ui.set_ending(end.is_some());
        if let Some(l) = end {
            ui.set_end_line(l.into());
        }
        ui.set_still(flow::still(&st.shell.cfg) || s.still);
    }

    /// Decode what it shows (off the UI thread): the look previews' picture
    /// and the wallpapers' at their size
    fn pictures(&mut self, st: &State, scale: f32) {
        self.gen += 1;
        let gen = self.gen;
        let showing = wallpaper::showing_now(&st.shell.cfg, st.shell.look.material);
        self.showing = showing.clone();
        let own = flow::own_wall(&st.shell.cfg, &self.walls);
        let mut jobs: Vec<(String, String, u32, u32)> = vec![("mini".into(), showing.clone(), (360.0 * scale) as u32, (225.0 * scale) as u32)];
        if own {
            jobs.push(("own".into(), showing.clone(), 400, 224));
        }
        for (i, w) in self.walls.iter().enumerate() {
            if !w.preview.is_empty() {
                jobs.push((i.to_string(), w.preview.clone(), 400, 224));
            }
        }
        let tx = st.tx.clone();
        std::thread::spawn(move || {
            for (which, path, bw, bh) in jobs {
                let px = picture::decode(&path, bw.max(1), bh.max(1));
                if tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::Picture(gen, which, px)))).is_err() {
                    return;
                }
            }
        });
        let set = st.shell.cfg["appearance"]["materialSeed"].as_str().unwrap_or("wallpaper");
        let hexseed = set.len() == 7 && set.starts_with('#');
        if let Some(w) = &self.win {
            let look = &st.shell.look;
            let style = st.shell.cfg["appearance"]["materialStyle"].as_str().unwrap_or("tonalSpot");
            let seed = if look.material || hexseed { look.seed.clone() } else {
                // (the last one until this one is measured: light and dark
                // turned the Material preview purple for a moment)
                self.wall_seed.clone().unwrap_or_else(|| "#6750A4".into())
            };
            w.ui.set_mini(mini_colors(&seed, look.dark, style));
            if !look.material && !hexseed {
                let tx = st.tx.clone();
                std::thread::spawn(move || {
                    if let Some(s) = tessera_core::seed::from_picture(std::path::Path::new(&showing)) {
                        let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::Seed(gen, s))));
                    }
                });
            }
        }
    }

    /// The clip the card shows now: the offer picked, or the task's
    fn clip_id(&self) -> Option<&'static str> {
        if self.card {
            let f = self.flow.as_ref()?;
            return (f.step == flow::OFFERS_STEP || f.step == flow::NEWS_STEP).then(|| f.offer_now().id);
        }
        if self.scene.card && self.ending().is_none() && !self.docking {
            return self.scene.clip();
        }
        None
    }

    /// Plays the card's clip (clip.rs), decoded off the UI thread at its
    /// shown size in pixels; stopped as soon as it doesn't show
    fn load_clip(&mut self, st: &State) {
        let Some(id) = self.clip_id().filter(|_| self.win.is_some()) else {
            if self.player.take().is_some() {
                self.clip_key.clear();
            }
            return;
        };
        let Some(w) = &self.win else { return };
        // (a window just made has no size yet: the clip was decoded for the
        // smallest box and shown blurred; after_frame starts it)
        if w.surface.logical_size().0 <= 1 {
            self.player = None;
            self.clip_gen += 1;
            self.clip_key.clear();
            return;
        }
        let look = if st.shell.look.material { "material" } else { "glass" };
        let scale = w.surface.window().scale_factor().max(1.0);
        let size = clip::decode_size(w.ui.get_clip_w(), w.ui.get_clip_h(), scale);
        let still = flow::still(&st.shell.cfg);
        let key = format!("{look}/{id}/{size:?}/{still}");
        if key == self.clip_key {
            return;
        }
        self.clip_key = key;
        self.clip_gen += 1;
        self.player = None;
        w.ui.set_clip_ready(false);
        let Some(path) = clip::path_of(&tessera_core::env::root(), look, id) else { return };
        let (gen, tx) = (self.clip_gen, st.tx.clone());
        self.player = Some(clip::play(path, size, still, move |px| {
            let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::ClipFrame(gen, px))));
        }));
    }

    fn open(&mut self, st: &mut State, v: &Value) {
        if self.card {
            return;
        }
        let look = st.shell.cfg["appearance"]["look"].as_str().unwrap_or("glass").to_string();
        let step = v["step"].as_u64().unwrap_or(0) as usize;
        let avail = v["materialAvailable"].as_bool().unwrap_or(st.shell.look.material);
        // (someone updating to a new release: the intro, What's new, the choice)
        self.flow = Some(if v["update"].as_bool() == Some(true) { Flow::update(&look, avail) } else { Flow::at(&look, avail, step) });
        self.intro = intro::Variant::of(v["intro"].as_str().unwrap_or("")).unwrap_or(intro::Variant::J);
        self.card = true;
        self.gone = false;
        self.walls = flow::walls(v["tahoeDir"].as_str().unwrap_or(""), v["materialDir"].as_str().unwrap_or(""), st.shell.look.dark);
        let screen = v["screen"].as_str().unwrap_or("").to_string();
        let output = Some(screen).filter(|s| st.output_named(s).is_some()).or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        eprintln!("tessera-ui: welcome: the card opens at step {step} (intro {}{})", self.intro.id(), if v["update"].as_bool() == Some(true) { ", what's new" } else { "" });
        if let Some(o) = output {
            self.show_on(st, o, false);
        }
        // (no screen known yet, right after a restart, or between two: the
        // card waits for it, `output_added`; it was put away as seen, and a
        // new person who picked the other look never saw the rest; 24 Dec)
        if self.win.is_none() && st.outputs_now().is_empty() {
            eprintln!("tessera-ui: welcome: no screen yet: the card waits for one");
            return;
        }
        // (it couldn't come on screen: said, and put away as seen, never retried forever)
        if self.win.is_none() {
            eprintln!("tessera-ui: welcome: couldn't open the card (no screen): put away");
            self.card = false;
            shell::ask("welcome.failed", json!([]));
        }
    }

    /// The window on `output` (made anew there when it was on another);
    /// `from_island`: the card grows back down out of the island
    fn show_on(&mut self, st: &mut State, output: String, from_island: bool) {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            self.drop_win(st);
        }
        if self.win.is_none() {
            let Some(wl_output) = st.output_named(&output) else { return };
            let surface = st.prepare_surface(Spec {
                // (above everything, the island too: the card is the one thing to look at)
                layer: Layer::Overlay,
                namespace: NS,
                output: Some((&wl_output, &output)),
                anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                size: (0, 0),
                exclusive: -1,
                keyboard: KeyboardInteractivity::Exclusive,
                margin_left: 0,
            });
            let ui = ui::Welcome::new().expect("Welcome");
            st.shell.apply_theme(&ui.global::<ui::Theme>());
            ui.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
            let to = st.shell.sender(NAME);
            macro_rules! on {
                ($set:ident, $m:expr) => {{
                    let t = to.clone();
                    ui.$set(move || t(Box::new($m)));
                }};
            }
            on!(on_next, Msg::Next);
            on!(on_back, Msg::Back);
            on!(on_later, Msg::Later);
            on!(on_pick_own, Msg::Own);
            on!(on_closed, Msg::Closed);
            on!(on_end_go, Msg::EndGo);
            on!(on_escape_tour, Msg::Escape);
            on!(on_docked, Msg::Docked);
            let t = to.clone();
            ui.on_pick_look(move |l| t(Box::new(Msg::Look(l.to_string()))));
            let t = to.clone();
            ui.on_pick_mode(move |m| t(Box::new(Msg::Mode(m.to_string()))));
            let t = to.clone();
            ui.on_pick_wall(move |i| t(Box::new(Msg::Wall(i))));
            let t = to.clone();
            ui.on_pick_offer(move |i| t(Box::new(Msg::Offer(i))));
            let t = to.clone();
            ui.on_choose(move |tour| t(Box::new(Msg::Choose(tour))));
            let t = to.clone();
            ui.on_tour_act(move |w| t(Box::new(Msg::TourAct(w.to_string()))));
            ui.set_image_icon(gl("image"));
            ui.set_cookie(tessera_core::surfaces::shapes::outline("cookie9").into());
            ui.set_sunny(tessera_core::surfaces::shapes::outline("sunny").into());
            let offers: Vec<ui::WOffer> = OFFERS.iter().map(|o| ui::WOffer { name: o.name.into(), glyph: tessera_core::icons::glyph(o.glyph).into() }).collect();
            ui.set_offers(ModelRc::new(VecModel::from(offers)));
            // the intro: its mosaic, the badge, the dots' mask (intro.rs)
            let (sw, sh) = tessera_core::surfaces::kit::screen_named(st, &output).unwrap_or((1920.0, 1080.0));
            let stage = intro::Stage::new(sw as f32, sh as f32);
            let tiles: Vec<ui::IntroTile> = intro::tiles(stage, self.intro).iter().map(|t| ui::IntroTile { tx: t.tx, ty: t.ty, sx: t.sx, sy: t.sy, d0: t.d0, col: t.col as i32, g: t.g }).collect();
            ui.set_intro_tiles(ModelRc::new(VecModel::from(tiles)));
            ui.set_intro_variant(self.intro.id().into());
            let mode = if flow::still(&st.shell.cfg) { "still" } else if tessera_core::saver::on() { "short" } else { "full" };
            ui.set_intro_mode(mode.into());
            ui.set_badge_path(intro::badge_path(1.0).into());
            ui.set_hole_path(intro::badge_path(0.55).into());
            let (step, cols, rows) = intro::grid(stage);
            ui.set_intro_dots_w(cols as f32 * step);
            ui.set_intro_dots_h(rows as f32 * step);
            if mode == "full" {
                let scale = surface.window().scale_factor().max(1.0);
                let (mw, mh, m) = intro::mask(stage, scale);
                let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(mw as u32, mh as u32);
                buf.make_mut_bytes().copy_from_slice(&m);
                ui.set_intro_mask(slint::Image::from_rgba8(buf));
            }
            {
                // the intro's clock, a frame at a time while it plays, and the
                // ripple's dots (a tiny image a frame while it rolls out)
                let full = mode == "full";
                let weak = ui.as_weak();
                let t = slint::Timer::default();
                let mut shown = false;
                let start = std::time::Instant::now();
                t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(16), move || {
                    let Some(ui) = weak.upgrade() else { return };
                    let ms = start.elapsed().as_secs_f32() * 1000.0;
                    if ui.get_intro_up() && ms < 7600.0 {
                        ui.set_intro_time(ms);
                    }
                    let frame = if full && ui.get_intro_up() { intro::dots(stage, ui.get_intro_ms()) } else { None };
                    match frame {
                        Some((c, r, px)) => {
                            let mut b = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(c as u32, r as u32);
                            b.make_mut_bytes().copy_from_slice(&px);
                            ui.set_intro_dots(slint::Image::from_rgba8(b));
                            shown = true;
                        }
                        None if shown => {
                            ui.set_intro_dots(slint::Image::default());
                            shown = false;
                        }
                        None => {}
                    }
                });
                self.intro_timer = Some(t);
            }
            ui.set_badge(tessera_core::icons::glyph("circle-wavy").into());
            ui.set_check(tessera_core::icons::glyph("check").into());
            ui.set_tour_glyph(tessera_core::icons::glyph("hand-pointing").into());
            ui.set_start_glyph(tessera_core::icons::glyph("arrow-right").into());
            ui.show().expect("show welcome");
            let a11y = tessera_core::a11y::A11y::new(&surface, st.tx.clone());
            self.win = Some(Win { output: output.clone(), surface, ui, a11y, settled: false, glass_sent: String::new(), acked: false });
        }
        let w = self.win.as_mut().unwrap();
        let scale = w.surface.window().scale_factor().max(1.0);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        w.surface.show(0, 0);
        st.set_input_region(&w.surface, None);
        let walls: Vec<ui::WWall> = self.walls.iter().map(|x| ui::WWall { name: x.name.clone().into(), image: Default::default(), selected: false }).collect();
        w.ui.set_walls(ModelRc::new(VecModel::from(walls)));
        w.ui.set_clock(hm_short(&st.shell.cfg).into());
        if from_island {
            w.ui.invoke_from_island();
        }
        w.ui.set_shown(true);
        w.ui.invoke_focus_card();
        if self.card && self.clock.is_none() {
            let tx = st.tx.clone();
            let t = slint::Timer::default();
            t.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(30), move || {
                let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::Clock)));
            });
            self.clock = Some(t);
        }
        self.pictures(st, scale);
        self.sync(st);
        self.load_clip(st);
    }

    fn drop_win(&mut self, st: &mut State) {
        if let Some(w) = self.win.take() {
            tessera_core::services::hypr::Glass::clear_now(&w.output, NS);
            w.surface.hide();
            st.drop_surface(&w.surface);
        }
        self.clock = None;
        self.intro_timer = None;
        self.clip_key.clear();
        self.player = None;
        self.docking = false;
        self.gen += 1;
    }

    /// The shell's state `tour`: the tour's card up or into the island, the end
    fn follow_tour(&mut self, st: &mut State) {
        let Some(s) = st.shell.get::<ShellState>() else { return };
        let next = Scene::from_state(s.get("tour"));
        if self.gone {
            if next.card {
                return;
            }
            self.gone = false;
        }
        if next == self.scene {
            return;
        }
        let was = std::mem::replace(&mut self.scene, next);
        // Take a tour: the welcome's page gives way to the tour's first card
        if self.scene.card && self.handoff {
            self.handoff = false;
            self.card = false;
        }
        if self.scene.card && !was.card {
            // (back from the island after a task: the card grows down out of it)
            let from_island = was.guiding;
            eprintln!("tessera-ui: tour: the card comes {}", if from_island { "back out of the island" } else { "up" });
            // (always shown again, the window kept or made anew: a card left
            // shrunk at the island's spot was the gray pill over the guide)
            self.docking = false;
            let out = self.win.as_ref().map(|w| w.output.clone()).filter(|_| self.scene.output.is_empty()).unwrap_or_else(|| if self.scene.output.is_empty() { st.outputs_now().first().map(|o| o.1.clone()).unwrap_or_default() } else { self.scene.output.clone() });
            if !out.is_empty() {
                self.show_on(st, out, from_island);
            }
        } else if !self.scene.card && was.card && !self.card {
            if self.scene.guiding {
                // Try it: the card shrinks up into the island, the blur lifts
                eprintln!("tessera-ui: tour: the card goes into the island");
                self.docking = true;
                if let Some(w) = &self.win {
                    w.ui.invoke_to_island();
                    w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                    st.set_input_region(&w.surface, Some(&[]));
                    w.surface.wl.commit();
                    // (the window goes once the morph is over: a timer, as a
                    // changed callback sees the animation's end value at once)
                    let ms = if self.scene.still || flow::still(&st.shell.cfg) { 0 } else { 600 };
                    let tx = st.tx.clone();
                    slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || {
                        let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::Docked)));
                    });
                }
            } else if !self.wanted() {
                if let Some(w) = &self.win {
                    hide(w, st);
                }
            }
        }
        // (the island guides and nothing else wants the card: no window of
        // ours is left on screen, whatever happened to the morph's timer)
        if self.scene.guiding && !self.scene.card && !self.card && self.local_end.is_none() && !self.docking && self.win.is_some() {
            eprintln!("tessera-ui: tour: a card left over while the island guides: gone");
            self.drop_win(st);
        }
        self.sync(st);
        self.load_clip(st);
    }

    fn picture(&mut self, gen: u64, which: String, px: Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>>) {
        let (Some(w), Some(px)) = (&self.win, px) else { return };
        if gen != self.gen {
            return;
        }
        let img = slint::Image::from_rgb8(px);
        match which.as_str() {
            "mini" => w.ui.set_wallpaper(img),
            "own" => w.ui.set_own_image(img),
            i => {
                let Ok(i) = i.parse::<usize>() else { return };
                let model = w.ui.get_walls();
                if let Some(mut row) = model.row_data(i) {
                    row.image = img;
                    model.set_row_data(i, row);
                }
            }
        }
    }

    /// The blur as the plugin draws it: the whole screen, or shrinking into the card
    fn glass(&mut self, st: &State) {
        let Some(w) = self.win.as_mut() else { return };
        if !w.surface.mapped.get() {
            return;
        }
        let ui = &w.ui;
        let shapes = if st.shell.plugin && !st.shell.look.material {
            let b = scene::Rect { x: ui.get_bk_x(), y: ui.get_bk_y(), w: ui.get_bk_w(), h: ui.get_bk_h() };
            scene::shapes(b, ui.get_bk_r(), ui.get_bk_o(), st.shell.look.dark, ui.get_ending())
        } else {
            Vec::new()
        };
        let key = format!("{shapes:?}");
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, &shapes);
            w.glass_sent = key;
        }
    }
}

impl Part for Welcome {
    fn name(&self) -> &'static str {
        NAME
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Value>() {
            Ok(v) => {
                if v["kill"].as_bool() == Some(true) {
                    eprintln!("tessera-ui: tour: the card goes (escape)");
                    // (the welcome's own steps: put away as Set up later does, seen)
                    if self.card {
                        if let Some(f) = self.flow.as_mut() {
                            f.later(&mut ShellAsk);
                        }
                    }
                    self.card = false;
                    self.handoff = false;
                    self.local_end = None;
                    self.scene = Scene::default();
                    self.gone = true;
                    self.drop_win(st);
                    return;
                }
                match v["open"].as_bool() {
                    Some(true) => self.open(st, &v),
                    Some(false) => {
                        // (put away by the shell: the card stays only for what follows it)
                        if self.card && !self.handoff && self.local_end.is_none() {
                            self.card = false;
                            if !self.wanted() {
                                if let Some(w) = &self.win {
                                    hide(w, st);
                                }
                            }
                        }
                    }
                    None => {}
                }
                if v["step"].as_str() == Some("offers") {
                    if let Some(f) = self.flow.as_mut() {
                        f.to_offers();
                    }
                    self.sync(st);
                    self.load_clip(st);
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<Msg>() else { return };
        let mut ask = ShellAsk;
        match *m {
            Msg::Next => {
                if let Some(f) = self.flow.as_mut() {
                    if f.step == flow::CHOICE_STEP {
                        return self.message(st, Box::new(Msg::Choose(true)));
                    }
                    f.next(&mut ask);
                }
            }
            Msg::Back => {
                // (Esc on the first step: away for now; it comes back at the next login)
                if self.flow.as_mut().is_some_and(|f| !f.back()) {
                    return self.message(st, Box::new(Msg::Later));
                }
            }
            Msg::Later => {
                if let Some(f) = self.flow.as_mut() {
                    f.later(&mut ask);
                    self.local_end = Some(tessera_core::tour::End::Later.line().to_string());
                    self.card = false;
                }
            }
            Msg::Choose(tour) => {
                if let Some(f) = self.flow.as_mut() {
                    f.choose(&mut ask, tour);
                    if f.done {
                        if tour {
                            // (the card stays: the tour's first card takes its place)
                            self.handoff = true;
                        } else {
                            self.local_end = Some(tessera_core::tour::End::Later.line().to_string());
                            self.card = false;
                        }
                    }
                }
            }
            Msg::Look(l) => {
                if let Some(f) = self.flow.as_mut() {
                    f.pick_look(&mut ask, &l);
                }
            }
            Msg::Mode(m) => {
                if let Some(f) = &self.flow {
                    f.pick_mode(&mut ask, &m);
                    if let Some(w) = &self.win {
                        w.ui.set_mode(m.into());
                    }
                }
                return;
            }
            Msg::Wall(i) => {
                if let (Some(f), Some(wall)) = (&self.flow, usize::try_from(i).ok().and_then(|i| self.walls.get(i))) {
                    f.pick_wall(&mut ask, &self.walls, &wall.id.clone());
                }
                return;
            }
            Msg::Own => {
                if let Some(f) = &self.flow {
                    f.pick_wall(&mut ask, &self.walls, "own");
                }
                return;
            }
            Msg::Offer(i) => {
                if let Some(f) = self.flow.as_mut() {
                    f.pick_offer(i.max(0) as usize);
                }
            }
            Msg::TourAct(w) => {
                shell::ask("tour.act", json!([w]));
                return;
            }
            Msg::EndGo => {
                if let Some(w) = &self.win {
                    hide(w, st);
                }
                return;
            }
            Msg::Escape => {
                eprintln!("tessera-ui: tour: Esc three times on the card");
                if self.card {
                    if let Some(f) = self.flow.as_mut() {
                        f.later(&mut ask);
                    }
                }
                shell::ask("tour.act", json!(["escape"]));
                self.card = false;
                self.local_end = None;
                self.gone = true;
                self.drop_win(st);
                return;
            }
            Msg::Docked => {
                // (into the island: no window at all while the task runs)
                if self.docking && !self.scene.card {
                    self.drop_win(st);
                }
                return;
            }
            Msg::Closed => {
                if self.win.as_ref().is_some_and(|w| w.ui.get_shown()) {
                    return;
                }
                if self.local_end.is_some() || self.scene.end.is_some() {
                    shell::ask("tour.act", json!(["ended"]));
                    self.local_end = None;
                    self.scene = Scene::default();
                    self.gone = true;
                }
                if !self.wanted() {
                    self.drop_win(st);
                }
                return;
            }
            Msg::Clock => {
                if let Some(w) = &self.win {
                    w.ui.set_clock(hm_short(&st.shell.cfg).into());
                }
                return;
            }
            Msg::Picture(gen, which, px) => {
                self.picture(gen, which, px);
                return;
            }
            Msg::Seed(gen, s) => {
                if gen == self.gen {
                    self.wall_seed = Some(s.clone());
                    if let Some(w) = &self.win {
                        let style = st.shell.cfg["appearance"]["materialStyle"].as_str().unwrap_or("tonalSpot");
                        w.ui.set_mini(mini_colors(&s, st.shell.look.dark, style));
                    }
                }
                return;
            }
            Msg::ClipFrame(gen, px) => {
                if gen == self.clip_gen {
                    if let Some(w) = &self.win {
                        w.ui.set_clip_frame(slint::Image::from_rgba8(px));
                        w.ui.set_clip_ready(true);
                    }
                    if let Some(p) = &self.player {
                        p.in_flight.store(false, std::sync::atomic::Ordering::Release);
                    }
                }
                return;
            }
        }
        // (past the intro its clock stops: nothing ticking under the card)
        if self.flow.as_ref().is_some_and(|f| f.step != flow::HELLO_STEP) {
            self.intro_timer = None;
        }
        self.sync(st);
        // (the clip plays only while its page shows)
        self.load_clip(st);
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        if what == TypeId::of::<ShellState>() {
            self.follow_tour(st);
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        let Some(w) = self.win.as_ref() else { return };
        if look {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            if let Some(w) = self.win.as_mut() {
                w.glass_sent.clear();
            }
        }
        if self.card {
            let showing = wallpaper::showing_now(&st.shell.cfg, st.shell.look.material);
            if look || showing != self.showing {
                let dark = st.shell.look.dark;
                if let Some(m) = self.walls.iter_mut().find(|w| w.id == "material") {
                    m.preview = if dark { m.dark.clone() } else { m.light.clone() };
                }
                let scale = self.win.as_ref().map_or(1.0, |w| w.surface.window().scale_factor().max(1.0));
                self.pictures(st, scale);
            }
        }
        self.sync(st);
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = self.win.as_mut() {
            w.glass_sent.clear();
        }
        self.sync(st);
    }

    /// The only screen went and came back (a monitor switched off, a dock):
    /// the card with it, else it stayed lost, and the welcome unfinished
    fn output_added(&mut self, st: &mut State, _output: &smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput, name: &str) {
        if self.win.is_none() && self.wanted() {
            self.show_on(st, name.to_string(), false);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            self.drop_win(st);
            if self.wanted() {
                if let Some(other) = st.outputs_now().into_iter().map(|o| o.1).find(|n| n != name) {
                    self.show_on(st, other, false);
                }
            }
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            let name = s.output.clone();
            self.output_removed(st, &name);
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        self.glass(st);
        if self.clip_key.is_empty() {
            self.load_clip(st);
        }
        let tour_card = self.scene.card;
        let Some(w) = self.win.as_mut() else { return };
        tessera_core::picture::second_frame(&w.surface, &mut w.settled);
        // (the tour's card on screen: the tour is told, else its watchdog takes the scene away)
        if tour_card && w.settled && !w.acked && w.surface.mapped.get() {
            w.acked = true;
            shell::ask("tour.card", json!([true]));
        }
        if !tour_card {
            w.acked = false;
        }
        let focused = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, focused);
        }
    }

    fn a11y(&mut self) -> Vec<&mut tessera_core::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }
}
