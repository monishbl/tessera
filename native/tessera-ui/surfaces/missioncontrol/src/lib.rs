//! Mission Control (rust.surfaces: missioncontrol), both looks:
//! shell/modules/missioncontrol/MissionControl.qml. The spaces along the top
//! (plain containers with a tile per window; drag one sideways to put it
//! elsewhere, click to go there), the windows spread out below as pictures:
//! every space's, each app's together under its name (25 Dec; minimized ones
//! too), or the current space's alone in the grid that keeps them largest
//! (the switch over them, kept as overview.allSpaces); each with its name;
//! click one to focus it, anywhere else (or Escape) to close. App Exposé (Panels'
//! exposeApp, the dock's "Show All Windows"): only one app's windows from
//! every space (and minimized ones), each space's together under its name
//! (25 Dec), the app's name on top instead of the spaces.
//!
//! It opens through Panels ("missionControl", its panel name; RustUi.qml
//! maps it); RustWindows.qml tells it the app for App Exposé before it opens
//! (`{"to":"missioncontrol","expose":…}`) and the spaces' blocks.
//!
//! Window pictures: services::capture, once as it opens (Settings →
//! Overview → Window previews: Snapshot), or about 30 times a second while
//! it's open (Live and Hybrid: all of them are on the current space).
//!
//! The cards, their miniatures and the windows are `Rows` handed to the
//! window once: a refresh (a picture arriving, a live frame) changes only the
//! rows that differ, so the pictures and hovers stay.
//!
//! Not like the QML yet: the glass is the plugin's full-screen glass at the
//! user's Glass settings only as far as theme::glass_shape follows them (see
//! docs/rust-ui-glass-compare.md); a space's drag doesn't lift it out of the
//! bar toward another display (the QML's doesn't either).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod layout;

use tessera_core::services::apps::Apps;
use tessera_core::services::capture::Shot;
use tessera_core::services::clients::{Client, Windows};
use tessera_core::services::hypr::{Glass, Snapshot};
use tessera_core::services::icons::Icons;
use tessera_core::shell::{Command, Part};
use tessera_core::wm::{self, spaces, AppIcons, IconsDone, LiveTick, OverviewCfg, Thumbs, Wall, WallPicture};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use layout::Rect;
use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, SharedString};
use tessera_core::rows::Rows;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;

const NAME: &str = "missioncontrol";
/// The most bytes of window pictures kept between openings (they're large:
/// the current space's windows fill the screen)
const PICTURES: usize = 32 << 20;
pub const NS: &str = "tessera:missioncontrol";

enum M {
    Key(String),
    Pointer(String, f32, f32),
    Press(String, f32, f32, i32),
    Release(String, f32, f32, i32),
    Closed(String),
    /// a screen reader's activate (#540): a space's card, a window's tile
    ActivateSpace(i32),
    ActivateWindow(String),
    /// the switch: every space's windows, or this one's
    All(bool),
    /// a dropped space's windows had their time
    Landed,
}

#[derive(Clone, Debug, Default)]
enum Press {
    #[default]
    None,
    Space { id: i32, from: f32, moved: bool },
    Window(String),
    Switch(bool),
    Background,
    /// an app's panel, between its windows: nothing happens
    Panel,
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::MissionControlPanel,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    size: (f32, f32),
    cards: Vec<(i32, Rect)>,
    tiles: Vec<(String, Rect)>,
    panels: Vec<Rect>,
    press: Press,
    drag_space: i32,
    drop_on: i32,
    /// a dropped space stays where it was let go until its windows are there
    landing: Option<wm::Landing>,
    land_timer: slint::Timer,
    l_aside: Rows<f32>,
    l_cards: Rows<ui::McCard>,
    l_minis: HashMap<i32, Rows<ui::McMini>>,
    l_tiles: Rows<ui::McTile>,
    l_groups: Rows<ui::McGroup>,
    /// the window the keys chose (its address; "" none): ringed as the
    /// hovered one is
    kbd: String,
    /// something changed while a space was dragged: laid out once it's let go
    waiting: bool,
}

#[derive(Default)]
pub struct MissionControl {
    wins: Vec<Win>,
    open: Option<String>,
    /// App Exposé: the app it shows (kept while it animates out)
    expose: String,
    /// what the shell said last (Panels.exposeApp)
    told: String,
    info: spaces::Info,
    icons: AppIcons,
    thumbs: Thumbs,
    wall: Wall,
}

fn send(st: &State) -> impl Fn(Box<dyn Any + Send>) + Clone + 'static {
    st.shell.sender(NAME)
}

/// A window's app is the one App Exposé is for (its class, or its entry's id)
pub fn of_app(apps: Option<&Apps>, class: &str, app: &str) -> bool {
    class == app || apps.and_then(|a| a.entry_for(class)).is_some_and(|e| e.id == app)
}

/// Every space's windows, or only the current one's (overview.allSpaces)
/// A button is down (a space dragged, a window about to be let go on): the
/// cards and tiles stay where they are
fn holds(p: &Press) -> bool {
    !matches!(p, Press::None)
}

fn all_spaces(cfg: &serde_json::Value) -> bool {
    cfg["overview"]["allSpaces"].as_bool().unwrap_or(true)
}

