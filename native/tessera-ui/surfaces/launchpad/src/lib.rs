//! The app drawer (rust.surfaces: launchpad; Super+Ctrl+Space, the dock's
//! Apps button, the four-finger pinch), both looks: Glass's App Library
//! (shell/modules/launchpad/AppLibraryGlass.qml, a centred glass dialog over
//! a light scrim) and Material's app drawer (AppDrawer.qml, a large surface
//! rising from the dock on a spring, a search pill, a connected button group
//! and the More menu). Every app, in category folders or A–Z with a letter
//! index (model.rs, AppLibraryModel.qml): typing searches; the arrows move;
//! Enter opens; Tab switches views; Escape clears the search, steps out of a
//! folder, then closes. Right-click, press and hold, or the Menu key (or
//! Shift+F10): the app's menu (its own shortcuts, Open, Keep in Dock).
//!
//! It opens through Panels ("launchpad"), as the QML one did. Keep in Dock,
//! Get apps and the settings are the shell's (`wm` apps.pin / apps.unpin,
//! panels.openAppStore, panels.openSettings).
//!
//! Not like the QML yet:
//! - the scroll to a letter or the selection is an eased glide in both looks
//!   (Material's is a spring in QML);
//! - Material's press swell is a scale on the icon (ElasticControl);
//! - no elastic pull on the Glass dialog (ElasticGrab);
//! - no tooltips on the back and clear buttons.

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod model;

use tessera_core::services::apps::{self, Apps};
use tessera_core::services::icons::Icons;
use tessera_core::shell::{Command, Part};
use tessera_core::wm::{self, AppIcons, IconsDone};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use model::{Activated, App, Lib};
use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, SharedString};
use std::collections::HashMap;
use tessera_core::rows::Rows;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const NAME: &str = "launchpad";
pub const NS: &str = "tessera:launchpad";

/// Config.qml's dock.pinned
const PINNED: &[&str] = &["org.kde.dolphin", "thunar", "firefox", "code", "foot", "org.gnome.Calculator", "org.xfce.mousepad"];

enum M {
    Key(String, bool),
    Edited(String),
    Hovered(i32),
    Activate(i32),
    CellMenu(i32, f32, f32),
    CellDown(i32, f32, f32),
    CellUp,
    CellMoved(f32, f32),
    Hold,
    Back,
    View(i32),
    Jump(i32),
    FabToggle,
    FabPick(i32),
    MenuActivate(i32),
    MenuDismissed,
    Dismissed,
    SheetClicked,
    Closed,
    Cats(Vec<App>),
    Scroll,
    IntroEnd,
    Wheel(f32),
    WheelEnd,
}

#[derive(Clone, Copy, Default)]
struct KeyCtx {
    has_text: bool,
    menu: bool,
}

fn is(text: &str, k: Key) -> bool {
    text == SharedString::from(k).as_str()
}

/// The keys the field leaves to the drawer
fn handles(c: KeyCtx, text: &str, shift: bool) -> bool {
    if c.menu {
        return is(text, Key::Escape) || is(text, Key::Return) || is(text, Key::UpArrow) || is(text, Key::DownArrow) || text == " ";
    }
    is(text, Key::Escape)
        || is(text, Key::Return)
        || is(text, Key::Tab)
        || is(text, Key::UpArrow)
        || is(text, Key::DownArrow)
        || is(text, Key::Menu)
        || (shift && is(text, Key::F10))
        || (!c.has_text && (is(text, Key::LeftArrow) || is(text, Key::RightArrow)))
}

enum Do {
    Action(String, String),
    Open(String),
    Pin(String),
    Unpin(String),
}

struct MenuItem {
    text: String,
    header: bool,
    act: Option<Do>,
}

struct Menu {
    items: Vec<MenuItem>,
    x: f32,
    y: f32,
    current: i32,
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::LaunchpadPanel,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    // Lists handed to the window once, changed in place (a cell that stays
    // keeps its element: its hover, press and corner springs, its picture)
    cells: Rows<ui::LpCell>,
    /// the page it was on, while a folder opens or closes
    leaving: Rows<ui::LpCell>,
    letters: Rows<ui::LpLetter>,
    fab: Rows<ui::LpFab>,
    menu_rows: Rows<ui::WMenuRow>,
    /// each folder's preview icons, by its name
    previews: HashMap<String, Rows<slint::Image>>,
}

/// The grid's glide: from, to, when it started; Material's is its scroll
/// spring (critically damped), Glass's an OutCubic over `ms`
struct Glide {
    from: f32,
    to: f32,
    t0: Instant,
    spring: bool,
    ms: f32,
    /// a fling instead (Flickable.flick): its start speed, px/s (+ down)
    fling: Option<f32>,
}

/// Momentum.qml, for a run of scroll steps: when the last came, how fast
/// the grid was going (px/s, + down; smoothed 0.4 / 0.6 as the QML), how
/// many steps
#[derive(Default)]
struct Wheel {
    last: Option<Instant>,
    v: f32,
    steps: u32,
}

/// Qt Quick's Flickable defaults: flickDeceleration and maximumFlickVelocity (px/s², px/s)
const FLICK_DECELERATION: f32 = 1500.0;
const FLICK_MAX_VELOCITY: f32 = 2500.0;
/// Momentum.qml: a touchpad's run ends after 50 ms without a step; it glides
/// when it was going faster than 120 px/s
const RUN_END_MS: u64 = 50;
const GLIDE_MIN_VELOCITY: f32 = 120.0;

