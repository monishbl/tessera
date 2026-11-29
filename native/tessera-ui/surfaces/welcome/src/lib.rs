//! The welcome screen and the tour's scene (rust.surfaces: welcome).
//!
//! One continuous scene: the real desktop blurred behind a full-screen layer
//! (Glass: the glass plugin's blur, tinted dark or light; Material: a solid
//! scrim in its tone over Hyprland's blur), up from the first welcome step
//! to the very end. On it, first the welcome's card: the look, light or
//! dark, a wallpaper, "What Tessera offers" (categories on the left, a short
//! silent clip of each recorded from the real shell on the right), then the
//! choice: Start using, or Take a tour. The tour (host/shell/src/tour.rs,
//! the shell's state `tour`) runs on the same blur: the island is its guide,
//! and only what a task needs comes up above the blur (Spotlight, Control
//! Center, the Overview, Circle to Search, Notification Center: overlay
//! surfaces above this one, which is on the top layer; the sidebar raises
//! itself to the overlay layer while the scene is up; a window, Settings or
//! the app moved, shows through a hole cut in the blur round it). At the end
//! the blur shrinks to a Settings-sized card with the Badge and Start using
//! Tessera, which fades out to the plain desktop. Reduce motion: fades.
//!
//! When it opens is the host's (bridges.rs: on a new setup, Settings →
//! About; `{"to":"welcome","open":true,…}` and `{"open":false}`), and the
//! scene's is the tour's state. This part never changes the system: light
//! or dark, a wallpaper, the look, "later" and the choice are asked of the
//! shell (flow.rs's `Ask`); the tour's buttons are `tour.act`.

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod clip;
pub mod flow;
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