/// The windows by app, (its entry's id or its class, its windows): the app
/// used last first, its windows by their space, then as they were used
pub fn by_app<'a>(list: Vec<&'a Client>, apps: Option<&Apps>) -> Vec<(String, Vec<&'a Client>)> {
    let mut g: Vec<(String, Vec<&Client>)> = Vec::new();
    for c in list {
        let app = apps.and_then(|a| a.entry_for(&c.class)).map_or_else(|| c.class.clone(), |e| e.id.clone());
        match g.iter_mut().find(|(a, _)| *a == app) {
            Some((_, w)) => w.push(c),
            None => g.push((app, vec![c])),
        }
    }
    g.sort_by_key(|(_, w)| w.iter().map(|c| c.focus_history_id).min());
    for (_, w) in &mut g {
        // (minimized ones last)
        w.sort_by_key(|c| (c.workspace.id <= 0, c.workspace.id, c.focus_history_id));
    }
    g
}

/// App Exposé: one app's windows by space, (its id, 0 the minimized ones;
/// its windows, the last used first): the spaces in their order (`number`),
/// the minimized ones last
pub fn by_space<'a>(list: Vec<&'a Client>, number: impl Fn(i32) -> i32) -> Vec<(i32, Vec<&'a Client>)> {
    let mut g: Vec<(i32, Vec<&Client>)> = Vec::new();
    for c in list {
        let id = if c.aside() { 0 } else { c.workspace.id };
        match g.iter_mut().find(|(i, _)| *i == id) {
            Some((_, w)) => w.push(c),
            None => g.push((id, vec![c])),
        }
    }
    g.sort_by_key(|(id, _)| (*id == 0, number(*id), *id));
    g.iter_mut().for_each(|(_, w)| w.sort_by_key(|c| c.focus_history_id));
    g
}

/// The windows it shows: one app's from every space (and set aside), every
/// app's (`all`), or the current space's
pub fn windows_for<'a>(wins: &'a Windows, apps: Option<&Apps>, expose: &str, all: bool, active: i32) -> Vec<&'a Client> {
    wins.clients
        .iter()
        .filter(|c| c.size.0 > 0 && c.size.1 > 0)
        .filter(|c| if expose.is_empty() && !all { c.workspace.id == active } else { (c.workspace.id > 0 || c.aside()) && (expose.is_empty() || of_app(apps, &c.class, expose)) })
        .collect()
}

impl MissionControl {
    fn data(st: &State) -> (Windows, Snapshot) {
        (st.shell.get::<Windows>().cloned().unwrap_or_default(), st.shell.get::<Snapshot>().cloned().unwrap_or_default())
    }

    fn window(&mut self, st: &mut State, output: &str) -> Option<usize> {
        if let Some(i) = self.wins.iter().position(|w| w.output == output) {
            return Some(i);
        }
        let wl_output = st.output_named(output)?;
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
        let ui = ui::MissionControlPanel::new().expect("MissionControlPanel");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let to = send(st);
        {
            let to = to.clone();
            // Esc closes; the arrows, Tab and Enter choose a window (#534)
            ui.on_key(move |t| {
                let ours = [Key::Escape, Key::LeftArrow, Key::RightArrow, Key::UpArrow, Key::DownArrow, Key::Tab, Key::Backtab, Key::Return].iter().any(|k| t.as_str() == SharedString::from(*k).as_str()) || t.as_str() == " ";
                if ours {
                    to(Box::new(M::Key(t.to_string())));
                }
                ours
            });
        }
        let o = output.to_string();
        {
            let (to, o) = (to.clone(), o.clone());
            ui.on_pointer(move |x, y, _| to(Box::new(M::Pointer(o.clone(), x, y))));
        }
        {
            let (to, o) = (to.clone(), o.clone());
            ui.on_press(move |x, y, b| to(Box::new(M::Press(o.clone(), x, y, b))));
        }
        {
            let (to, o) = (to.clone(), o.clone());
            ui.on_release(move |x, y, b| to(Box::new(M::Release(o.clone(), x, y, b))));
        }
        {
            let (to, o) = (to.clone(), o.clone());
            ui.on_closed(move || to(Box::new(M::Closed(o.clone()))));
        }
        {
            let to = to.clone();
            ui.on_activate_space(move |id| to(Box::new(M::ActivateSpace(id))));
        }
        {
            let to = to.clone();
            ui.on_activate_window(move |a| to(Box::new(M::ActivateWindow(a.to_string()))));
        }
        {
            let to = to.clone();
            ui.on_show_all(move |all| to(Box::new(M::All(all))));
        }
        let (l_cards, l_tiles, l_groups) = (Rows::new(), Rows::new(), Rows::new());
        ui.set_groups(l_groups.model());
        ui.set_cards(l_cards.model());
        ui.set_tiles(l_tiles.model());
        ui.show().expect("show mission control");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        let l_aside: Rows<f32> = Rows::default();
        ui.set_aside(l_aside.model());
        self.wins.push(Win { output: output.into(), surface, ui, a11y, glass_sent: String::new(), size: (1920.0, 1080.0), cards: Vec::new(), tiles: Vec::new(), panels: Vec::new(), press: Press::None, drag_space: 0, drop_on: 0, landing: None, land_timer: Default::default(), l_aside, l_cards, l_minis: HashMap::new(), l_tiles, l_groups, waiting: false, kbd: String::new() });
        let i = self.wins.len() - 1;
        self.look(st, i);
        Some(i)
    }