/// A fling with constant deceleration (Qt's timeline accel), `secs` in:
/// how far it went (px, + along `v0`) and whether it stopped
fn fling_at(v0: f32, secs: f32) -> (f32, bool) {
    let v = v0.abs().min(FLICK_MAX_VELOCITY);
    let t_end = v / FLICK_DECELERATION;
    let t = secs.min(t_end);
    ((v * t - FLICK_DECELERATION * t * t / 2.0) * v0.signum(), secs >= t_end)
}

#[derive(Default)]
pub struct Launchpad {
    win: Option<Win>,
    open: bool,
    lib: Lib,
    text: String,
    key_ctx: Rc<Cell<KeyCtx>>,
    icons: AppIcons,
    menu: Option<Menu>,
    fab: bool,
    page: String,
    /// the categories page last shown: a folder's, or all of them (None: it
    /// wasn't on them, or hasn't been shown since it opened)
    folder_page: Option<Option<usize>>,
    /// where the folders were scrolled to when one was opened
    folders_scroll: f32,
    held: Option<(i32, f32, f32)>,
    hold_fired: bool,
    glide: Option<Glide>,
    timers: [slint::Timer; 4],
    wheel: Wheel,
}

/// The most of a folder's icons drawn ahead (nine columns, five rows)
const WARM_APPS: usize = 45;

/// From one categories page to another: the folder opening out of its tile
/// (true) or going back into it. None where nothing moves: the drawer just
/// opened, a search, or the A–Z list on either side
fn folder_move(was: Option<Option<usize>>, now: Option<Option<usize>>) -> Option<(usize, bool)> {
    match (was?, now?) {
        (None, Some(f)) => Some((f, true)),
        (Some(f), None) => Some((f, false)),
        _ => None,
    }
}

fn send(st: &State) -> impl Fn(Box<dyn Any + Send>) + Clone + 'static {
    st.shell.sender(NAME)
}