/// The shell's side of flow::Ask: each call by its name
struct ShellAsk;
impl flow::Ask for ShellAsk {
    fn ask(&mut self, call: &'static str, args: Value) {
        match call {
            "welcome.mode" | "welcome.wall" | "welcome.pick" | "welcome.later" | "welcome.finish" => shell::ask(call, args),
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
    /// the last step: true Take a tour
    Choose(bool),
    /// the end card's Start using Tessera
    EndGo,
    /// Esc three times on the blur: the way out from anywhere
    Escape,
    /// Take a tour's hold on the blur ran out (the guide never came up)
    HoldOut(u64),
    /// faded out (the card put away, or the end card's button)
    Closed,
    Clock,
    /// a decoded picture: (generation, which, pixels): which is "mini",
    /// "own", "subject" or a wallpaper's index
    Picture(u64, String, Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>>),
    Seed(u64, String),
    /// an offer's clip: its next frame (the clip's generation, the pixels)
    ClipFrame(u64, clip::Frame),
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Welcome,
    a11y: Option<tessera_core::a11y::A11y>,
    settled: bool,
    glass_sent: String,
    region_sent: String,
    keys_sent: Option<u8>,
}

#[derive(Default)]
pub struct Welcome {
    win: Option<Win>,
    flow: Option<Flow>,
    /// the welcome's card is up (the host said open)
    card: bool,
    walls: Vec<Wall>,
    gen: u64,
    clock: Option<slint::Timer>,
    showing: String,
    /// the tour's scene as the shell's state says it
    scene: Scene,
    /// the end card began here (Start using, Set up later) before the
    /// shell's state says so: its line
    local_end: Option<String>,
    /// held up between the card's choice and the tour's state (Take a tour)
    hold: bool,
    clip_key: String,
    clip_gen: u64,
    /// the offer's clip playing (clip.rs)
    player: Option<clip::Player>,
    subject_loaded: bool,
    /// the end card was put away: the shell's state still says the end
    /// until it hears so (not drawn again)
    gone: bool,
    hold_gen: u64,
}

/// The Material preview's colours for a seed (LookPreview's `m`)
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

impl Welcome {
    /// The window is wanted: the card, the tour's scene, or the end card
    fn wanted(&self) -> bool {
        self.card || self.scene.on || self.local_end.is_some() || self.hold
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
            let o = &OFFERS[f.offer.min(OFFERS.len() - 1)];
            ui.set_offer_title(o.name.into());
            ui.set_offer_text(o.text.into());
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
        // the scene
        let s = &self.scene;
        ui.set_scene(true);
        ui.set_plugin_glass(st.shell.plugin && !st.shell.look.material);
        ui.set_hole_on(s.hole.is_some());
        if let Some([x, y, hw, hh]) = s.hole {
            ui.set_hole_x(x as f32);
            ui.set_hole_y(y as f32);
            ui.set_hole_w(hw as f32);
            ui.set_hole_h(hh as f32);
        }
        ui.set_subject_on(s.subject);
        let end = self.local_end.clone().or_else(|| s.end.clone());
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
        // The Material preview's colours: the look's own seed, the setting,
        // else the wallpaper's (LookPreview.seed)
        let set = st.shell.cfg["appearance"]["materialSeed"].as_str().unwrap_or("wallpaper");
        let hexseed = set.len() == 7 && set.starts_with('#');
        if let Some(w) = &self.win {
            let look = &st.shell.look;
            let style = st.shell.cfg["appearance"]["materialStyle"].as_str().unwrap_or("tonalSpot");
            let seed = if look.material || hexseed { look.seed.clone() } else { "#6750A4".into() };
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

    /// The offer's clip, for the look chosen (clip.rs): played while
    /// What Tessera offers shows, decoded off the UI thread at its shown
    /// size in pixels; stopped as soon as it doesn't show
    fn load_clip(&mut self, st: &State) {
        let showing = self.card && self.flow.as_ref().is_some_and(|f| f.step == flow::OFFERS_STEP) && self.win.is_some();
        if !showing {
            if self.player.take().is_some() {
                self.clip_key.clear();
            }
            return;
        }
        let (Some(f), Some(w)) = (&self.flow, &self.win) else { return };
        let id = OFFERS[f.offer.min(OFFERS.len() - 1)].id;
        let scale = w.surface.window().scale_factor().max(1.0);
        let size = clip::decode_size(w.ui.get_clip_w(), w.ui.get_clip_h(), scale);
        let still = flow::still(&st.shell.cfg);
        let key = format!("{}/{}/{size:?}/{still}", f.look, id);
        if key == self.clip_key {
            return;
        }
        self.clip_key = key;
        self.clip_gen += 1;
        self.player = None;
        w.ui.set_clip_ready(false);
        let Some(path) = clip::path_of(&tessera_core::env::root(), &f.look, id) else { return };
        let (gen, tx) = (self.clip_gen, st.tx.clone());
        self.player = Some(clip::play(path, size, still, move |px| {
            let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::ClipFrame(gen, px))));
        }));
    }

    /// The picture to circle (the Circle to Search task), once
    fn load_subject(&mut self, st: &State) {
        if self.subject_loaded || !self.scene.subject {
            return;
        }
        self.subject_loaded = true;
        let (gen, tx) = (self.gen, st.tx.clone());
        let path = tessera_core::env::root().join(scene::SUBJECT).to_string_lossy().into_owned();
        std::thread::spawn(move || {
            let px = picture::decode(&path, 960, 640);
            let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::Picture(gen, "subject".into(), px))));
        });
    }

    fn open(&mut self, st: &mut State, v: &Value) {
        let current = st.shell.cfg["appearance"]["look"].as_str().unwrap_or("glass").to_string();
        let look = v["look"].as_str().unwrap_or(&current).to_string();
        if self.card {
            return;
        }
        let mut f = Flow::new(&current, v["materialAvailable"].as_bool().unwrap_or(st.shell.look.material));
        f.pick_look(&look);
        self.flow = Some(f);
        self.card = true;
        self.walls = flow::walls(v["tahoeDir"].as_str().unwrap_or(""), v["materialDir"].as_str().unwrap_or(""), st.shell.look.dark);
        let screen = v["screen"].as_str().unwrap_or("").to_string();
        let output = Some(screen).filter(|s| st.output_named(s).is_some()).or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        if let Some(o) = output {
            self.show_on(st, o);
        }
    }

    /// The window on `output` (made anew there when it was on another)
    fn show_on(&mut self, st: &mut State, output: String) {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            self.drop_win(st);
        }
        let fresh = self.win.is_none();
        if fresh {
            let Some(wl_output) = st.output_named(&output) else { return };
            let surface = st.prepare_surface(Spec {
                // (the top layer: Spotlight, Control Center, the island and
                // the other overlay panels come up above the blur)
                layer: Layer::Top,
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
            ui.set_image_icon(gl("image"));
            ui.set_cookie(tessera_core::surfaces::shapes::outline("cookie9").into());
            ui.set_sunny(tessera_core::surfaces::shapes::outline("sunny").into());
            let offers: Vec<ui::WOffer> = OFFERS.iter().map(|o| ui::WOffer { name: o.name.into(), glyph: tessera_core::icons::glyph(o.glyph).into() }).collect();
            ui.set_offers(ModelRc::new(VecModel::from(offers)));
            ui.set_badge(tessera_core::icons::glyph("circle-wavy").into());
            ui.set_check(tessera_core::icons::glyph("check").into());
            ui.set_tour_glyph(tessera_core::icons::glyph("hand-pointing").into());
            ui.set_start_glyph(tessera_core::icons::glyph("arrow-right").into());
            ui.show().expect("show welcome");
            let a11y = tessera_core::a11y::A11y::new(&surface, st.tx.clone());
            self.win = Some(Win { output: output.clone(), surface, ui, a11y, settled: false, glass_sent: String::new(), region_sent: String::new(), keys_sent: None });
        }
        let w = self.win.as_mut().unwrap();
        let scale = w.surface.window().scale_factor().max(1.0);
        w.surface.show(0, 0);
        let walls: Vec<ui::WWall> = self.walls.iter().map(|x| ui::WWall { name: x.name.clone().into(), image: Default::default(), selected: false }).collect();
        w.ui.set_walls(ModelRc::new(VecModel::from(walls)));
        w.ui.set_clock(hm_short(&st.shell.cfg).into());
        w.ui.set_shown(true);
        if self.card {
            w.ui.invoke_focus_card();
            let tx = st.tx.clone();
            let t = slint::Timer::default();
            t.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(30), move || {
                let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Msg::Clock)));
            });
            self.clock = Some(t);
            self.pictures(st, scale);
        }
        self.sync(st);
        self.load_clip(st);
        self.load_subject(st);
        self.place(st);
    }

    /// The keyboard (the card and the end card take it; the tour leaves it
    /// to the shortcuts and the panels) and where presses land (all of it
    /// but the window shown through the hole)
    fn place(&mut self, st: &mut State) {
        let ending = self.local_end.is_some() || self.scene.end.is_some();
        let keys = self.card || ending;
        // (during the tour the blur never takes the keyboard by itself: a
        // click on it gives it the keys, so Esc three times there stops it)
        let on_demand = !keys && self.scene.on;
        let hole = if self.card || ending { None } else { self.scene.hole };
        let Some(w) = self.win.as_mut() else { return };
        let want = if keys { 2 } else if on_demand { 1 } else { 0 };
        if w.keys_sent != Some(want) {
            w.keys_sent = Some(want);
            w.surface.layer.set_keyboard_interactivity(match want {
                2 => KeyboardInteractivity::Exclusive,
                1 => KeyboardInteractivity::OnDemand,
                _ => KeyboardInteractivity::None,
            });
            w.surface.wl.commit();
        }
        let (sw, sh) = (w.ui.get_screen_w() as i32, w.ui.get_screen_h() as i32);
        let rects = scene::outside(sw, sh, hole);
        let key = format!("{rects:?}");
        if key != w.region_sent {
            w.region_sent = key;
            st.set_input_region(&w.surface, if hole.is_none() { None } else { Some(&rects) });
            w.surface.wl.commit();
        }
    }

    fn drop_win(&mut self, st: &mut State) {
        if let Some(w) = self.win.take() {
            tessera_core::services::hypr::Glass::clear_now(&w.output, NS);
            w.surface.hide(); // (unmapped now: dropping the window alone leaves it on screen)
            st.drop_surface(&w.surface);
        }
        self.clock = None;
        self.clip_key.clear();
        self.player = None;
        self.subject_loaded = false;
        self.gen += 1;
    }

    /// The card goes (the scene may stay: the tour, the end card)
    fn card_away(&mut self, st: &mut State) {
        self.card = false;
        self.load_clip(st);
        self.clock = None;
        if !self.wanted() {
            if let Some(w) = &self.win {
                w.ui.set_shown(false); // (its fade out, then `closed`)
            }
        }
        self.sync(st);
        self.place(st);
    }

    /// The shell's state `tour`: the scene up or not, its hole, the end
    fn follow_tour(&mut self, st: &mut State) {
        let Some(s) = st.shell.get::<ShellState>() else { return };
        let next = Scene::from_state(s.get("tour"));
        if self.gone {
            if next.on {
                return;
            }
            self.gone = false;
        }
        if next == self.scene {
            return;
        }
        let was_on = self.scene.on;
        self.scene = next;
        if self.scene.on {
            self.hold = false;
        }
        // (the shell's end has come: the one begun here is the same)
        if self.scene.end.is_some() {
            self.local_end = None;
        }
        eprintln!("tessera-ui: tour: scene {} (welcome window {})", if self.scene.on { "up" } else { "down" }, if self.win.is_some() { "there" } else { "not made" });
        if self.scene.on && self.win.is_none() {
            let out = if self.scene.output.is_empty() { st.outputs_now().first().map(|o| o.1.clone()).unwrap_or_default() } else { self.scene.output.clone() };
            if !out.is_empty() {
                self.show_on(st, out);
            }
        } else if self.scene.on {
            // (the window kept, faded out: the hold ran out before the guide
            // was confirmed above the blur; now it is, so the blur comes back)
            if let Some(w) = &self.win {
                if !w.ui.get_shown() {
                    w.ui.set_shown(true);
                }
            }
        } else if was_on && !self.wanted() {
            if let Some(w) = &self.win {
                w.ui.set_shown(false);
            }
        }
        self.sync(st);
        self.load_subject(st);
        self.place(st);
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
            "subject" => w.ui.set_subject(img),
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

    /// The blur as the plugin draws it: the backdrop's rect as it is now
    /// (full screen, or shrinking to the end card), the hole cut out
    fn glass(&mut self, st: &State) {
        let Some(w) = self.win.as_mut() else { return };
        if !w.surface.mapped.get() {
            return;
        }
        let ui = &w.ui;
        let shapes = if st.shell.plugin && !st.shell.look.material {
            let b = scene::Rect { x: ui.get_bk_x(), y: ui.get_bk_y(), w: ui.get_bk_w(), h: ui.get_bk_h() };
            let hole = if ui.get_hole_on() && !ui.get_ending() { Some(scene::Rect { x: ui.get_hole_x(), y: ui.get_hole_y(), w: ui.get_hole_w(), h: ui.get_hole_h() }) } else { None };
            scene::shapes(b, ui.get_bk_r(), ui.get_bk_o(), hole, st.shell.look.dark, ui.get_ending())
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
                match v["open"].as_bool() {
                    Some(true) => self.open(st, &v),
                    Some(false) => {
                        if self.card {
                            self.card_away(st);
                        }
                    }
                    None => {}
                }
                // the way out (host shell tour.rs escape): the blur and its window go now
                if v["kill"].as_bool() == Some(true) {
                    eprintln!("tessera-ui: tour: the scene's window goes (escape)");
                    self.card = false;
                    self.hold = false;
                    self.local_end = None;
                    self.scene = Scene::default();
                    self.gone = true;
                    self.drop_win(st);
                    return;
                }
                // (the tour's finale card: straight to What Tessera offers)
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
                self.load_clip(st);
            }
            Msg::Back => {
                // (Esc on the first step: away for now; it comes back at the next login)
                if self.flow.as_mut().is_some_and(|f| !f.back()) {
                    self.local_end = Some(tessera_core::tour::End::Later.line().to_string());
                    self.card_away(st);
                    return;
                }
            }
            Msg::Later => {
                if let Some(f) = self.flow.as_mut() {
                    f.later(&mut ask);
                    // (the same end as Start using)
                    self.local_end = Some(tessera_core::tour::End::Later.line().to_string());
                    self.card_away(st);
                    return;
                }
            }
            Msg::Choose(tour) => {
                if let Some(f) = self.flow.as_mut() {
                    f.choose(&mut ask, tour);
                    if f.done {
                        if tour {
                            // (the blur stays: the island takes over as the
                            // guide; if it never comes above the blur, the
                            // hold runs out and the blur goes)
                            self.hold = true;
                            self.hold_gen += 1;
                            let (to, gen) = (st.shell.sender(NAME), self.hold_gen);
                            slint::Timer::single_shot(std::time::Duration::from_millis(4000), move || to(Box::new(Msg::HoldOut(gen))));
                            if let Some(w) = &self.win {
                                w.ui.invoke_to_island();
                            }
                        } else {
                            self.local_end = Some(tessera_core::tour::End::Later.line().to_string());
                        }
                        self.card_away(st);
                        return;
                    }
                }
            }
            Msg::Look(l) => {
                if let Some(f) = self.flow.as_mut() {
                    f.pick_look(&l);
                }
            }
            Msg::Mode(m) => {
                if let Some(f) = &self.flow {
                    f.pick_mode(&mut ask, &m);
                    // (at once; config.json's change confirms it)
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
                self.sync(st);
                self.load_clip(st);
                return;
            }
            Msg::Escape => {
                eprintln!("tessera-ui: tour: Esc three times on the blur");
                shell::ask("tour.act", json!(["escape"]));
                return;
            }
            Msg::HoldOut(gen) => {
                if gen == self.hold_gen && self.hold {
                    eprintln!("tessera-ui: tour: the guide didn't come above the blur: the blur goes");
                    self.hold = false;
                    if !self.wanted() {
                        if let Some(w) = &self.win {
                            w.ui.set_shown(false);
                        }
                    }
                    self.sync(st);
                    self.place(st);
                }
                return;
            }
            Msg::EndGo => {
                // Start using Tessera: the card fades, then Gone
                if let Some(w) = &self.win {
                    w.ui.set_shown(false);
                }
                return;
            }
            Msg::Closed => {
                if self.win.as_ref().is_some_and(|w| w.ui.get_shown()) {
                    return;
                }
                // (the end card put away: the tour's scene is over)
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
        self.sync(st);
        // (the offers' clip plays only while its step shows)
        self.load_clip(st);
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        if what == TypeId::of::<ShellState>() {
            self.follow_tour(st);
        }
    }

    /// Light or dark, the wallpaper: chosen through the shell, shown here
    /// once config.json says so
    fn config_changed(&mut self, st: &mut State, look: bool) {
        let Some(w) = self.win.as_ref() else { return };
        if look {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            if let Some(w) = self.win.as_mut() {
                w.glass_sent.clear();
            }
        }
        if let Some(f) = self.flow.as_mut() {
            f.current_look = st.shell.cfg["appearance"]["look"].as_str().unwrap_or("glass").to_string();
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

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            self.drop_win(st);
            // (its display unplugged or asleep mid-way: on to another one,
            // at the same step, so the welcome isn't gone for the session)
            if self.wanted() {
                if let Some(other) = st.outputs_now().into_iter().map(|o| o.1).find(|n| n != name) {
                    self.show_on(st, other);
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
        let Some(w) = self.win.as_mut() else { return };
        tessera_core::picture::second_frame(&w.surface, &mut w.settled);
        let focused = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, focused);
        }
    }

    fn a11y(&mut self) -> Vec<&mut tessera_core::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }
}