    fn look(&mut self, st: &State, i: usize) {
        let w = &self.wins[i];
        w.ui.set_glass_fill(crate::wm::glass_fill(st.shell.plugin, st.shell.look.dark));
        let t = w.ui.global::<ui::Theme>();
        self.icons.restyle(st, t.get_accent(), t.get_m3_primary_container(), t.get_m3_on_primary_container());
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        let (wins, _) = Self::data(st);
        let Some(out) = screen.or_else(|| wins.focused_monitor().map(|m| m.name.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone())) else { return };
        if let Some(prev) = self.open.clone().filter(|p| *p != out) {
            self.hide_now(st, &prev);
        }
        let Some(i) = self.window(st, &out) else { return };
        self.open = Some(out);
        self.expose = self.told.clone();
        // (the last opening's pictures show at once; each is taken again, 24 Dec)
        // (first the windows as they are: news waits while something animates)
        self.thumbs.follow(&wins.clients);
        self.thumbs.reopen();
        self.want_wallpaper(st);
        let w = &mut self.wins[i];
        w.press = Press::None;
        w.drag_space = 0;
        w.drop_on = 0;
        w.landing = None;
        w.kbd.clear();
        // (and in the window: last time's ring, or a space left mid-drag,
        // showed until the pointer moved)
        w.ui.set_drag_dx(0.0);
        w.ui.set_moving(false);
        Self::push(w, "");
        w.ui.set_shown(true);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        st.set_input_region(&w.surface, None);
        w.surface.show(0, 0);
        w.ui.invoke_focus_keys();
        self.rebuild(st);
    }

    /// The wallpaper: behind the spaces' windows (overview.wallpapers), and
    /// in Material the whole background, dimmed (as the Overview's), so it's
    /// large enough for both
    fn want_wallpaper(&mut self, st: &State) {
        if OverviewCfg::read(&st.shell.cfg).wallpapers || st.shell.look.material {
            self.wall.want(st, NAME, (960, 540));
        }
    }