impl Launchpad {
    fn window(&mut self, st: &mut State, output: &str) -> bool {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.win.take().unwrap();
            crate::services::hypr::Glass::clear_now(&w.output, NS);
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
        let ui = ui::LaunchpadPanel::new().expect("LaunchpadPanel");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let to = send(st);
        {
            let (to, ctx) = (to.clone(), self.key_ctx.clone());
            ui.on_key(move |t, shift| {
                let ok = handles(ctx.get(), &t, shift);
                if ok {
                    to(Box::new(M::Key(t.to_string(), shift)));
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
        on!(on_edited, |t| M::Edited(t.to_string()));
        on!(on_hovered, |i| M::Hovered(i));
        on!(on_activate, |i| M::Activate(i));
        on!(on_cell_menu, |i, x, y| M::CellMenu(i, x, y));
        on!(on_cell_down, |i, x, y| M::CellDown(i, x, y));
        on!(on_cell_up, | | M::CellUp);
        on!(on_cell_moved, |x, y| M::CellMoved(x, y));
        {
            let ui = ui.as_weak();
            tessera_core::touch::watch_finger(move |on| {
                if let Some(ui) = ui.upgrade() {
                    ui.set_by_finger(on);
                }
            });
        }
        on!(on_back, | | M::Back);
        on!(on_view_chosen, |i| M::View(i));
        on!(on_jump, |k| M::Jump(k));
        on!(on_fab_toggle, | | M::FabToggle);
        on!(on_fab_pick, |k| M::FabPick(k));
        on!(on_menu_activate, |i| M::MenuActivate(i));
        on!(on_menu_dismissed, | | M::MenuDismissed);
        on!(on_dismissed, | | M::Dismissed);
        on!(on_sheet_clicked, | | M::SheetClicked);
        on!(on_closed, | | M::Closed);
        on!(on_wheel, |d| M::Wheel(d));
        ui.show().expect("show launchpad");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        let (cells, leaving, letters, fab, menu_rows) = (Rows::new(), Rows::new(), Rows::new(), Rows::new(), Rows::new());
        ui.set_leaving(leaving.model());
        ui.set_cells(cells.model());
        ui.set_letters(letters.model());
        ui.set_fab_items(fab.model());
        ui.set_menu_rows(menu_rows.model());
        self.win = Some(Win { output: output.into(), surface, ui, a11y, glass_sent: String::new(), cells, leaving, letters, fab, menu_rows, previews: HashMap::new() });
        self.look(st);
        true
    }

    fn look(&mut self, st: &State) {
        let Some(w) = &self.win else { return };
        let m = st.shell.look.material;
        let ui = &w.ui;
        ui.set_g_search(wglyph("magnifying-glass", m, false));
        ui.set_g_back(wglyph("caret-left", m, false));
        ui.set_g_clear(wglyph("x", m, false));
        ui.set_g_x(wglyph("x", m, false));
        ui.set_g_dots(wglyph("dots-three", m, false));
        ui.set_cookie9(crate::surfaces::shapes::outline("cookie9").into());
        ui.set_glass_fill(crate::wm::glass_fill(st.shell.plugin, st.shell.look.dark));
        ui.set_scrim(ui.global::<ui::Theme>().get_m3_scrim());
        ui.set_app_names(st.shell.cfg["dock"]["appNames"].as_bool().unwrap_or(true));
        let t = ui.global::<ui::Theme>();
        self.icons.restyle(st, t.get_accent(), t.get_m3_primary_container(), t.get_m3_on_primary_container());
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        let output = screen.or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        if !self.window(st, &output) {
            return;
        }
        self.open = true;
        self.lib.reset();
        self.text.clear();
        self.menu = None;
        self.fab = false;
        self.glide = None;
        self.key_ctx.set(KeyCtx::default());
        let w = self.win.as_ref().unwrap();
        w.ui.invoke_open();
        w.ui.set_scroll_y(0.0);
        w.ui.set_shown(true);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        st.set_input_region(&w.surface, None);
        w.surface.show(0, 0);
        self.page.clear();
        self.folder_page = None;
        self.push(st);
    }

    fn close(&mut self, st: &mut State, tell: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        self.menu = None;
        self.fab = false;
        if let Some(w) = &self.win {
            w.ui.set_shown(false);
            w.ui.set_menu_shown(false);
            w.ui.set_fab_open(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            st.set_input_region(&w.surface, Some(&[]));
            w.surface.layer.commit();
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
        }
    }

    fn pinned(st: &State) -> Vec<String> {
        match st.shell.cfg["dock"]["pinned"].as_array() {
            Some(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            None => PINNED.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// The icons the first page shows (every folder's previews, as `push`
    /// draws them), drawn ahead while it's closed: opened, the panel then
    /// shows them in its first frame (drawn on demand, the folders came up
    /// as empty glass tiles for a few frames)
    fn warm_icons(&mut self, st: &mut State) {
        let Some(w) = &self.win else { return };
        let m = st.shell.look.material;
        let scale = w.ui.window().scale_factor().max(1.0);
        for f in &self.lib.folders {
            let n = f.apps.len();
            let shown: Vec<(usize, f32)> = if m {
                f.apps.iter().take(4).map(|&i| (i, 60.0)).collect()
            } else if n > 4 {
                f.apps.iter().take(3).map(|&i| (i, 64.0)).chain(f.apps.iter().skip(3).take(4).map(|&i| (i, 27.0))).collect()
            } else {
                f.apps.iter().map(|&i| (i, 64.0)).collect()
            };
            for (i, sz) in shown {
                if let Some(a) = self.lib.apps.get(i) {
                    let _ = self.icons.get(st, &a.id, sz, scale, true);
                }
            }
        }
        self.icons.flush(send(st));
    }

    /// Everything into the window
    fn push(&mut self, st: &mut State) {
        let Some(w) = &self.win else { return };
        let m = st.shell.look.material;
        let scale = w.ui.window().scale_factor().max(1.0);
        let apps_view = self.lib.showing_apps();
        let cells: Vec<ui::LpCell> = if apps_view {
            self.lib
                .visible()
                .into_iter()
                .map(|i| {
                    let a = &self.lib.apps[i];
                    // (the generic app icon: a lettered tile in the app's colour
                    // instead; a dark logo: a light backing behind it; #232, #260)
                    let (icon, generic, dark) = self.icons.get_looks(st, &a.id, 56.0, scale, true);
                    let c = model::tile_colour(&a.name);
                    ui::LpCell {
                        name: a.name.as_str().into(),
                        has_icon: icon.is_some() && !generic,
                        icon: icon.unwrap_or_default(),
                        folder: false,
                        count: 0,
                        previews: ModelRc::default(),
                        letter: model::letter_at(&self.lib.letters, i).into(),
                        lettered: generic,
                        initial: model::initial(&a.name).into(),
                        tile: slint::Color::from_rgb_u8(c[0], c[1], c[2]),
                        dark,
                    }
                })
                .collect()
        } else {
            let folders = self.lib.folders.clone();
            let mut previews = std::mem::take(&mut self.win.as_mut().unwrap().previews);
            let cells: Vec<ui::LpCell> = folders
                .iter()
                .map(|f| {
                    let n = f.apps.len();
                    let shown: Vec<(usize, f32)> = if m {
                        f.apps.iter().take(4).map(|&i| (i, 60.0)).collect()
                    } else if n > 4 {
                        f.apps.iter().take(3).map(|&i| (i, 64.0)).chain(f.apps.iter().skip(3).take(4).map(|&i| (i, 27.0))).collect()
                    } else {
                        f.apps.iter().map(|&i| (i, 64.0)).collect()
                    };
                    let pics: Vec<slint::Image> = shown.into_iter().map(|(i, s)| self.icons.get(st, &self.lib.apps[i].id, s, scale, true).unwrap_or_default()).collect();
                    // (each folder's previews one list, kept: an icon drawn
                    // later only changes its own picture)
                    let rows = previews.entry(f.name.clone()).or_default();
                    rows.set(pics);
                    ui::LpCell { name: f.name.as_str().into(), icon: Default::default(), has_icon: false, folder: true, count: n as i32, previews: rows.model(), letter: Default::default(), ..Default::default() }
                })
                .collect();
            self.win.as_mut().unwrap().previews = previews;
            cells
        };
        self.icons.flush(send(st));
        let letters: Vec<ui::LpLetter> = self.lib.letters.iter().enumerate().map(|(k, (l, i))| ui::LpLetter { letter: l.as_str().into(), index: *i as i32, next: self.lib.letters.get(k + 1).map(|x| x.1 as i32).unwrap_or(i32::MAX) }).collect();
        let w = self.win.as_ref().unwrap();
        let ui = &w.ui;
        let none = apps_view && !self.lib.query.is_empty() && cells.is_empty();
        // A folder opened or closed: it comes out of its tile, or goes back
        // into it (Glass, launchpad.slint). Said before the page changes
        let now = (self.lib.view == 0 && self.lib.query.is_empty()).then_some(self.lib.folder);
        let page = self.lib.page();
        let mv = if m { None } else { folder_move(self.folder_page, now) };
        self.folder_page = now;
        if page != self.page {
            let was = ui.get_scroll_y();
            if let Some((f, opening)) = mv {
                if opening {
                    self.folders_scroll = was;
                }
                w.leaving.set((0..w.cells.len()).filter_map(|i| w.cells.get(i)).collect());
                ui.set_leaving_scroll(was);
                ui.set_folder_index(f as i32);
                ui.set_folders_scroll(self.folders_scroll);
            }
            ui.set_folder_moves(mv.is_some());
        }
        // (by place: a cell's place in the grid is its index, so the
        // element at a place takes the new app; nothing is made again)
        w.cells.set(cells);
        ui.set_apps(apps_view);
        ui.set_selected(self.lib.selected as i32);
        ui.set_picked(self.lib.picked.as_str().into());
        w.letters.set(letters);
        ui.set_alphabetical(self.lib.alphabetical());
        let in_folder = self.lib.folder.is_some() && self.lib.query.is_empty();
        ui.set_in_folder(in_folder);
        let f = self.lib.folder.and_then(|f| self.lib.folders.get(f));
        // (kept while it goes back into its tile: it fades there)
        if f.is_some() || m {
            ui.set_folder_name(f.map(|f| f.name.clone()).unwrap_or_default().into());
        }
        ui.set_folder_count(f.map(|f| format!("{} {}", f.apps.len(), if f.apps.len() == 1 { "app" } else { "apps" })).unwrap_or_default().into());
        ui.set_view(self.lib.view);
        ui.set_app_count(self.lib.apps.len() as i32);
        ui.set_no_results(none);
        let toggle = if self.lib.view == 1 { ("Show folders", "squares-four") } else { ("Show A to Z", "list") };
        let fab = [("Get apps", "storefront"), toggle, ("Dock and drawer settings", "gear")];
        w.fab.set(fab.iter().map(|(t, g)| ui::LpFab { text: (*t).into(), glyph: wglyph(g, m, false) }).collect());
        ui.set_fab_open(self.fab);
        match &self.menu {
            Some(mn) => {
                let rows: Vec<ui::WMenuRow> = mn.items.iter().map(|i| ui::WMenuRow { text: i.text.as_str().into(), header: i.header, separator: false, enabled: true, checked: false }).collect();
                let wdt = 200f32.max(mn.items.iter().map(|i| i.text.chars().count()).max().unwrap_or(0) as f32 * 7.5 + 40.0);
                w.menu_rows.set(rows);
                ui.set_menu_w(wdt);
                ui.set_menu_h(mn.items.iter().map(|i| if i.header { 26.0 } else { 28.0 }).sum());
                // (the last one still going back, and this one's elsewhere: out of
                // the pointer anew)
                if !ui.get_menu_shown() && (ui.get_menu_x(), ui.get_menu_y()) != (mn.x + wdt / 2.0, mn.y) {
                    ui.set_menu_cut(true);
                    ui.get_menu_t();
                    ui.set_menu_cut(false);
                }
                ui.set_menu_x(mn.x + wdt / 2.0);
                ui.set_menu_y(mn.y);
                ui.set_menu_current(mn.current);
                ui.set_menu_shown(true);
            }
            None => ui.set_menu_shown(false),
        }
        // What the grid shows changed: its cells come in one after another (Material)
        if page != self.page {
            self.page = page;
            // (back out of a folder: the folders where they were)
            ui.set_scroll_y(if let Some((_, false)) = mv { self.folders_scroll } else { 0.0 });
            self.glide = None;
            if m {
                ui.invoke_start_intro();
                ui.set_entering(true);
                let to = send(st);
                self.timers[1].start(slint::TimerMode::SingleShot, Duration::from_millis(1000), move || to(Box::new(M::IntroEnd)));
            }
        }
        self.key_ctx.set(KeyCtx { has_text: !self.text.is_empty(), menu: self.menu.is_some() });
        self.warm_folder(st);
    }

    /// The selected folder's icons at the size it opens with, drawn ahead (it
    /// is selected before it's opened, by the pointer or the keys): it comes
    /// out of its tile with them. The first screenful
    fn warm_folder(&mut self, st: &mut State) {
        let Some(w) = self.win.as_ref().filter(|_| !st.shell.look.material && !self.lib.showing_apps()) else { return };
        let scale = w.ui.window().scale_factor().max(1.0);
        let Some(f) = self.lib.folders.get(self.lib.selected) else { return };
        for &i in f.apps.iter().take(WARM_APPS) {
            if let Some(a) = self.lib.apps.get(i) {
                let _ = self.icons.get(st, &a.id, 56.0, scale, true);
            }
        }
        self.icons.flush(send(st));
    }

    /// Glide the grid to `y` (the top of the view, in content px)
    fn scroll_to(&mut self, st: &State, y: f32) {
        let Some(w) = &self.win else { return };
        let max = (w.ui.get_content_h() - w.ui.get_view_h()).max(0.0);
        let to = y.clamp(0.0, max);
        let from = -w.ui.get_scroll_y();
        if (to - from).abs() < 0.5 {
            return;
        }
        // Material: AppDrawer's SpringAnimation (springDefault's spring,
        // damping 0.62: critically damped); Glass: AppLibraryGlass's
        // NumberAnimation, Theme.motion.panel, OutCubic
        self.glide = Some(Glide { from, to, t0: Instant::now(), spring: st.shell.look.material, ms: 320.0 * w.ui.get_pace(), fling: None });
        let tx = send(st);
        self.timers[2].start(slint::TimerMode::Repeated, Duration::from_millis(8), move || tx(Box::new(M::Scroll)));
    }

    /// A scroll step (Momentum.qml's onWheel): the grid moves at once; any
    /// glide or fling stops (the drawer's `onMovementStarted:
    /// scrollAnim.stop()`); the speed is kept for the run's end
    fn wheel(&mut self, st: &State, d: f32) {
        let Some(w) = &self.win else { return };
        let max = (w.ui.get_content_h() - w.ui.get_view_h()).max(0.0);
        if max <= 0.0 {
            return;
        }
        self.glide = None;
        self.timers[2].stop();
        let top = -w.ui.get_scroll_y();
        let now = Instant::now();
        // (Slint's step: + when the content should come down, as the Flickable's)
        let to = (top - d).clamp(0.0, max);
        w.ui.set_scroll_y(-to);
        let dt = self.wheel.last.map_or(100.0, |l| (now - l).as_secs_f32() * 1000.0).clamp(4.0, 100.0) / 1000.0;
        if self.wheel.last.is_none_or(|l| now - l > Duration::from_millis(RUN_END_MS * 2)) {
            self.wheel = Wheel::default();
        }
        self.wheel.v = self.wheel.v * 0.4 + (to - top) / dt * 0.6;
        self.wheel.last = Some(now);
        self.wheel.steps += 1;
        let tx = send(st);
        self.timers[3].start(slint::TimerMode::SingleShot, Duration::from_millis(RUN_END_MS), move || tx(Box::new(M::WheelEnd)));
    }

    /// The run ended (no step for 50 ms): Momentum's glide, `flickable.flick`
    /// at the speed it was going (a lone step, as a mouse wheel's notch,
    /// doesn't glide)
    fn wheel_end(&mut self, st: &State) {
        let w = std::mem::take(&mut self.wheel);
        if w.steps < 2 || w.v.abs() <= GLIDE_MIN_VELOCITY {
            return;
        }
        let Some(win) = &self.win else { return };
        let max = (win.ui.get_content_h() - win.ui.get_view_h()).max(0.0);
        let from = -win.ui.get_scroll_y();
        // (from, to): the stretch it may move in, the end it's going towards
        let to = if w.v > 0.0 { max } else { 0.0 };
        if (to - from).abs() < 0.5 {
            return;
        }
        self.glide = Some(Glide { from, to, t0: Instant::now(), spring: false, ms: 0.0, fling: Some(w.v) });
        let tx = send(st);
        self.timers[2].start(slint::TimerMode::Repeated, Duration::from_millis(8), move || tx(Box::new(M::Scroll)));
    }

    fn glide_step(&mut self) {
        let Some(g) = &self.glide else {
            self.timers[2].stop();
            return;
        };
        let secs = g.t0.elapsed().as_secs_f32();
        if let Some(v0) = g.fling {
            // (StopAtBounds: it stops at either end)
            let (d, mut done) = fling_at(v0, secs);
            let (lo, hi) = (g.from.min(g.to), g.from.max(g.to));
            let y = (g.from + d).clamp(lo, hi);
            done |= (y - g.to).abs() < 0.5;
            if let Some(w) = &self.win {
                w.ui.set_scroll_y(-y);
            }
            if done {
                self.glide = None;
                self.timers[2].stop();
            }
            return;
        }
        let (e, done) = if g.spring { qt_spring(6.08, 0.62, 0.5 / (g.to - g.from).abs().max(1.0), secs) } else {
            let t = (secs * 1000.0 / g.ms).min(1.0);
            (1.0 - (1.0 - t).powi(3), t >= 1.0)
        };
        if let Some(w) = &self.win {
            w.ui.set_scroll_y(-(g.from + (g.to - g.from) * e));
        }
        if done {
            self.glide = None;
            self.timers[2].stop();
        }
    }

    /// Keep cell i's row in view
    fn reveal(&mut self, st: &State, i: usize) {
        let Some(w) = &self.win else { return };
        let (cols, ch, vh) = (w.ui.get_cols().max(1) as usize, w.ui.get_cell_h(), w.ui.get_view_h());
        let top = (i / cols) as f32 * ch;
        let cur = -w.ui.get_scroll_y();
        if top < cur {
            self.scroll_to(st, top);
        } else if top + ch > cur + vh {
            self.scroll_to(st, top + ch - vh);
        }
    }

    fn lead(&mut self, st: &State, i: usize) {
        let Some(w) = &self.win else { return };
        let cols = w.ui.get_cols().max(1) as usize;
        let ch = w.ui.get_cell_h();
        self.scroll_to(st, (i / cols) as f32 * ch);
    }

    fn activate(&mut self, st: &mut State, i: usize) {
        match self.lib.activate(i) {
            Activated::Launch(a) => {
                let id = self.lib.apps[a].id.clone();
                self.close(st, true);
                if let Some(e) = st.shell.get::<Apps>().and_then(|x| x.by_id(&id)) {
                    apps::launch(e);
                }
            }
            Activated::Opened => self.push(st),
            Activated::Nothing => {}
        }
    }

    fn back(&mut self, st: &mut State) {
        if !self.text.is_empty() {
            self.text.clear();
            if let Some(w) = &self.win {
                w.ui.invoke_clear_field();
            }
            self.lib.set_query("");
            self.push(st);
        } else if self.lib.back(true) {
            self.close(st, true);
        } else {
            self.push(st);
            // (Glass: the folders are back where they were already)
            if st.shell.look.material {
                let s = self.lib.selected;
                self.reveal(st, s);
            }
        }
    }

    /// AppLibraryModel.menuItems: its shortcuts, then Open and Keep in Dock
    /// An app dragged with the mouse: out of the drawer, which closes so the
    /// dock is there to drop it on (24 Dec). It carries its .desktop file, so
    /// other apps can take it too; the dock is told which app it is
    fn drag_out(&mut self, st: &mut State, dx: f32, dy: f32) {
        if dx.hypot(dy) < 10.0 || !self.lib.showing_apps() || !st.shell.cfg["dock"]["enabled"].as_bool().unwrap_or(true) {
            return;
        }
        let Some((i, _, _)) = self.held else { return };
        let Some(id) = self.lib.visible().get(i.max(0) as usize).map(|&a| self.lib.apps[a].id.clone()) else { return };
        let Some(file) = model::desktop_file(&id) else { return };
        let Some(surface) = self.win.as_ref().map(|w| w.surface.clone()) else { return };
        self.held = None;
        self.timers[0].stop();
        let uri = format!("{}\r\n", apps::file_uri(&file.to_string_lossy()));
        if st.start_drag(&surface, vec![("text/uri-list".into(), uri.into_bytes()), (apps::DRAG_MIME.into(), id.clone().into_bytes())]) {
            st.shell.sender("dock")(Box::new(serde_json::json!({"appDrag": id})));
            self.close(st, true);
        }
    }

    fn menu_for(&mut self, st: &State, i: usize, x: f32, y: f32) {
        if !self.lib.showing_apps() {
            return;
        }
        let Some(&a) = self.lib.visible().get(i) else { return };
        let id = self.lib.apps[a].id.clone();
        let own = model::desktop_file(&id).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| model::actions(&t)).unwrap_or_default();
        let mut items = Vec::new();
        if !own.is_empty() {
            items.push(MenuItem { text: "Shortcuts".into(), header: true, act: None });
            for (n, e) in own {
                items.push(MenuItem { text: n, header: false, act: Some(Do::Action(id.clone(), e)) });
            }
        }
        items.push(MenuItem { text: "Actions".into(), header: true, act: None });
        items.push(MenuItem { text: "Open".into(), header: false, act: Some(Do::Open(id.clone())) });
        let pinned = Self::pinned(st).contains(&id);
        items.push(MenuItem { text: if pinned { "Remove from Dock" } else { "Keep in Dock" }.into(), header: false, act: Some(if pinned { Do::Unpin(id) } else { Do::Pin(id) }) });
        self.menu = Some(Menu { items, x, y, current: -1 });
    }

    fn menu_activate(&mut self, st: &mut State, row: i32) {
        let act = self.menu.as_mut().and_then(|m| if row >= 0 && (row as usize) < m.items.len() { m.items[row as usize].act.take() } else { None });
        self.menu = None;
        match act {
            Some(Do::Action(id, exec)) => {
                self.close(st, true);
                let dir = st.shell.get::<Apps>().and_then(|a| a.by_id(&id)).map(|e| e.dir.clone()).filter(|d| !d.is_empty());
                apps::run(apps::exec_argv(&exec), &id, dir);
            }
            Some(Do::Open(id)) => {
                self.close(st, true);
                if let Some(e) = st.shell.get::<Apps>().and_then(|a| a.by_id(&id)) {
                    apps::launch(e);
                }
            }
            Some(Do::Pin(id)) => wm::ask("apps.pin", serde_json::json!([id])),
            Some(Do::Unpin(id)) => wm::ask("apps.unpin", serde_json::json!([id])),
            None => {}
        }
        self.push(st);
        if let Some(w) = &self.win {
            if self.open {
                w.ui.invoke_focus_field();
            }
        }
    }

    fn key(&mut self, st: &mut State, t: &str, shift: bool) {
        if let Some(mn) = &mut self.menu {
            if is(t, Key::Escape) {
                self.menu = None;
                self.push(st);
            } else if is(t, Key::UpArrow) || is(t, Key::DownArrow) {
                let d = if is(t, Key::UpArrow) { -1 } else { 1 };
                let mut i = mn.current + d;
                while i >= 0 && (i as usize) < mn.items.len() && mn.items[i as usize].header {
                    i += d;
                }
                if i >= 0 && (i as usize) < mn.items.len() {
                    mn.current = i;
                }
                self.push(st);
            } else {
                let c = mn.current;
                self.menu_activate(st, c);
            }
            return;
        }
        let cols = self.win.as_ref().map(|w| w.ui.get_cols().max(1)).unwrap_or(1);
        if is(t, Key::Escape) {
            if self.fab {
                self.fab = false;
                self.push(st);
            } else {
                self.back(st);
            }
        } else if is(t, Key::Return) {
            let s = self.lib.selected;
            self.activate(st, s);
        } else if is(t, Key::Tab) {
            self.lib.toggle_view();
            self.push(st);
        } else if is(t, Key::Menu) || (shift && is(t, Key::F10)) {
            // the selected app's menu, under its icon
            if let Some(w) = &self.win {
                let (cols, cw, ch) = (w.ui.get_cols().max(1) as usize, w.ui.get_cell_w(), w.ui.get_cell_h());
                let i = self.lib.selected;
                let x = w.ui.get_grid_x() + (i % cols) as f32 * cw + cw / 2.0;
                let y = w.ui.get_grid_y() + (i / cols) as f32 * ch + w.ui.get_scroll_y() + 92.0;
                self.menu_for(st, i, x, y);
                self.push(st);
            }
        } else {
            let d = if is(t, Key::LeftArrow) {
                -1
            } else if is(t, Key::RightArrow) {
                1
            } else if is(t, Key::UpArrow) {
                -cols
            } else {
                cols
            };
            self.lib.step(d);
            self.push(st);
            let s = self.lib.selected;
            self.reveal(st, s);
        }
    }

    fn cats_for(st: &State) {
        let Some(a) = st.shell.get::<Apps>() else { return };
        let entries: Vec<apps::Entry> = a.entries.iter().filter(|e| !e.no_display).cloned().collect();
        let to = send(st);
        std::thread::spawn(move || {
            let out = entries
                .iter()
                .map(|e| {
                    let cats = model::desktop_file(&e.id).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| model::categories(&t)).unwrap_or_default();
                    model::app_of(e, cats)
                })
                .collect();
            to(Box::new(M::Cats(out)));
        });
    }

    fn glass(&mut self, st: &mut State) {
        let Some(w) = &mut self.win else { return };
        if !w.surface.mapped.get() || !st.shell.plugin || st.shell.look.material {
            return;
        }
        let ui = &w.ui;
        let p = ui.get_gopacity();
        let k = ui.get_gscale();
        let (x, y, gw, gh) = (ui.get_gx(), ui.get_gy(), ui.get_gw(), ui.get_gh());
        let (cx, cy) = (x + gw / 2.0, y + gh / 2.0);
        let mut shapes = vec![theme::glass_shape(&st.shell.look, cx - gw * k / 2.0, cy - gh * k / 2.0, gw * k, gh * k, 28.0 * k, p, 1.0)];
        // (the menu as it's drawn, going back to the pointer too)
        shapes.extend(theme::morph_glass(&st.shell.look, [ui.get_menu_at_x(), ui.get_menu_at_y(), ui.get_menu_at_w(), ui.get_menu_at_h(), ui.get_menu_at_r()], ui.get_menu_at_o() * p, 0.35));
        let key = format!("{shapes:?}");
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, &shapes);
            w.glass_sent = key;
        }
    }
}

impl Part for Launchpad {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        st.shell.want("apps");
        st.shell.want("icons");
    }

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.open(st, cmd.screen.clone()),
            "close" => self.close(st, false),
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
        self.look(st);
        if self.open {
            self.push(st);
        } else {
            self.warm_icons(st);
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.glass_sent.clear();
        }
        self.look(st);
    }

    // (the window made ahead and left unmapped, its first page's icons drawn)
    fn prewarm(&mut self, st: &mut State) {
        let Some(out) = st.likely_output() else { return };
        if self.win.is_none() && !self.open && self.window(st, &out) {
            if let Some(w) = &self.win {
                w.surface.hide();
            }
            self.warm_icons(st);
        }
    }

    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<Apps>() {
            Self::cats_for(st);
        } else if what == std::any::TypeId::of::<Icons>() && self.open {
            self.push(st);
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<IconsDone>() {
            Ok(d) => {
                self.icons.done(*d);
                if self.open {
                    self.push(st);
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Key(t, shift) => self.key(st, &t, shift),
            M::Edited(t) => {
                self.text = t;
                self.lib.set_query(&self.text);
                self.push(st);
            }
            M::Hovered(i) => {
                // (MouseArea.onEntered: lib.selected = index; only the
                // selection and a letter picked change)
                if self.lib.selected != i.max(0) as usize {
                    self.lib.select(i.max(0) as usize);
                    if let Some(w) = &self.win {
                        w.ui.set_selected(self.lib.selected as i32);
                        w.ui.set_picked(self.lib.picked.as_str().into());
                    }
                    self.warm_folder(st);
                }
            }
            M::Activate(i) => {
                if self.hold_fired {
                    self.hold_fired = false;
                } else {
                    self.activate(st, i.max(0) as usize);
                }
            }
            M::CellMenu(i, x, y) => {
                self.menu_for(st, i.max(0) as usize, x, y);
                self.push(st);
            }
            M::CellDown(i, x, y) => {
                self.held = Some((i, x, y));
                self.hold_fired = false;
                let to = send(st);
                self.timers[0].start(slint::TimerMode::SingleShot, Duration::from_millis(800), move || to(Box::new(M::Hold)));
            }
            M::CellUp => {
                self.timers[0].stop();
                self.held = None;
            }
            M::CellMoved(x, y) => self.drag_out(st, x, y),
            M::Hold => {
                // press and hold: its menu
                if let Some((i, x, y)) = self.held.take() {
                    self.hold_fired = true;
                    self.menu_for(st, i.max(0) as usize, x, y);
                    self.push(st);
                }
            }
            M::Back => self.back(st),
            M::View(v) => {
                self.lib.set_view(v);
                self.push(st);
            }
            M::Jump(k) => {
                if let Some(i) = self.lib.pick(k.max(0) as usize) {
                    self.push(st);
                    self.lead(st, i);
                }
            }
            M::FabToggle => {
                self.fab = !self.fab;
                self.push(st);
            }
            M::FabPick(k) => {
                self.fab = false;
                match k {
                    0 => {
                        self.close(st, true);
                        wm::ask("panels.openAppStore", serde_json::json!([]));
                    }
                    1 => {
                        self.lib.toggle_view();
                        self.push(st);
                    }
                    _ => {
                        self.close(st, true);
                        crate::shell::ask("panels.openSettings", serde_json::json!(["menubar", "Dock"]));
                    }
                }
                self.push(st);
            }
            M::MenuActivate(r) => self.menu_activate(st, r),
            M::MenuDismissed => {
                self.menu = None;
                self.push(st);
            }
            M::Dismissed => {
                if self.fab {
                    self.fab = false;
                    self.push(st);
                } else {
                    self.close(st, true);
                }
            }
            M::SheetClicked => {
                if self.fab {
                    self.fab = false;
                    self.push(st);
                }
            }
            M::Closed => self.closed(st),
            M::Cats(list) => {
                self.lib.set_apps(list);
                if self.open {
                    self.push(st);
                } else {
                    self.warm_icons(st);
                }
            }
            M::Scroll => self.glide_step(),
            M::Wheel(d) => self.wheel(st, d),
            M::WheelEnd => self.wheel_end(st),
            M::IntroEnd => {
                if let Some(w) = &self.win {
                    w.ui.set_entering(false);
                }
            }
        }
    }

    fn keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.open && self.menu.is_none() && self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.close(st, true);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let was = self.open;
            self.close(st, was);
            let w = self.win.take().unwrap();
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if let Some(n) = self.win.as_ref().filter(|w| Rc::ptr_eq(&w.surface, s)).map(|w| w.output.clone()) {
            self.output_removed(st, &n);
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        if let Some(w) = &mut self.win {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
            if let Some(a) = w.a11y.as_mut() {
                a.update(false, f);
            }
        }
        self.glass(st);
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.iter_mut().filter_map(|w| w.a11y.as_mut()).collect()
    }

    fn quit(&mut self, _st: &mut State) {
        if let Some(w) = &self.win {
            crate::services::hypr::Glass::clear_now(&w.output, NS);
        }
    }
}

/// Qt's SpringAnimation from 0 to 1 (`spring`, `damping`, `epsilon`, no
/// mass), `secs` in: its 16 ms steps (v += spring·diff − damping·v; x +=
/// v·0.016), the last one eased into the next. Where it is, and whether it
/// stopped.
fn qt_spring(spring: f32, damping: f32, epsilon: f32, secs: f32) -> (f32, bool) {
    let steps = secs * 1000.0 / 16.0;
    let (mut x, mut v) = (0.0f32, 0.0f32);
    for _ in 0..steps.floor() as usize {
        v += spring * (1.0 - x) - damping * v;
        x += v * 0.016;
        if (1.0 - x).abs() < epsilon && (v * 0.016).abs() < epsilon {
            return (1.0, true);
        }
        if steps > 600.0 {
            return (1.0, true);
        }
    }
    let v1 = v + spring * (1.0 - x) - damping * v;
    (x + v1 * 0.016 * steps.fract(), false)
}

/// A glyph as this crate's Slint takes it (tessera_core::wm::glyph)
fn wglyph(name: &str, material: bool, bold: bool) -> ui::WGlyph {
    let (text, family, scale) = tessera_core::wm::glyph(name, material, bold);
    ui::WGlyph { text, family, scale }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_opens_out_of_its_tile() {
        assert_eq!(folder_move(Some(None), Some(Some(3))), Some((3, true)));
        assert_eq!(folder_move(Some(Some(3)), Some(None)), Some((3, false)));
        // the drawer just opened; a search from a folder; the A–Z list; the same page again
        assert_eq!(folder_move(None, Some(None)), None);
        assert_eq!(folder_move(Some(Some(3)), None), None);
        assert_eq!(folder_move(None, Some(Some(3))), None);
        assert_eq!(folder_move(Some(None), Some(None)), None);
    }

    #[test]
    fn the_field_keeps_what_it_types() {
        let k = |t: Key| SharedString::from(t).to_string();
        let none = KeyCtx::default();
        let typed = KeyCtx { has_text: true, menu: false };
        assert!(handles(none, &k(Key::Tab), false) && handles(none, &k(Key::LeftArrow), false));
        assert!(!handles(typed, &k(Key::LeftArrow), false) && handles(typed, &k(Key::DownArrow), false));
        assert!(handles(none, &k(Key::F10), true) && !handles(none, &k(Key::F10), false));
        assert!(!handles(none, "a", false));
        assert!(handles(KeyCtx { has_text: true, menu: true }, " ", false));
    }

    #[test]
    fn a_fling_slows_as_qts_flickable() {
        // 1500 px/s at 1500 px/s²: one second, 750 px
        let (d, done) = fling_at(1500.0, 2.0);
        assert!((d - 750.0).abs() < 0.01 && done);
        let (half, done) = fling_at(-1500.0, 0.5);
        assert!((half + 562.5).abs() < 0.01 && !done);
        // never faster than maximumFlickVelocity
        assert!((fling_at(9000.0, 5.0).0 - 2500.0 * 2500.0 / 3000.0).abs() < 0.1);
    }

    #[test]
    fn the_scroll_spring_settles_like_qts() {
        // (AppDrawer's: springDefault's spring, damping 0.62, nearly critical)
        let (half, _) = qt_spring(6.08, 0.62, 0.001, 0.08);
        assert!(half > 0.4 && half < 0.8, "{half}");
        let (x, done) = qt_spring(6.08, 0.62, 0.001, 0.6);
        assert!(done && (x - 1.0).abs() < 1e-6);
        // it never runs past
        assert!((1..60).all(|i| qt_spring(6.08, 0.62, 0.001, i as f32 * 0.01).0 <= 1.0005));
    }
}