    fn close(&mut self, st: &mut State, tell: bool) {
        let Some(out) = self.open.take() else { return };
        self.thumbs.rest();
        if let Some(w) = self.wins.iter().find(|w| w.output == out) {
            w.ui.set_shown(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            st.set_input_region(&w.surface, Some(&[]));
            w.surface.layer.commit();
        }
        if tell {
            crate::shell::closed(NAME);
        }
    }

    fn hide_now(&mut self, st: &mut State, out: &str) {
        if let Some(w) = self.wins.iter_mut().find(|w| w.output == out) {
            w.ui.set_shown(false);
            w.surface.hide();
            st.shell.glass.set(&w.output, NS, &[]);
            w.glass_sent.clear();
            // (its rows let go of the pictures: the store keeps what it may)
            w.l_tiles.set(Vec::new());
            w.l_groups.set(Vec::new());
            for r in w.l_minis.values() {
                r.set(Vec::new());
            }
        }
    }

    fn closed(&mut self, st: &mut State, out: &str) {
        if self.open.as_deref() == Some(out) {
            return;
        }
        self.hide_now(st, out);
    }

    fn rebuild(&mut self, st: &mut State) {
        let Some(out) = self.open.clone() else { return };
        let Some(i) = self.wins.iter().position(|w| w.output == out) else { return };
        // (a picture arriving, a window closing: nothing moves under the
        // pointer while a space is dragged; 25 Dec)
        if holds(&self.wins[i].press) {
            self.wins[i].waiting = true;
            return;
        }
        self.wins[i].waiting = false;
        let (wins, snap) = Self::data(st);
        // (a space just dropped stands as dropped till its windows are there)
        if let Some(l) = &self.wins[i].landing {
            if !l.done(&wins.clients) {
                return;
            }
            let w = &mut self.wins[i];
            (w.landing, w.drag_space, w.drop_on) = (None, 0, 0);
            Self::push(w, "");
        }
        // (workspaces.numbering: the numbers the cards' titles show)
        self.info.renumber(&snap);
        let cfg = OverviewCfg::read(&st.shell.cfg);
        let apps = st.shell.get::<Apps>();
        let size = {
            let s = self.wins[i].surface.logical_size();
            if s.0 > 0 { (s.0 as f32, s.1 as f32) } else { wins.monitor(&out).map(|m| m.logical()).unwrap_or((1920.0, 1080.0)) }
        };
        let scale = self.wins[i].ui.window().scale_factor().max(1.0);
        let active = snap.active.get(&out).copied().unwrap_or(1);
        let mon = wins.monitor(&out).cloned().unwrap_or_default();
        // The spaces that exist and the current one, in this display's
        // order: the Overview's list (spaces::Info::shown_for)
        let ids: Vec<i32> = self.info.shown_for(&out, &snap);
        let cards = layout::cards(ids.len(), size);
        let all = self.expose.is_empty() && all_spaces(&st.shell.cfg);
        // (the cards' own width: narrower when many spaces share the bar)
        let s = cards.first().map_or(layout::CARD_W, |r| r.w) / size.0.max(1.0);
        let mut card_minis: Vec<(i32, Vec<ui::McMini>)> = Vec::new();
        let mut card_ui: Vec<ui::McCard> = ids
            .iter()
            .zip(&cards)
            .map(|(&id, r)| {
                let minis: Vec<ui::McMini> = wins
                    .clients
                    .iter()
                    .filter(|c| c.workspace.id == id && c.size.0 > 0)
                    .map(|c| {
                        let h = c.size.1 as f32 * s;
                        let w = c.size.0 as f32 * s;
                        let icon = self.icons.get(st, &c.class, 20f32.min(h * 0.6), scale, false);
                        // the window as it last looked (taken once as it opens; a
                        // space not shown keeps its last frame). The current
                        // space's are asked below, larger, for the stage.
                        if self.expose.is_empty() && !all && id != active {
                            self.thumbs.ask(st, NAME, &c.address, ((w * scale).ceil().max(1.0) as u32, (h * scale).ceil().max(1.0) as u32));
                        }
                        let pic = self.thumbs.small(&c.address).cloned();
                        ui::McMini { x: (c.at.0 - mon.x) as f32 * s, y: (c.at.1 - mon.y) as f32 * s, w, h, has_icon: icon.is_some(), icon: icon.unwrap_or_default(), has_picture: pic.is_some(), picture: pic.unwrap_or_default() }
                    })
                    .collect();
                card_minis.push((id, minis));
                ui::McCard { id, x: r.x, w: r.w, h: r.h, title: self.info.title(id, &out, "Space").into(), current: id == active, minis: ModelRc::default() }
            })
            .collect();
        let mut list = windows_for(&wins, apps, &self.expose, all, active);
        let stage = layout::stage(size);
        let sizes = |l: &[&Client]| l.iter().map(|c| (c.size.0 as f32, c.size.1 as f32)).collect::<Vec<_>>();
        let mut panels: Vec<ui::McGroup> = Vec::new();
        let rects = if all {
            let apart = by_app(list, apps);
            let placed = layout::grouped(&apart.iter().map(|(_, w)| sizes(w)).collect::<Vec<_>>(), stage);
            for ((app, w), (r, _)) in apart.iter().zip(&placed) {
                let e = apps.and_then(|a| a.by_id(app).or_else(|| a.entry_for(app)));
                let icon = self.icons.get(st, &w[0].class, 24.0, scale, false);
                panels.push(ui::McGroup {
                    app: app.as_str().into(),
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    name: e.map(|e| e.name.as_str()).filter(|n| !n.is_empty()).unwrap_or(app).into(),
                    count: if w.len() > 1 { w.len().to_string().into() } else { SharedString::default() },
                });
            }
            list = apart.into_iter().flat_map(|(_, w)| w).collect();
            placed.into_iter().flat_map(|(_, t)| t).collect()
        } else if !self.expose.is_empty() {
            let apart = by_space(list, |id| self.info.number(id));
            let placed = layout::grouped(&apart.iter().map(|(_, w)| sizes(w)).collect::<Vec<_>>(), stage);
            for ((id, w), (r, _)) in apart.iter().zip(&placed) {
                panels.push(ui::McGroup {
                    app: format!("space:{id}").into(),
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    has_icon: false,
                    icon: Default::default(),
                    name: if *id == 0 { "Minimized".into() } else { self.info.title(*id, &out, "Space").into() },
                    count: if w.len() > 1 { w.len().to_string().into() } else { SharedString::default() },
                });
            }
            list = apart.into_iter().flat_map(|(_, w)| w).collect();
            placed.into_iter().flat_map(|(_, t)| t).collect()
        } else {
            layout::tiles(&sizes(&list), stage)
        };
        let live = self.open.is_some() && (cfg.previews == "live" || cfg.previews == "hybrid");
        let mut live_set = HashMap::new();
        let tiles: Vec<ui::McTile> = list
            .iter()
            .zip(&rects)
            .map(|(c, r)| {
                let max = ((r.w * scale).ceil() as u32, (r.h * scale).ceil() as u32);
                self.thumbs.ask(st, NAME, &c.address, max);
                // (the others' spaces aren't drawn: they stay as they are)
                if live && (!all || c.workspace.id == active) {
                    live_set.insert(c.address.clone(), max);
                }
                let pic = self.thumbs.images.get(&c.address).cloned();
                let icon = self.icons.get(st, &c.class, 40.0, scale, false);
                let chip = self.icons.get(st, &c.class, 20.0, scale, false);
                ui::McTile {
                    address: c.address.as_str().into(),
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    has_picture: pic.is_some(),
                    picture: pic.unwrap_or_default(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    chip_icon: chip.unwrap_or_default(),
                    title: match self.info.window(&c.address, &c.title) {
                        "" => c.class.as_str().into(),
                        t => t.into(),
                    },
                    space: if !all {
                        // (App Exposé: its panel says it)
                        SharedString::default()
                    } else if c.aside() {
                        "Minimized".into()
                    } else {
                        self.info.title(c.workspace.id, &out, "Space").into()
                    },
                }
            })
            .collect();
        self.thumbs.set_live(st, NAME, live_set);
        // App Exposé's header
        let entry = apps.and_then(|a| a.by_id(&self.expose).or_else(|| a.entry_for(&self.expose))).cloned();
        let expose_icon = if self.expose.is_empty() { None } else { self.icons.get(st, entry.as_ref().map(|e| e.id.as_str()).unwrap_or(&self.expose), 40.0, scale, true) };
        self.icons.flush(send(st));
        let w = &mut self.wins[i];
        w.size = size;
        w.cards = ids.iter().copied().zip(cards.iter().copied()).collect();
        w.tiles = list.iter().map(|c| c.address.clone()).zip(rects.iter().copied()).collect();
        w.panels = panels.iter().map(|p| Rect { x: p.x, y: p.y, w: p.w, h: p.h }).collect();
        w.l_minis.retain(|id, _| ids.contains(id));
        for (id, m) in card_minis {
            let rows = w.l_minis.entry(id).or_default();
            rows.set(m);
            if let Some(c) = card_ui.iter_mut().find(|c| c.id == id) {
                c.minis = rows.model();
            }
        }
        w.l_cards.set_keyed(card_ui, |c| c.id);
        w.l_tiles.set_keyed(tiles, |t| t.address.clone());
        w.l_groups.set_keyed(panels, |g| g.app.clone());
        let ui = &w.ui;
        ui.set_stage_x(stage.x);
        ui.set_stage_y(stage.y);
        ui.set_stage_w(stage.w);
        ui.set_stage_h(stage.h);
        ui.set_current_ws(active);
        ui.set_all(all);
        let sw = layout::switch(size);
        ui.set_switch_x(sw.x);
        ui.set_switch_y(sw.y);
        ui.set_switch_w(sw.w);
        ui.set_switch_h(sw.h);
        ui.set_expose(!self.expose.is_empty());
        ui.set_expose_name(entry.map(|e| e.name).filter(|n| !n.is_empty()).unwrap_or_else(|| self.expose.clone()).into());
        let n = list.len();
        ui.set_expose_count(format!("{n} {}", if n == 1 { "window" } else { "windows" }).into());
        ui.set_expose_icon(expose_icon.unwrap_or_default());
        let wall = self.wall.on(&w.output);
        ui.set_wallpapers(cfg.wallpapers && wall.is_some());
        ui.set_has_wallpaper(wall.is_some());
        ui.set_wallpaper(wall.unwrap_or_default());
    }

    fn push(w: &Win, hover: &str) {
        w.ui.set_hover_win(hover.into());
        w.ui.set_landing(w.landing.is_some());
        w.ui.set_gliding(w.drag_space > 0 || !matches!(w.press, Press::None));
        w.ui.set_drag_space(w.drag_space);
        // (the others step aside for it: wm::make_way)
        let at = |id: i32| w.cards.iter().position(|(c, _)| *c == id);
        let way = match (at(w.drag_space), at(w.drop_on)) {
            (Some(a), Some(b)) => wm::make_way(w.cards.len(), a, b),
            _ => (0..w.cards.len()).collect(),
        };
        w.l_aside.set(way.iter().enumerate().map(|(i, k)| w.cards[*k].1.x - w.cards[i].1.x).collect());
        w.ui.set_cursor(if w.drag_space > 0 { "grabbing".into() } else if !hover.is_empty() { "pointer".into() } else { "default".into() });
    }

    fn card_at(w: &Win, x: f32, y: f32, expose: bool) -> Option<i32> {
        if expose {
            return None;
        }
        // (the card only, as the QML's MouseArea: a click on its title is the background's)
        w.cards.iter().find(|(_, r)| r.has(x, y)).map(|(id, _)| *id)
    }

    /// The half of the switch there: every space's windows, or this one's
    fn switch_at(w: &Win, x: f32, y: f32, expose: bool) -> Option<bool> {
        let r = layout::switch(w.size);
        (!expose && r.has(x, y)).then_some(x < r.x + r.w / 2.0)
    }

    fn show_all(&mut self, st: &mut State, all: bool) {
        if all == all_spaces(&st.shell.cfg) {
            return;
        }
        if let Some(w) = self.open.as_ref().and_then(|o| self.wins.iter_mut().find(|w| w.output == *o)) {
            w.ui.set_moving(true);
            w.kbd.clear();
            Self::push(w, "");
        }
        // (config_changed lays them out)
        tessera_core::cfgfile::set_config("overview.allSpaces", serde_json::json!(all));
    }

    fn tile_at(w: &Win, x: f32, y: f32) -> Option<String> {
        w.tiles.iter().rev().find(|(_, r)| r.has(x, y)).map(|(a, _)| a.clone())
    }

    fn pointer(&mut self, out: &str, x: f32, y: f32) {
        let expose = !self.expose.is_empty();
        let Some(w) = self.wins.iter_mut().find(|w| w.output == out) else { return };
        if self.open.as_deref() != Some(out) {
            return;
        }
        if let Press::Space { id, from, moved } = w.press.clone() {
            let dx = x - from;
            if moved || dx.abs() > 8.0 {
                w.press = Press::Space { id, from, moved: true };
                w.drag_space = id;
                w.ui.set_drag_dx(dx);
                let cx = w.cards.iter().find(|(c, _)| *c == id).map(|(_, r)| r.x + r.w / 2.0 + dx).unwrap_or(x);
                w.drop_on = w.cards.iter().min_by(|a, b| (a.1.x + a.1.w / 2.0 - cx).abs().total_cmp(&(b.1.x + b.1.w / 2.0 - cx).abs())).map(|(c, _)| *c).unwrap_or(0);
            }
            Self::push(w, "");
            return;
        }
        let hover = Self::tile_at(w, x, y).unwrap_or_default();
        // (the pointer moved: the keys' choice gives way to it)
        w.kbd.clear();
        let sw = Self::switch_at(w, x, y, expose);
        w.ui.set_switch_hover(sw.map_or(-1, |all| if all { 0 } else { 1 }));
        let over_card = Self::card_at(w, x, y, expose).is_some() || sw.is_some();
        Self::push(w, &hover);
        if over_card {
            w.ui.set_cursor("pointer".into());
        }
    }

    fn press(&mut self, out: &str, x: f32, y: f32, b: i32) {
        let expose = !self.expose.is_empty();
        let Some(w) = self.wins.iter_mut().find(|w| w.output == out) else { return };
        if b != 0 {
            return;
        }
        w.press = if let Some(id) = Self::card_at(w, x, y, expose) {
            Press::Space { id, from: x, moved: false }
        } else if let Some(a) = Self::tile_at(w, x, y) {
            Press::Window(a)
        } else if let Some(all) = Self::switch_at(w, x, y, expose) {
            Press::Switch(all)
        } else if w.panels.iter().any(|r| r.has(x, y)) {
            Press::Panel
        } else {
            Press::Background
        };
    }

    fn release(&mut self, st: &mut State, out: &str, x: f32, y: f32, b: i32) {
        let Some(i) = self.wins.iter().position(|w| w.output == out) else { return };
        if b == 1 || b == 2 {
            return;
        }
        let press = std::mem::take(&mut self.wins[i].press);
        self.released(st, i, press, out, x, y, b == 3);
        // (what waited for the drag; one landing waits for its windows itself)
        if self.wins.iter().any(|w| w.output == out && w.waiting) {
            self.rebuild(st);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn released(&mut self, st: &mut State, i: usize, press: Press, out: &str, x: f32, y: f32, cancel: bool) {
        let _ = out;
        match press {
            Press::Space { id, moved, .. } => {
                let w = &mut self.wins[i];
                if moved {
                    if !cancel && w.drop_on > 0 && w.drop_on != id {
                        let order: Vec<i32> = w.cards.iter().map(|(c, _)| *c).collect();
                        wm::ask("spaces.move", serde_json::json!([order, id, w.drop_on]));
                        let clients = Self::data(st).0;
                        w.landing = wm::Landing::new(&order, id, w.drop_on, &clients.clients);
                        let x = |i: i32| w.cards.iter().find(|(c, _)| *c == i).map_or(0.0, |(_, r)| r.x);
                        if w.landing.is_some() {
                            w.ui.set_drag_dx(x(w.drop_on) - x(id));
                            let to = send(st);
                            w.land_timer.start(slint::TimerMode::SingleShot, wm::Landing::WAIT + std::time::Duration::from_millis(20), move || to(Box::new(M::Landed)));
                            Self::push(w, "");
                            return;
                        }
                    }
                    w.drag_space = 0;
                    w.drop_on = 0;
                    w.ui.set_drag_dx(0.0);
                    Self::push(w, "");
                } else if !cancel {
                    self.go(st, id);
                }
            }
            Press::Window(a) => {
                if !cancel && Self::tile_at(&self.wins[i], x, y).as_deref() == Some(a.as_str()) {
                    self.focus_window(st, &a);
                }
            }
            Press::Background => {
                if !cancel {
                    self.close(st, true);
                }
            }
            Press::Switch(all) => {
                if !cancel && Self::switch_at(&self.wins[i], x, y, !self.expose.is_empty()) == Some(all) {
                    self.show_all(st, all);
                }
            }
            Press::Panel | Press::None => {}
        }
    }

    /// To a space: its windows spread out next, or, with every space's shown
    /// already, it closes on it
    fn go(&mut self, st: &mut State, id: i32) {
        if all_spaces(&st.shell.cfg) {
            self.close(st, true);
        }
        crate::services::hypr::focus_workspace(id);
    }

    /// The keys (#534): Esc closes; the arrows move to the nearest window
    /// that way, Tab and Shift+Tab go through them in order (the first key
    /// chooses the first, or the last), Enter or Space focuses it
    fn key(&mut self, st: &mut State, t: &str) {
        let is = |k: Key| t == SharedString::from(k).as_str();
        if is(Key::Escape) {
            self.close(st, true);
            return;
        }
        let Some(out) = self.open.clone() else { return };
        let Some(w) = self.wins.iter_mut().find(|w| w.output == out) else { return };
        if is(Key::Return) || t == " " {
            let a = w.kbd.clone();
            if w.tiles.iter().any(|(t, _)| *t == a) {
                self.focus_window(st, &a);
            }
            return;
        }
        let n = w.tiles.len();
        if n == 0 {
            return;
        }
        let rects: Vec<Rect> = w.tiles.iter().map(|(_, r)| *r).collect();
        let at = w.tiles.iter().position(|(a, _)| *a == w.kbd);
        let dir = if is(Key::LeftArrow) { (-1, 0) } else if is(Key::RightArrow) { (1, 0) } else if is(Key::UpArrow) { (0, -1) } else if is(Key::DownArrow) { (0, 1) } else { (0, 0) };
        let next = match at {
            None => Some(if is(Key::Backtab) || is(Key::LeftArrow) || is(Key::UpArrow) { n - 1 } else { 0 }),
            Some(a) if is(Key::Tab) => Some((a + 1) % n),
            Some(a) if is(Key::Backtab) => Some((a + n - 1) % n),
            Some(a) if dir != (0, 0) => layout::nearest(&rects, a, dir),
            Some(_) => None,
        };
        if let Some(k) = next {
            w.kbd = w.tiles[k].0.clone();
            let kbd = w.kbd.clone();
            Self::push(w, &kbd);
        }
    }

    /// MissionControl.focusWindow: a minimized (or set aside) one comes
    /// back; one on another space (App Exposé) takes you there
    fn focus_window(&mut self, st: &mut State, address: &str) {
        self.close(st, true);
        let (wins, _) = Self::data(st);
        match wins.clients.iter().find(|c| c.address == address) {
            Some(c) if c.aside() => wm::ask("apps.show", serde_json::json!([address])),
            _ => crate::services::clients::focus(address),
        }
    }

    fn glass(&mut self, st: &mut State) {
        let look = st.shell.look.clone();
        for w in &mut self.wins {
            if !w.surface.mapped.get() || !st.shell.plugin || look.material {
                continue;
            }
            let p = w.ui.get_progress().clamp(0.0, 1.0);
            // borderless: no lens, no rim (MissionControl.qml's Glass)
            let mut s = theme::shadow_margin(theme::glass_shape(&look, 0.0, 0.0, w.size.0, w.size.1, 0.0, p, 0.0), 0.0);
            s[11] = 0.0;
            let shapes = [s];
            let key = tessera_core::theme::glass_key(&shapes);
            if key != w.glass_sent {
                st.shell.glass.set(&w.output, NS, &shapes);
                w.glass_sent = key;
            }
        }
    }
}

impl Part for MissionControl {
    // (the window it keeps while closed, made ahead and left unmapped)
    fn prewarm(&mut self, st: &mut State) {
        let Some(out) = st.likely_output() else { return };
        if self.wins.is_empty() {
            if let Some(i) = self.window(st, &out) {
                self.wins[i].surface.hide();
            }
        }
    }

    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        for s in ["clients", "hypr", "apps", "icons"] {
            st.shell.want(s);
        }
        self.thumbs.keep = PICTURES;
        self.info.count = wm::workspace_count(&st.shell.cfg);
        self.info.open = wm::spaces_open(&st.shell.cfg);
    }

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.open(st, cmd.screen.clone()),
            "close" => self.close(st, false),
            _ => {}
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        self.info.count = wm::workspace_count(&st.shell.cfg);
        self.info.open = wm::spaces_open(&st.shell.cfg);
        for i in 0..self.wins.len() {
            if look {
                st.shell.apply_theme(&self.wins[i].ui.global::<ui::Theme>());
                self.wins[i].glass_sent.clear();
            }
            self.look(st, i);
        }
        if self.open.is_some() {
            self.want_wallpaper(st);
        }
        self.rebuild(st);
    }

    fn plugin_changed(&mut self, st: &mut State) {
        for i in 0..self.wins.len() {
            st.shell.apply_theme(&self.wins[i].ui.global::<ui::Theme>());
            self.wins[i].glass_sent.clear();
            self.look(st, i);
        }
    }

    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<Windows>() {
            if let Some(w) = st.shell.get::<Windows>() {
                self.thumbs.follow(&w.clients);
            }
        }
        // (a button down: `rebuild` waits for it, and it was never shown before)
        if self.open.is_some() && (what == std::any::TypeId::of::<Windows>() || what == std::any::TypeId::of::<Snapshot>() || what == std::any::TypeId::of::<Icons>() || what == std::any::TypeId::of::<Apps>()) {
            self.rebuild(st);
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<serde_json::Value>() {
            Ok(v) => {
                if v["spaces"].is_object() {
                    self.info = spaces::Info::from_json(&v["spaces"], wm::workspace_count(&st.shell.cfg));
                    self.info.open = wm::spaces_open(&st.shell.cfg);
                    self.rebuild(st);
                }
                if let Some(app) = v["expose"].as_str() {
                    self.told = app.to_string();
                    // (opened already: it switches to that app's windows)
                    if !app.is_empty() && self.open.is_some() {
                        self.expose = app.to_string();
                        self.rebuild(st);
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Shot>() {
            Ok(s) => {
                if self.thumbs.got(*s) {
                    self.rebuild(st);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<IconsDone>() {
            Ok(d) => {
                self.icons.done(*d);
                self.rebuild(st);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<LiveTick>() {
            Ok(_) => {
                self.thumbs.tick(st, NAME);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<WallPicture>() {
            Ok(p) => {
                self.wall.got(*p);
                self.rebuild(st);
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Key(t) => self.key(st, &t),
            M::Pointer(o, x, y) => self.pointer(&o, x, y),
            M::Press(o, x, y, b) => {
                // (one still landing: done, the pointer has something new)
                if let Some(l) = self.wins.iter_mut().find(|w| w.output == o).and_then(|w| w.landing.as_mut()) {
                    l.to.clear();
                    self.rebuild(st);
                }
                self.press(&o, x, y, b)
            }
            M::Release(o, x, y, b) => self.release(st, &o, x, y, b),
            M::Closed(o) => self.closed(st, &o),
            M::Landed => self.rebuild(st),
            M::All(all) => self.show_all(st, all),
            // (as a click on them does)
            M::ActivateSpace(id) => {
                if id > 0 {
                    self.go(st, id);
                }
            }
            M::ActivateWindow(a) => {
                if !a.is_empty() {
                    self.focus_window(st, &a);
                }
            }
        }
    }

    fn keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.wins.iter().any(|w| Rc::ptr_eq(&w.surface, s) && self.open.as_deref() == Some(w.output.as_str())) {
            self.close(st, true);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if let Some(i) = self.wins.iter().position(|w| w.output == name) {
            if self.open.as_deref() == Some(name) {
                self.close(st, true);
            }
            let w = self.wins.remove(i);
            Glass::clear_now(&w.output, NS);
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if let Some(n) = self.wins.iter().find(|w| Rc::ptr_eq(&w.surface, s)).map(|w| w.output.clone()) {
            self.output_removed(st, &n);
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        for w in &mut self.wins {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
            if let Some(a) = w.a11y.as_mut() {
                a.update(false, f);
            }
        }
        self.glass(st);
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.wins.iter_mut().filter_map(|w| w.a11y.as_mut()).collect()
    }

    fn quit(&mut self, _st: &mut State) {
        for w in &self.wins {
            Glass::clear_now(&w.output, NS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::apps::Entry;
    use crate::services::clients::WsRef;

    fn c(addr: &str, class: &str, ws: (i32, &str)) -> Client {
        Client { address: addr.into(), class: class.into(), size: (800, 600), workspace: WsRef { id: ws.0, name: ws.1.into() }, ..Default::default() }
    }

    #[test]
    fn a_button_down_holds_the_layout() {
        assert!(holds(&Press::Space { id: 2, from: 10.0, moved: true }));
        assert!(holds(&Press::Window("0x1".into())) && !holds(&Press::None));
    }

    #[test]
    fn the_current_space_or_one_apps_windows() {
        let w = Windows { clients: vec![c("1", "foot", (1, "1")), c("2", "firefox", (1, "1")), c("3", "foot", (2, "2")), c("4", "foot", (-99, "special:minimized")), c("5", "foot", (-98, "special:scratch"))], ..Default::default() };
        let addrs = |l: Vec<&Client>| l.iter().map(|c| c.address.clone()).collect::<Vec<_>>();
        assert_eq!(addrs(windows_for(&w, None, "", false, 1)), vec!["1", "2"]);
        // every space's, minimized too, not a scratchpad's
        assert_eq!(addrs(windows_for(&w, None, "", true, 1)), vec!["1", "2", "3", "4"]);
        // App Exposé: from every space, minimized too, not a scratchpad's
        assert_eq!(addrs(windows_for(&w, None, "foot", false, 1)), vec!["1", "3", "4"]);
        // by the app's desktop id too
        let apps = Apps::from_entries(vec![Entry { id: "org.codeberg.dnkl.foot".into(), name: "Foot".into(), wm_class: "foot".into(), ..Default::default() }]);
        assert_eq!(addrs(windows_for(&w, Some(&apps), "org.codeberg.dnkl.foot", false, 1)), vec!["1", "3", "4"]);
    }

    #[test]
    fn an_apps_windows_are_together_the_last_used_first() {
        let mut l = vec![c("1", "foot", (2, "2")), c("2", "firefox", (1, "1")), c("3", "foot", (-99, "special:minimized")), c("4", "foot", (1, "1"))];
        for (w, f) in l.iter_mut().zip([3, 0, 1, 2]) {
            w.focus_history_id = f;
        }
        let g: Vec<(String, Vec<&str>)> = by_app(l.iter().collect(), None).into_iter().map(|(a, w)| (a, w.iter().map(|c| c.address.as_str()).collect())).collect();
        assert_eq!(g, vec![("firefox".to_string(), vec!["2"]), ("foot".to_string(), vec!["4", "1", "3"])]);
    }

    #[test]
    fn one_apps_windows_are_together_by_space_minimized_last() {
        // (as in the user's picture: spaces 5, 2, 4, 4)
        let mut l = vec![c("1", "kitty", (5, "5")), c("2", "kitty", (2, "2")), c("3", "kitty", (-99, "special:minimized")), c("4", "kitty", (4, "4")), c("5", "kitty", (4, "4"))];
        for (w, f) in l.iter_mut().zip([1, 2, 0, 4, 3]) {
            w.focus_history_id = f;
        }
        let g: Vec<(i32, Vec<&str>)> = by_space(l.iter().collect(), |i| i).into_iter().map(|(i, w)| (i, w.iter().map(|c| c.address.as_str()).collect())).collect();
        assert_eq!(g, vec![(2, vec!["2"]), (4, vec!["5", "4"]), (5, vec!["1"]), (0, vec!["3"])]);
        // in the spaces' own order, when they were moved
        let g: Vec<i32> = by_space(l.iter().collect(), |i| if i == 5 { 1 } else { i + 1 }).into_iter().map(|(i, _)| i).collect();
        assert_eq!(g, vec![5, 2, 4, 0]);
    }
}
