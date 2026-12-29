//! The Overview (rust.surfaces: overview; tap Super), both looks, both
//! styles: shell/modules/overview/Overview.qml and WindowPreview.qml.
//!   grid   the spaces as miniatures of the screen, each window a picture at
//!          its place and size (floating above tiled, the most recently
//!          focused on top; fullscreen fills the miniature); a row per display
//!          with several (overview.displays: rows), or on every screen with
//!          its own spaces (each), the other displays then drop zones on the
//!          edges that face them; at each row's end a + the size of a space
//!          (24 Dec): a click makes a new space and goes there, a window
//!          dropped on it, or between two spaces, makes one with it there
//!   macos  a strip of spaces per display on a bar at the top, a + for a new
//!          space, and only the search in the middle; each space shows its
//!          windows as they last looked (one picture as it opens, never
//!          live); a window dropped on the +, in the gap between two spaces
//!          or anywhere else on the bar makes a new space with it there
//! Click a space to go there, a window to focus it; drag a window onto
//! another space (or a display's zone, or push it against that display's
//! edge) to move it; drag a space (by its empty area or its title) to put it
//! elsewhere in its row, or onto another display; right-click a window or a
//! space for its menu (the Menu key or Shift+F10: the picked space's), where
//! a space also opens a new window of an app it has, or the App Drawer to
//! open any app there. The arrows pick a space or a +, Enter goes there. Typing
//! searches in place (27 Nov, searching.rs): the field is Search's own, the
//! same view and controller as Search's window (tessera_spotlight::search:
//! apps, files, settings, the AI, the dictionary, sums, the reading list,
//! screenshots, the live web results); the first character turns search
//! mode on: the spaces fade, slide down and step back, the field rises to
//! Search's place and the results grow in under it. Emptied, it all comes
//! back (the window pictures kept meanwhile). Esc with text empties it, a
//! second Esc closes; Enter runs the selected row as Search does, then the
//! Overview closes. Only the focused display's Overview searches.
//!
//! It opens as the QML one did, through Panels ("overview": Super's tap, the
//! hot corner, the four-finger swipe's `tessera:overview`, `qs ipc call`):
//! RustUi.qml forwards the open and close, and it says when it closed itself.
//! The spaces' blocks and names come from the QML Spaces service
//! (modules/overview/RustWindows.qml); its moves go back there (`wm`).
//!
//! Window pictures: services::capture (Hyprland's toplevel export, what the
//! QML's ScreencopyView uses), once per open (snapshot), or about 30 times a
//! second for every window (live) or the current spaces' (hybrid).
//!
//! Every list (spaces, their windows, the strip's tiles and miniatures, the
//! zones and their chips, menu rows) is a `Rows`, handed to the
//! window once: a refresh (a picture arriving, a live frame, a re-tile)
//! changes only the rows that differ, so nothing is made again and a window
//! that moves glides there (200 ms OutCubic, once settled, as the QML).
//!
//! Not like the QML yet:
//! - search is Search's own, in place (the QML Overview listed its own results);
//! - Material's press swell (ElasticControl) is the hover and press scale;
//! - no elastic pull on the context menu (ElasticGrab).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod layout;
pub mod searching;

tessera_spotlight::search_view!(ui, OverviewPanel);

use tessera_core::services::apps::Apps;
use tessera_core::services::bridge::ShellState;
use tessera_core::services::capture::Shot;
use tessera_core::services::clients::{Client, Windows};
use tessera_core::services::hypr::{Glass, Snapshot};
use tessera_core::services::icons::Icons;
use tessera_core::shell::{Command, Part};
use tessera_core::wm::{self, spaces, AppIcons, IconsDone, LiveTick, OverviewCfg, Thumbs, Wall, WallPicture};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use layout::{CellBox, NewDrop, Rect, ZoneBox};
use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, SharedString};
use tessera_core::rows::Rows;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use spaces::{Geo, Zone};
use searching::{Edit, Esc, Keys, Mode};
use std::any::Any;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;
use tessera_spotlight::search::{self, Search, View};

const NAME: &str = "overview";

/// The window pictures that arrived meanwhile are shown (one rebuild for them)
struct ShotsDue;

/// The most bytes of window pictures kept between openings (24 Dec)
const PICTURES: usize = 48 << 20;
/// How long after a window appears its first picture is taken, while closed
const AHEAD: Duration = Duration::from_millis(1500);
pub const NS: &str = "tessera:overview";
/// how far the pointer goes before a press is a drag
const DRAG: f32 = 10.0;

enum M {
    /// the wait for new windows' first pictures is over
    Ahead,
    Pointer(String, f32, f32, bool),
    Press(String, f32, f32, i32),
    Release(String, f32, f32, i32),
    /// a screen reader's activate (#540): a space, a display row's +, a display
    ActivateSpace(i32),
    NewSpace(String, i32),
    ActivateZone(String),
    MenuActivate(String, i32),
    MenuDismissed(String),
    NameDone(String, String),
    NameCancel(String),
    Closed(String),
    Expand(String, String),
    Collapse(String, String),
    Ungone,
    /// a dropped space's windows had their time (Win::landing)
    Landed,
}

#[derive(Clone, Copy, Default)]
struct KeyCtx {
    /// search mode (searching.rs): the keys are Search's
    searching: bool,
    menu: bool,
}

/// What the keys the field gets do (the rest are typed)
fn handles(c: KeyCtx, text: &str) -> bool {
    let is = |k: Key| text == SharedString::from(k).as_str();
    if c.menu {
        return is(Key::Escape) || is(Key::Return) || is(Key::UpArrow) || is(Key::DownArrow) || text == " ";
    }
    is(Key::Escape) || is(Key::Return) || is(Key::UpArrow) || is(Key::DownArrow) || (!c.searching && (is(Key::LeftArrow) || is(Key::RightArrow) || is(Key::Menu)))
}

/// The keys the field (Search's) gives away: a menu's, the spaces' (nothing
/// typed), or while searching Search's own (search::handles, Esc among them)
fn takes(c: KeyCtx, s: search::KeyCtx, text: &str, shift: bool, ctrl: bool) -> bool {
    if c.menu || !c.searching {
        // (Shift+F10: the picked space's menu, as the Menu key)
        return handles(c, text) || (!c.menu && shift && text == SharedString::from(Key::F10).as_str());
    }
    search::handles(s, text, shift, ctrl)
}

/// A window inside a space, laid out
#[derive(Clone, Debug)]
struct Mini {
    address: String,
    class: String,
    title: String,
    /// relative to its space
    rect: Rect,
    full: bool,
}

#[derive(Clone, Debug, Default)]
enum Press {
    #[default]
    None,
    Window { cell: i32, address: String, from: (f32, f32), moved: bool, ofs: (f32, f32) },
    Space { id: i32, row: usize, from: (f32, f32), moved: bool },
    Tile { id: i32, row: usize, from: (f32, f32), window: Option<String>, moved: bool },
    Plus(usize),
    Zone(String),
    Background,
}

#[derive(Clone, Debug)]
enum Act {
    WindowToDisplay(String, String),
    WindowToSpace(String, i32),
    /// onto a new space after the last of this display's
    WindowToNew(String, String),
    /// go to a space and start this app (its entry's id) there
    NewWindow(i32, String),
    /// go to a space and open the App Drawer on its display
    OpenApp(i32, String),
    SpaceToDisplay(i32, String),
    /// a space's windows as a layout (Rust only: host wm/layouts.rs)
    SaveLayout(i32),
    /// type a space's name, under it
    NameSpace(i32),
    RestoreLayout(String),
}

struct MenuItem {
    text: String,
    header: bool,
    separator: bool,
    enabled: bool,
    act: Option<Act>,
}

struct Menu {
    items: Vec<MenuItem>,
    x: f32,
    y: f32,
    up: bool,
    current: i32,
}

impl MenuItem {
    fn row(text: String, enabled: bool, act: Act) -> Self {
        Self { text, header: false, separator: false, enabled, act: Some(act) }
    }
    fn line() -> Self {
        Self { text: String::new(), header: false, separator: true, enabled: false, act: None }
    }
}

/// The apps with a window on a space, for its menu's "New window of …":
/// (entry id, name), the last used first, four at most; not the shell's own
/// windows, nor one without an entry to start
fn apps_on(wins: &Windows, apps: &Apps, id: i32) -> Vec<(String, String)> {
    let mut list: Vec<&Client> = wins.clients.iter().filter(|c| c.workspace.id == id && !c.pinned).collect();
    list.sort_by_key(|c| c.focus_history_id);
    let mut out: Vec<(String, String)> = Vec::new();
    for c in list {
        if wm::own_window(&c.class) {
            continue;
        }
        if let Some(e) = apps.entry_for(&c.class).filter(|e| !e.exec.is_empty()) {
            if !out.iter().any(|(i, _)| *i == e.id) {
                out.push((e.id.clone(), if e.name.is_empty() { e.id.clone() } else { e.name.clone() }));
            }
        }
    }
    out.truncate(4);
    out
}

impl Menu {
    fn width(&self) -> f32 {
        200f32.max(self.items.iter().map(|i| i.text.chars().count()).max().unwrap_or(0) as f32 * 7.5 + 40.0)
    }
    fn rows_h(&self) -> f32 {
        self.items.iter().map(|i| if i.separator { 11.0 } else if i.header { 26.0 } else { 28.0 }).sum()
    }
    /// Where WMenu puts it (its glass is the drawn one's); at most the
    /// screen's height less 8 px each side, its rows scrolling inside (WMenu, #882)
    #[cfg(test)]
    fn rect(&self, w: f32, h: f32) -> Rect {
        let (mw, natural) = (self.width(), (self.rows_h() + 10.0).min((h - 16.0).max(0.0)));
        let (px, py) = (self.x + mw / 2.0, self.y);
        let below = h - py;
        let up = if self.up { natural <= py || py >= below } else { natural > below && py > below };
        Rect { x: 0f32.max((w - mw).min(px - mw / 2.0)), y: 8f32.max((h - 8.0 - natural).min(if up { py - natural } else { py })), w: mw, h: natural }
    }
    fn step(&mut self, d: i32) {
        let mut i = self.current + d;
        while i >= 0 && (i as usize) < self.items.len() {
            let it = &self.items[i as usize];
            if !it.separator && !it.header && it.enabled {
                self.current = i;
                return;
            }
            i += d;
        }
    }
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::OverviewPanel,
    /// its Search view (the field and the results)
    view: Rc<SearchUi>,
    /// the pins were put in (again when they change)
    pinned: bool,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    w: f32,
    h: f32,
    rows: Vec<(String, Vec<i32>)>,
    cells: Vec<CellBox>,
    minis: HashMap<i32, Vec<Mini>>,
    plus: Vec<Rect>,
    zone_defs: Vec<Zone>,
    zones: Vec<ZoneBox>,
    bar_h: f32,
    /// the space the keys (or the pointer, in the grid) are on; below 0 a
    /// row's + (layout::plus_id)
    picked: i32,
    hover_cell: i32,
    pressed_cell: i32,
    hover_win: String,
    press: Press,
    drag_space: i32,
    drag_d: (f32, f32),
    drop_on: i32,
    /// a dropped space stays where it was let go until its windows are there
    landing: Option<wm::Landing>,
    space_zone: String,
    edge_zone: String,
    drag_win: String,
    drop_cell: i32,
    /// a window dragged onto a + or between two spaces makes a new one
    /// (layout::new_space_drop, grid_space_drop)
    new_drop: Option<NewDrop>,
    zone_hot: String,
    chip_hot: i32,
    expanded: Option<String>,
    pointer: (f32, f32),
    menu: Option<Menu>,
    /// the space whose name is being typed (0 none)
    naming: i32,
    timers: [slint::Timer; 2],
    // The lists, handed to the window once (changed in place)
    l_aside: Rows<ui::OvAside>,
    land_timer: slint::Timer,
    l_cells: Rows<ui::OvCell>,
    l_cell_wins: HashMap<i32, Rows<ui::OvWin>>,
    l_tiles: Rows<ui::OvTile>,
    l_tile_minis: HashMap<i32, Rows<ui::OvMini>>,
    l_labels: Rows<ui::OvLabel>,
    l_pluses: Rows<ui::OvPlus>,
    l_new_cells: Rows<ui::OvNew>,
    l_zones: Rows<ui::OvZone>,
    l_zone_chips: HashMap<String, Rows<ui::OvChip>>,
    l_menu: Rows<ui::WMenuRow>,
}

/// One list per key (a space's windows, a zone's chips), kept across refreshes:
/// its rows set, the ones no longer there dropped
fn keyed_lists<K: std::hash::Hash + Eq + Clone, T: Clone + PartialEq + 'static>(map: &mut HashMap<K, Rows<T>>, now: Vec<(K, Vec<T>)>, key: impl Fn(&T) -> SharedString + Copy) -> HashMap<K, ModelRc<T>> {
    let keep: Vec<K> = now.iter().map(|(k, _)| k.clone()).collect();
    map.retain(|k, _| keep.contains(k));
    now.into_iter()
        .map(|(k, v)| {
            let rows = map.entry(k.clone()).or_default();
            rows.set_keyed(v, key);
            (k, rows.model())
        })
        .collect()
}

/// The Overview's Search (its messages to the Overview's part)
struct OvSearch(Search);

impl Default for OvSearch {
    fn default() -> Self {
        Self(Search::new(NAME))
    }
}

impl std::ops::Deref for OvSearch {
    type Target = Search;
    fn deref(&self) -> &Search {
        &self.0
    }
}

impl std::ops::DerefMut for OvSearch {
    fn deref_mut(&mut self) -> &mut Search {
        &mut self.0
    }
}

#[derive(Default)]
pub struct Overview {
    wins: Vec<Win>,
    open: bool,
    /// window pictures arrived and the layout not rebuilt for them yet: one
    /// rebuild per 50 ms at most (live previews ask every window 30 times a
    /// second, and each picture rebuilt the whole Overview)
    shots_due: bool,
    shots_timer: slint::Timer,
    /// focus the field again once the keyboard is on the window: focused
    /// before the window was active, the caret stayed hidden until typing
    /// (the QML shows it at once)
    refocus: bool,
    key_out: String,
    key_ctx: Rc<Cell<KeyCtx>>,
    /// typing searches here (searching.rs): the mode, and Search itself
    mode: Mode,
    search: OvSearch,
    icons: AppIcons,
    thumbs: Thumbs,
    wall: Wall,
    info: spaces::Info,
    /// windows waiting for their first picture, taken ahead by the timer
    ahead: Vec<String>,
    ahead_timer: slint::Timer,
    /// a window, and a space, dropped elsewhere: hidden until they land; and
    /// the space and display they were on
    gone_win: String,
    gone_from: i32,
    space_gone: i32,
    space_from: String,
    /// something changed while the pointer held something: shown once it's let go
    missed: bool,
    gone_timer: slint::Timer,
}

/// Something dropped elsewhere is there: it's no longer where it was (or
/// it's gone altogether). Any other news of the windows in between showed it
/// back in its old place for a moment
fn landed<T: PartialEq>(now: Option<T>, from: T) -> bool {
    now.is_none_or(|n| n != from)
}

fn send(st: &State) -> impl Fn(Box<dyn Any + Send>) + Clone + 'static {
    st.shell.sender(NAME)
}

/// A display's place and logical size (Overview.geoOf)
fn geo_of(win: &Windows, name: &str, fallback: (f32, f32)) -> Geo {
    match win.monitor(name) {
        Some(m) => {
            let (w, h) = m.logical();
            Geo { x: m.x as f32, y: m.y as f32, w, h }
        }
        None => Geo { x: 0.0, y: 0.0, w: fallback.0, h: fallback.1 },
    }
}

impl Overview {
    fn cfg(st: &State) -> OverviewCfg {
        OverviewCfg::read(&st.shell.cfg)
    }

    fn data(st: &State) -> (Windows, Snapshot) {
        (st.shell.get::<Windows>().cloned().unwrap_or_default(), st.shell.get::<Snapshot>().cloned().unwrap_or_default())
    }

    /// Displays with spaces, in arrangement order
    fn displays(&self, w: &Windows) -> Vec<String> {
        let mut m: Vec<_> = w.monitors.iter().filter(|m| self.info.bases.contains_key(&m.name)).collect();
        m.sort_by_key(|m| (m.x, m.y));
        m.into_iter().map(|m| m.name.clone()).collect()
    }

    fn each(&self, st: &State, w: &Windows) -> bool {
        self.displays(w).len() > 1 && Self::cfg(st).displays == "each"
    }

    /// Where each space lives (Spaces.workspaces)
    fn host_of(h: &Snapshot) -> BTreeMap<i32, String> {
        let mut m = BTreeMap::new();
        for (n, id) in &h.active {
            if *id > 0 {
                m.entry(*id).or_insert_with(|| n.clone());
            }
        }
        for ws in &h.workspaces {
            if ws.id > 0 {
                m.entry(ws.id).or_insert_with(|| ws.monitor.clone());
            }
        }
        m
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
        let ui = ui::OverviewPanel::new().expect("OverviewPanel");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let to = send(st);
        // Search's field and results: its keys and clicks come here as
        // search::Msg (the field's keys by `takes`)
        let view = Rc::new(SearchUi::new(&ui));
        {
            let (octx, sctx) = (self.key_ctx.clone(), self.search.key_ctx());
            view.wire(self.search.sender(st), Rc::new(move |text: &str, shift: bool, ctrl: bool| takes(octx.get(), sctx.get(), text, shift, ctrl)));
        }
        let o = output.to_string();
        macro_rules! on {
            ($set:ident, |$($a:ident),*| $m:expr) => {{
                let to = to.clone();
                ui.$set(move |$($a),*| to(Box::new($m)));
            }};
        }
        {
            let o = o.clone();
            on!(on_pointer, |x, y, inside| M::Pointer(o.clone(), x, y, inside));
        }
        {
            let o = o.clone();
            on!(on_press, |x, y, b| M::Press(o.clone(), x, y, b));
        }
        {
            let o = o.clone();
            on!(on_release, |x, y, b| M::Release(o.clone(), x, y, b));
        }
        on!(on_activate_space, |id| M::ActivateSpace(id));
        {
            let o = o.clone();
            on!(on_new_space, |p| M::NewSpace(o.clone(), p));
        }
        on!(on_activate_zone, |z| M::ActivateZone(z.to_string()));
        {
            let o = o.clone();
            on!(on_menu_activate, |i| M::MenuActivate(o.clone(), i));
        }
        {
            let o = o.clone();
            on!(on_menu_dismissed, | | M::MenuDismissed(o.clone()));
        }
        {
            let o = o.clone();
            on!(on_name_done, |t| M::NameDone(o.clone(), t.to_string()));
        }
        {
            let o = o.clone();
            on!(on_name_cancel, | | M::NameCancel(o.clone()));
        }
        {
            let o = o.clone();
            on!(on_closed, | | M::Closed(o.clone()));
        }
        let (l_cells, l_tiles, l_labels, l_pluses, l_zones, l_menu) = (Rows::new(), Rows::new(), Rows::new(), Rows::new(), Rows::new(), Rows::new());
        let l_aside: Rows<ui::OvAside> = Rows::default();
        ui.set_aside(l_aside.model());
        ui.set_cells(l_cells.model());
        ui.set_tiles(l_tiles.model());
        ui.set_labels(l_labels.model());
        ui.set_pluses(l_pluses.model());
        let l_new_cells = Rows::new();
        ui.set_new_cells(l_new_cells.model());
        ui.set_zones(l_zones.model());
        ui.set_menu_rows(l_menu.model());
        ui.show().expect("show overview");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.wins.push(Win {
            output: output.into(),
            surface,
            ui,
            view,
            pinned: false,
            a11y,
            glass_sent: String::new(),
            w: 1920.0,
            h: 1080.0,
            rows: Vec::new(),
            cells: Vec::new(),
            minis: HashMap::new(),
            plus: Vec::new(),
            zone_defs: Vec::new(),
            zones: Vec::new(),
            bar_h: 0.0,
            picked: 1,
            hover_cell: 0,
            pressed_cell: 0,
            hover_win: String::new(),
            press: Press::None,
            drag_space: 0,
            drag_d: (0.0, 0.0),
            drop_on: 0,
            landing: None,
            l_aside,
            land_timer: Default::default(),
            space_zone: String::new(),
            edge_zone: String::new(),
            drag_win: String::new(),
            drop_cell: 0,
            new_drop: None,
            zone_hot: String::new(),
            chip_hot: 0,
            expanded: None,
            pointer: (-1.0, -1.0),
            naming: 0,
            menu: None,
            timers: Default::default(),
            l_cells,
            l_cell_wins: HashMap::new(),
            l_tiles,
            l_tile_minis: HashMap::new(),
            l_labels,
            l_pluses,
            l_new_cells,
            l_zones,
            l_zone_chips: HashMap::new(),
            l_menu,
        });
        let i = self.wins.len() - 1;
        self.look(st, i);
        Some(i)
    }

    fn look(&mut self, st: &State, i: usize) {
        let m = st.shell.look.material;
        let w = &self.wins[i];
        w.ui.set_g_plus(wglyph("plus", m, true));
        w.ui.set_g_monitor(wglyph("monitor", m, false));
        w.ui.set_glass_fill(crate::wm::glass_fill(st.shell.plugin, st.shell.look.dark));
        w.ui.set_scrim(w.ui.global::<ui::Theme>().get_m3_scrim());
        // (Search's field, on every display's Overview)
        Search::look_view(st, &*w.view);
        w.view.set_placeholder(Self::placeholder(st));
        let t = w.ui.global::<ui::Theme>();
        self.icons.restyle(st, t.get_accent(), t.get_m3_primary_container(), t.get_m3_on_primary_container());
        self.search.restyle_pins(st, &self.wins[i].view.theme());
    }

    /// The field's placeholder (Search's own says Search's)
    fn placeholder(st: &State) -> &'static str {
        if Self::cfg(st).style == "macos" {
            "Search"
        } else {
            "Search, or pick a space"
        }
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        let (wins, snap) = Self::data(st);
        let screen = screen.or_else(|| wins.focused_monitor().map(|m| m.name.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(screen) = screen else { return };
        let outs: Vec<String> = if self.each(st, &wins) { self.displays(&wins) } else { vec![screen.clone()] };
        // (the last opening's pictures show at once; each is taken again, 24 Dec)
        // (first the windows as they are: news waits while something animates)
        self.thumbs.follow(&wins.clients);
        self.thumbs.reopen();
        self.stop_ahead();
        self.open = true;
        self.refocus = true;
        self.key_out = screen.clone();
        // (nothing typed yet: the spaces)
        self.mode = Mode::default();
        self.search.deactivate();
        let cfg = Self::cfg(st);
        if cfg.wallpapers {
            self.wall.want(st, NAME, (400, 250));
        }
        // (other screens' windows: an earlier "each" close, or the Overview
        // moved here from there. Gone at once, as Mission Control's: the
        // move comes with no close, and one left fading kept its clicks and
        // the keyboard, and stayed mapped for good, 24 Dec)
        for w in &mut self.wins {
            if !outs.contains(&w.output) && w.surface.mapped.get() {
                w.menu = None;
                w.ui.set_menu_shown(false);
                w.ui.set_shown(false);
                w.ui.set_searching(false);
                w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                w.surface.hide();
                st.shell.glass.set(&w.output, NS, &[]);
                w.glass_sent.clear();
            }
        }
        for o in &outs {
            let Some(i) = self.window(st, o) else { continue };
            let w = &mut self.wins[i];
            w.picked = snap.active.get(o).copied().unwrap_or(1);
            w.menu = None;
            w.press = Press::None;
            Self::reset_drag(w);
            w.ui.set_searching(false);
            w.view.open();
            w.ui.set_shown(true);
            let key = *o == screen;
            w.surface.layer.set_keyboard_interactivity(if key { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None });
            st.set_input_region(&w.surface, None);
            w.surface.show(0, 0);
            if key {
                w.view.focus();
            }
        }
        self.key_ctx.set(KeyCtx::default());
        // (Search draws into the focused display's Overview)
        if let Some(v) = self.wins.iter().find(|w| w.output == screen).map(|w| w.view.clone()) {
            self.search.attach(st, Some(v.clone() as Rc<dyn View>));
            // (Expand's window grows from the web panel's place on this screen)
            self.search.set_screen(&screen);
            self.search.reset_view(st);
            v.set_placeholder(Self::placeholder(st));
        }
        self.rebuild(st);
    }

    /// Close (`tell`: it closed itself, so Panels follows)
    fn close(&mut self, st: &mut State, tell: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        self.thumbs.rest();
        // (searching: it fades as it is, the spaces still away)
        self.search.deactivate();
        self.mode = Mode::default();
        self.key_ctx.set(KeyCtx::default());
        for w in &mut self.wins {
            w.menu = None;
            w.naming = 0;
            w.ui.set_naming(false);
            w.ui.set_menu_shown(false);
            w.ui.set_shown(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            st.set_input_region(&w.surface, Some(&[]));
            w.surface.layer.commit();
        }
        if tell {
            crate::shell::closed(NAME);
        }
    }

    fn closed(&mut self, st: &mut State, out: &str) {
        if self.open {
            return;
        }
        if let Some(w) = self.wins.iter_mut().find(|w| w.output == out) {
            // (the spaces back at once while hidden: the next opening shows them)
            w.ui.set_searching(false);
            w.surface.hide();
            st.shell.glass.set(&w.output, NS, &[]);
            w.glass_sent.clear();
        }
        self.forget_rows();
        self.arm_ahead(st);
    }

    /// Hidden, the rows let go of pictures that weren't kept (their windows
    /// closed, or over the cap); the rest stay, ready for the next opening
    fn forget_rows(&mut self) {
        if self.open || self.wins.iter().any(|w| w.surface.mapped.get()) {
            return;
        }
        let images = &self.thumbs.images;
        for w in &self.wins {
            for r in w.l_cell_wins.values() {
                r.set_keyed((0..r.len()).filter_map(|i| r.get(i)).filter(|x| !x.has_picture || images.contains_key(x.address.as_str())).collect(), |x| x.address.clone());
            }
            for r in w.l_tile_minis.values() {
                r.set_keyed((0..r.len()).filter_map(|i| r.get(i)).filter(|x| !x.has_picture || images.contains_key(x.address.as_str())).collect(), |x| x.address.clone());
            }
            w.ui.set_drag_copy(ui::OvWin::default());
        }
    }

    /// Pictures may be taken ahead: closed, unlocked (known to be), no battery saver
    fn may_ahead(&self, st: &State) -> bool {
        !self.open && !tessera_core::saver::on() && st.shell.get::<ShellState>().is_some_and(|s| !s.bool("locked"))
    }

    fn stop_ahead(&mut self) {
        self.ahead.clear();
        self.ahead_timer.stop();
    }

    /// A window with no picture yet: its first one a moment from now, once,
    /// so the next opening has it. Only an event brings this here: nothing
    /// runs at rest
    fn arm_ahead(&mut self, st: &State) {
        let want: Vec<String> = if self.may_ahead(st) { self.thumbs.missing().into_iter().map(|w| w.address).collect() } else { Vec::new() };
        if want.is_empty() {
            return self.stop_ahead();
        }
        // (only a new window starts the wait again, not every title change)
        if want != self.ahead {
            self.ahead = want;
            let to = send(st);
            self.ahead_timer.start(slint::TimerMode::SingleShot, AHEAD, move || to(Box::new(M::Ahead)));
        }
    }

    fn take_ahead(&mut self, st: &State) {
        self.stop_ahead();
        if !self.may_ahead(st) {
            return;
        }
        let mac = Self::cfg(st).style == "macos";
        let monitors = st.shell.get::<Windows>().map(|w| w.monitors.clone()).unwrap_or_default();
        for w in self.thumbs.missing() {
            let Some(m) = monitors.iter().find(|m| m.id == w.monitor) else { continue };
            self.thumbs.ask(st, NAME, &w.address, layout::ahead(w.size, m.logical().0, m.scale, mac));
        }
    }

    fn reset_drag(w: &mut Win) {
        w.drag_space = 0;
        w.drag_d = (0.0, 0.0);
        w.drop_on = 0;
        w.landing = None;
        w.space_zone.clear();
        w.edge_zone.clear();
        w.drag_win.clear();
        w.drop_cell = 0;
        w.new_drop = None;
        w.zone_hot.clear();
        w.chip_hot = 0;
        w.expanded = None;
        w.pressed_cell = 0;
        w.timers = Default::default();
    }

    /// Everything into every window: layout, pictures, icons
    fn rebuild(&mut self, st: &mut State) {
        if !self.open && !self.wins.iter().any(|w| w.surface.mapped.get()) {
            return;
        }
        let (wins, snap) = Self::data(st);
        // (a space just dropped: its windows are on their way, half of them
        // elsewhere; it stands as dropped till they're there)
        if self.wins.iter().any(|w| w.landing.as_ref().is_some_and(|l| !l.done(&wins.clients))) {
            return;
        }
        self.wins.iter_mut().filter(|w| w.landing.is_some()).for_each(Self::reset_drag);
        // (workspaces.numbering: the numbers titles and chips show)
        self.info.renumber(&snap);
        let cfg = Self::cfg(st);
        let m = st.shell.look.material;
        let mac = cfg.style == "macos";
        let displays = self.displays(&wins);
        let multi = displays.len() > 1;
        let each = multi && cfg.displays == "each";
        let rows_mode = multi && !each;
        let host = Self::host_of(&snap);
        let all_geo: Vec<Geo> = wins.monitors.iter().map(|mo| geo_of(&wins, &mo.name, (1920.0, 1080.0))).collect();
        let mut live: HashMap<String, (u32, u32)> = HashMap::new();
        let visible: Vec<i32> = snap.active.values().copied().collect();
        // (pinned apps, saved spaces, usual setups: Search keeps them)
        self.search.load_pins(st);
        self.show_pins(st);
        for i in 0..self.wins.len() {
            let (ww, wh) = {
                let s = self.wins[i].surface.logical_size();
                if s.0 > 0 { (s.0 as f32, s.1 as f32) } else { wins.monitor(&self.wins[i].output).map(|m| m.logical()).unwrap_or((1920.0, 1080.0)) }
            };
            let scale = self.wins[i].ui.window().scale_factor().max(1.0);
            let out = self.wins[i].output.clone();
            let row_names: Vec<String> = if rows_mode { displays.clone() } else { vec![out.clone()] };
            let rows: Vec<(String, Vec<i32>, f32)> = row_names
                .iter()
                .map(|n| {
                    let g = geo_of(&wins, n, (ww, wh));
                    // (the spaces there are and the current one: All Windows
                    // shows the same, spaces::Info::shown_for)
                    (n.clone(), self.info.shown_for(n, &snap), g.h / g.w.max(1.0))
                })
                .collect();
            // (each row's + is a cell too)
            let cols = layout::columns(rows_mode, rows.iter().map(|r| r.1.len() + 1).max().unwrap_or(1));
            let here = geo_of(&wins, &out, (ww, wh));
            let others: Vec<(String, Geo)> = displays.iter().filter(|n| **n != out).map(|n| (n.clone(), geo_of(&wins, n, (ww, wh)))).collect();
            let zone_defs = if each { spaces::edge_zones(here, &others) } else { Vec::new() };
            let side = if zone_defs.iter().any(|z| z.side.vertical()) { 160.0 } else { 0.0 };
            let cell_w = layout::cell_w(ww, wh, cols, rows_mode, side, &rows.iter().map(|r| (r.1.len() + 1, r.2)).collect::<Vec<_>>());
            let mut minis: HashMap<i32, Vec<Mini>> = HashMap::new();
            let mut cells_ui: Vec<ui::OvCell> = Vec::new();
            let mut tiles_ui: Vec<ui::OvTile> = Vec::new();
            let mut labels = Vec::new();
            let mut cells: Vec<CellBox> = Vec::new();
            let mut plus = Vec::new();
            let mut bar_h = 0.0;
            // each space's windows (grid) or miniatures (strip), set into its kept list below
            let mut cell_wins: Vec<(i32, Vec<ui::OvWin>)> = Vec::new();
            let mut tile_minis: Vec<(i32, Vec<ui::OvMini>)> = Vec::new();
            let place = |id: i32, row: &str, scale_to: f32| -> (Vec<Mini>, Geo) {
                let g = geo_of(&wins, host.get(&id).map(String::as_str).unwrap_or(row), (ww, wh));
                let k = scale_to / g.w.max(1.0);
                let mut list: Vec<&Client> = wins.clients.iter().filter(|c| c.workspace.id == id && c.size.0 > 0 && c.size.1 > 0 && !c.hidden).collect();
                list.sort_by_key(|c| layout::stack(c));
                let out = list
                    .into_iter()
                    .map(|c| {
                        let r = layout::place_in((c.at.0 as f32, c.at.1 as f32), (c.size.0 as f32, c.size.1 as f32), g, &all_geo);
                        let full = layout::is_full(c);
                        Mini { address: c.address.clone(), class: c.class.clone(), title: self.info.window(&c.address, &c.title).to_string(), rect: Rect { x: r.x * k, y: r.y * k, w: r.w * k, h: r.h * k }, full }
                    })
                    .collect();
                (out, g)
            };
            if mac {
                let ml = layout::mac(ww, wh, &rows, rows_mode, m);
                bar_h = ml.bar_h;
                for r in &ml.rows {
                    if rows_mode {
                        labels.push(ui::OvLabel { x: r.label.0, y: r.label.1, text: self.info.label_for_name(&r.name).into() });
                    }
                    plus.push(r.plus);
                    for t in &r.tiles {
                        let (list, _) = place(t.id, &r.name, t.rect.w);
                        let ms: Vec<ui::OvMini> = list
                            .iter()
                            .map(|mi| {
                                let (w4, h4) = (mi.rect.w.max(4.0), mi.rect.h.max(4.0));
                                let icon = self.icons.get(st, &mi.class, 18f32.min(h4 * 0.6), scale, false);
                                // the window as it last looked: one picture as the
                                // Overview opens (a space not shown keeps its last
                                // frame, from before you left it), never live here;
                                // the last opening's until then
                                if self.open {
                                    self.thumbs.ask(st, NAME, &mi.address, ((w4 * scale).ceil() as u32, (h4 * scale).ceil() as u32));
                                }
                                let pic = self.thumbs.images.get(&mi.address).cloned();
                                ui::OvMini {
                                    x: mi.rect.x,
                                    y: mi.rect.y,
                                    w: w4,
                                    h: h4,
                                    has_icon: icon.is_some(),
                                    icon: icon.unwrap_or_default(),
                                    address: mi.address.as_str().into(),
                                    has_picture: pic.is_some(),
                                    picture: pic.unwrap_or_default(),
                                }
                            })
                            .collect();
                        minis.insert(t.id, list);
                        tile_minis.push((t.id, ms));
                        let current = snap.active.get(host.get(&t.id).map(String::as_str).unwrap_or("")) == Some(&t.id);
                        tiles_ui.push(ui::OvTile {
                            id: t.id,
                            x: t.rect.x,
                            y: t.rect.y,
                            w: t.rect.w,
                            h: t.rect.h,
                            title: self.info.title(t.id, &r.name, "Space").into(),
                            title_y: t.title.y,
                            current,
                            minis: ModelRc::default(),
                        });
                        cells.push(t.clone());
                    }
                }
            } else {
                let grid = layout::grid(ww, wh, &rows, cols, cell_w, rows_mode, m);
                for r in &grid {
                    if rows_mode {
                        labels.push(ui::OvLabel { x: r.label.0, y: r.label.1, text: self.info.label_for_name(&r.name).into() });
                    }
                    for c in &r.cells {
                        let (mut list, _) = place(c.id, &r.name, cell_w);
                        let inset = if m { 0.0 } else { 1.0 };
                        let live_here = cfg.previews == "live" || (cfg.previews == "hybrid" && visible.contains(&c.id));
                        let ws: Vec<ui::OvWin> = list
                            .iter_mut()
                            .map(|mi| {
                                if mi.full {
                                    mi.rect = Rect { x: inset, y: inset, w: c.rect.w - 2.0 * inset, h: c.rect.h - 2.0 * inset };
                                } else {
                                    mi.rect.w = mi.rect.w.max(16.0);
                                    mi.rect.h = mi.rect.h.max(12.0);
                                }
                                let r = mi.rect;
                                let roomy = r.h >= 56.0 && r.w >= 72.0;
                                let mid = (12f32.max(32f32.min(r.h * if roomy { 0.4 } else { 0.7 }))).round();
                                let badge_s = (12f32.max(20f32.min(r.h * 0.22))).round();
                                let icon = self.icons.get(st, &mi.class, mid, scale, true);
                                let badge = self.icons.get(st, &mi.class, badge_s, scale, true);
                                let max = (((r.w * scale).ceil()) as u32, ((r.h * scale).ceil()) as u32);
                                if self.open {
                                    self.thumbs.ask(st, NAME, &mi.address, max);
                                    if live_here {
                                        live.insert(mi.address.clone(), max);
                                    }
                                }
                                let pic = self.thumbs.images.get(&mi.address).cloned();
                                let name = st.shell.get::<Apps>().and_then(|a| a.entry_for(&mi.class)).map(|e| e.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| mi.class.clone());
                                ui::OvWin {
                                    address: mi.address.as_str().into(),
                                    x: r.x,
                                    y: r.y,
                                    w: r.w,
                                    h: r.h,
                                    radius: if m { if mi.full { 28.0 } else { 12.0 } } else if mi.full { 13.0 } else { 4.0 },
                                    has_picture: pic.is_some(),
                                    picture: pic.unwrap_or_default(),
                                    has_icon: icon.is_some(),
                                    icon: icon.unwrap_or_default(),
                                    badge: badge.unwrap_or_default(),
                                    name: name.into(),
                                    failed: self.thumbs.failed.contains(&mi.address),
                                }
                            })
                            .collect();
                        let n = list.len();
                        minis.insert(c.id, list);
                        cell_wins.push((c.id, ws));
                        let current = snap.active.get(host.get(&c.id).map(String::as_str).unwrap_or("")) == Some(&c.id);
                        let title = self.info.title(c.id, &r.name, "Space") + &if n > 0 { format!(" · {n} {}", if n == 1 { "window" } else { "windows" }) } else { String::new() };
                        cells_ui.push(ui::OvCell {
                            id: c.id,
                            x: c.rect.x,
                            y: c.rect.y,
                            w: c.rect.w,
                            h: c.rect.h,
                            title: title.into(),
                            title_y: c.title.y,
                            current,
                            guest: self.info.guest(c.id),
                            wins: ModelRc::default(),
                        });
                        cells.push(c.clone());
                    }
                    plus.push(r.plus);
                }
            }
            let w = &mut self.wins[i];
            w.w = ww;
            w.h = wh;
            w.rows = rows.iter().map(|r| (r.0.clone(), r.1.clone())).collect();
            w.cells = cells;
            w.minis = minis;
            w.plus = plus;
            w.bar_h = bar_h;
            // (the picked one closed, or its display went: the current space)
            if !layout::spots(&w.cells, &w.plus).iter().any(|s| s.0 == w.picked) {
                w.picked = snap.active.get(&w.output).copied().unwrap_or(1);
            }
            w.zone_defs = zone_defs;
            let ui = &w.ui;
            ui.set_mac(mac);
            ui.set_rows_mode(rows_mode);
            ui.set_wallpapers(cfg.wallpapers);
            ui.set_wallpaper(self.wall.on(&w.output).unwrap_or_default());
            let wl = keyed_lists(&mut w.l_cell_wins, cell_wins, |x: &ui::OvWin| x.address.clone());
            let ml = keyed_lists(&mut w.l_tile_minis, tile_minis, |x: &ui::OvMini| x.address.clone());
            for c in &mut cells_ui {
                c.wins = wl.get(&c.id).cloned().unwrap_or_default();
            }
            for t in &mut tiles_ui {
                t.minis = ml.get(&t.id).cloned().unwrap_or_default();
            }
            w.l_cells.set_keyed(cells_ui, |c| c.id);
            w.l_tiles.set_keyed(tiles_ui, |t| t.id);
            w.l_labels.set(labels);
            let label = |i: usize| -> SharedString {
                match w.rows.get(i).filter(|_| rows_mode) {
                    Some(r) => format!("New space on {}", self.info.label_for_name(&r.0)).into(),
                    None => "New space".into(),
                }
            };
            let none: &[Rect] = &[];
            let (strip, grid) = if mac { (w.plus.as_slice(), none) } else { (none, w.plus.as_slice()) };
            w.l_pluses.set(strip.iter().enumerate().map(|(i, p)| ui::OvPlus { x: p.x, y: p.y, size: p.w, label: label(i) }).collect());
            w.l_new_cells.set(grid.iter().enumerate().map(|(i, p)| ui::OvNew { x: p.x, y: p.y, w: p.w, h: p.h, title_y: p.y + p.h + 8.0, label: label(i) }).collect());
            ui.set_bar_h(bar_h);
            Self::zones_into(&self.info, &snap, w, mac, m);
            Self::push_state(w, &self.gone_win, self.space_gone, &snap);
        }
        if self.open {
            // (searching, the spaces are away: the live previews rest, their
            // pictures kept as they are)
            self.thumbs.set_live(st, NAME, if self.mode.on { HashMap::new() } else { live });
        }
        self.icons.flush(send(st));
    }

    /// The edge zones (each display its own): their pills and chips
    fn zones_into(info: &spaces::Info, snap: &Snapshot, w: &mut Win, mac: bool, material: bool) {
        let top = if mac { w.bar_h + 16.0 } else { 12.0 };
        let ids_of = |n: &str| -> Vec<i32> { info.ids_for(n, snap).into_iter().filter(|id| info.is_own(*id, n)).take(9).collect() };
        let open: Option<(String, Vec<i32>)> = w.expanded.as_ref().map(|n| (n.clone(), ids_of(n)));
        let label = |n: &str| info.label_for_name(n).chars().count() as f32 * 7.5;
        w.zones = layout::zones(w.w, w.h, top, &w.zone_defs, label, open.as_ref().map(|(n, ids)| (n.as_str(), ids.as_slice())));
        let chips: Vec<(String, Vec<ui::OvChip>)> = w
            .zones
            .iter()
            .map(|z| {
                let current = snap.active.get(&z.name).copied().unwrap_or(0);
                (z.name.clone(), z.chips.iter().map(|(id, r)| ui::OvChip { id: *id, x: r.x, y: r.y, n: info.number(*id).to_string().into(), current: *id == current }).collect())
            })
            .collect();
        let chip_lists = keyed_lists(&mut w.l_zone_chips, chips, |c: &ui::OvChip| c.id.to_string().into());
        let zs: Vec<ui::OvZone> = w
            .zones
            .iter()
            .map(|z| {
                let expanded = !z.chips.is_empty();
                let vertical = z.side.vertical();
                ui::OvZone {
                    name: z.name.as_str().into(),
                    x: z.rect.x,
                    y: z.rect.y,
                    w: z.rect.w,
                    h: z.rect.h,
                    head_h: z.head_h,
                    vertical,
                    label: info.label_for_name(&z.name).into(),
                    radius: if material { if expanded || vertical { 28.0 } else { z.rect.h / 2.0 } } else if expanded || vertical { 18.0 } else { 22.0 },
                    chips: chip_lists.get(&z.name).cloned().unwrap_or_default(),
                }
            })
            .collect();
        w.l_zones.set_keyed(zs, |z| z.name.clone());
    }

    /// The pointer's state into a window
    fn push_state(w: &Win, gone_win: &str, space_gone: i32, snap: &Snapshot) {
        let ui = &w.ui;
        ui.set_picked(w.picked);
        ui.set_hover_cell(w.hover_cell);
        ui.set_pressed_cell(w.pressed_cell);
        ui.set_hover_win(w.hover_win.as_str().into());
        let (px, py) = w.pointer;
        let hp = layout::plus_at(&w.plus, !ui.get_mac(), px, py).map(|i| i as i32).unwrap_or(-1);
        ui.set_plus_hover(if matches!(w.press, Press::None) { hp } else { -1 });
        ui.set_plus_pressed(match w.press {
            Press::Plus(i) => i as i32,
            _ => -1,
        });
        let zh = if matches!(w.press, Press::None) { w.zones.iter().find(|z| z.rect.has(px, py)).map(|z| z.name.clone()).unwrap_or_default() } else { String::new() };
        ui.set_zone_hover(zh.as_str().into());
        ui.set_zone_hot(if w.zone_hot.is_empty() { w.space_zone.as_str().into() } else { w.zone_hot.as_str().into() });
        ui.set_chip_hot(w.chip_hot);
        // (the others step aside gliding; once the windows have moved, the
        // spaces are in their places again at once: the picture is the same)
        ui.set_landing(w.landing.is_some());
        ui.set_gliding(w.drag_space > 0 || !matches!(w.press, Press::None));
        ui.set_drag_space(w.drag_space);
        let aside = if w.drag_space > 0 && w.drop_on > 0 { layout::aside(&w.cells, w.drag_space, w.drop_on) } else { vec![(0.0, 0.0); w.cells.len()] };
        w.l_aside.set(aside.into_iter().map(|(x, y)| ui::OvAside { x, y }).collect());
        ui.set_drag_dx(w.drag_d.0);
        ui.set_drag_dy(w.drag_d.1);
        ui.set_drop_on(w.drop_on);
        ui.set_drop_cell(w.drop_cell);
        ui.set_new_plus(w.new_drop.as_ref().filter(|d| d.gap.is_none()).map(|d| d.row as i32).unwrap_or(-1));
        let gap = w.new_drop.as_ref().and_then(|d| d.gap);
        ui.set_new_gap_shown(gap.is_some());
        if let Some(g) = gap {
            ui.set_new_gap_x(g.x);
            ui.set_new_gap_y(g.y);
            ui.set_new_gap_h(g.h);
        }
        let edge = if w.edge_zone.is_empty() { w.space_zone.clone() } else { w.edge_zone.clone() };
        ui.set_edge_hot(w.edge_zone.as_str().into());
        ui.set_edge_cell(if edge.is_empty() { 0 } else { snap.active.get(&edge).copied().unwrap_or(0) });
        ui.set_any_drag(w.drag_space > 0 || !w.drag_win.is_empty());
        ui.set_drag_win(w.drag_win.as_str().into());
        ui.set_gone_win(gone_win.into());
        ui.set_space_gone(space_gone);
        let cursor = if w.drag_space > 0 || !w.drag_win.is_empty() {
            "grabbing"
        } else if hp >= 0 || !zh.is_empty() || (ui.get_mac() && w.cells.iter().any(|c| c.rect.has(px, py))) {
            "pointer"
        } else if w.cells.iter().any(|c| Self::title_hit(c, px, py)) {
            "grab"
        } else {
            "default"
        };
        ui.set_cursor(cursor.into());
        match &w.menu {
            Some(mn) => {
                let rows: Vec<ui::WMenuRow> = mn.items.iter().map(|i| ui::WMenuRow { text: i.text.as_str().into(), header: i.header, separator: i.separator, enabled: i.enabled, checked: false }).collect();
                w.l_menu.set(rows);
                // (the last one still going back, and this one's elsewhere: out of
                // the pointer anew)
                if !ui.get_menu_shown() && (ui.get_menu_x(), ui.get_menu_y()) != (mn.x + mn.width() / 2.0, mn.y) {
                    ui.set_menu_cut(true);
                    ui.get_menu_t();
                    ui.set_menu_cut(false);
                }
                ui.set_menu_x(mn.x + mn.width() / 2.0);
                ui.set_menu_y(mn.y);
                ui.set_menu_w(mn.width());
                ui.set_menu_h(mn.rows_h());
                ui.set_menu_up(mn.up);
                ui.set_menu_current(mn.current);
                ui.set_menu_shown(true);
            }
            None => ui.set_menu_shown(false),
        }
    }

    fn title_hit(c: &CellBox, px: f32, py: f32) -> bool {
        let t = c.title;
        let m = 8.0;
        px >= t.x - m && px < t.x + t.w + m && py >= t.y - m && py < t.y + t.h + m
    }

    // ── Search: typing searches here (searching.rs) ─────────────────────────

    /// The focused display's window (the one that types)
    fn key_win(&self) -> Option<usize> {
        self.wins.iter().position(|w| w.output == self.key_out)
    }

    /// The field's text changed
    fn edited(&mut self, st: &mut State, t: String) {
        if !self.open {
            return;
        }
        match self.mode.edited(&t) {
            Edit::None => {}
            Edit::Clear => {
                if let Some(i) = self.key_win() {
                    self.wins[i].view.set_text("");
                }
            }
            Edit::Start => self.start_search(st, t),
            Edit::Type => {
                self.search.edited(st, t);
                self.after_search(st);
            }
            Edit::Stop { clear } => self.stop_search(st, clear),
        }
    }

    /// The first character: search mode, in place (the same field, so no key is lost)
    fn start_search(&mut self, st: &mut State, t: String) {
        let Some(i) = self.key_win() else {
            self.mode = Mode::default();
            return;
        };
        self.key_ctx.set(KeyCtx { searching: true, menu: false });
        for w in &mut self.wins {
            w.menu = None;
            w.ui.set_menu_shown(false);
            w.press = Press::None;
            Self::reset_drag(w);
            w.ui.set_dragging_win(false);
            w.ui.set_proxy_shown(false);
        }
        let v = self.wins[i].view.clone();
        self.search.attach(st, Some(v.clone() as Rc<dyn View>));
        let out = self.wins[i].output.clone();
        self.search.set_screen(&out);
        // (nothing of the last search shows as the results grow in)
        self.search.reset_view(st);
        self.search.activate(st);
        v.set_placeholder(Self::placeholder(st));
        self.search.edited(st, t);
        self.wins[i].ui.set_searching(true);
        // (the live previews rest while the spaces are away; their pictures stay)
        if self.open {
            self.thumbs.set_live(st, NAME, HashMap::new());
        }
    }

    /// Emptied: the results shrink away as they are, the spaces come back
    fn stop_search(&mut self, st: &mut State, clear: bool) {
        self.mode = Mode::default();
        self.key_ctx.set(KeyCtx::default());
        self.search.deactivate();
        if let Some(i) = self.key_win() {
            let w = &self.wins[i];
            if clear {
                w.view.set_text("");
            }
            w.ui.set_searching(false);
        }
        // (the live previews again)
        self.rebuild(st);
    }

    /// One of Search's messages (its field, its rows, its lookups)
    fn search_msg(&mut self, st: &mut State, m: search::Msg) {
        match m {
            search::Msg::Key(t, shift, ctrl) => self.key(st, &t, shift, ctrl),
            search::Msg::Edited(t) => self.edited(st, t),
            // (Clear: the field is empty now)
            search::Msg::Cleared => self.edited(st, String::new()),
            m => {
                self.search.message(st, m);
                self.after_search(st);
            }
        }
    }

    /// Search closed itself (a row run, a link opened): so does the
    /// Overview, as Search does. Its field emptied from inside (Tab to
    /// Clear, Enter): the spaces again.
    fn after_search(&mut self, st: &mut State) {
        self.show_pins(st);
        if self.search.take_done() {
            self.close(st, true);
        } else if self.mode.on && self.search.text().trim().is_empty() {
            self.edited(st, String::new());
        }
    }

    /// Pinned apps, saved spaces and the usual setups under the field, when
    /// they (or their icons) are new
    fn show_pins(&mut self, st: &State) {
        let new = self.search.take_pins();
        for w in &mut self.wins {
            if new || !w.pinned {
                w.pinned = true;
                self.search.show_pins(st, &*w.view);
            }
        }
    }

    // ── Keys ────────────────────────────────────────────────────────────────

    fn key(&mut self, st: &mut State, text: &str, shift: bool, ctrl: bool) {
        let is = |k: Key| text == SharedString::from(k).as_str();
        let Some(i) = self.wins.iter().position(|w| w.output == self.key_out) else { return };
        if self.wins[i].menu.is_some() {
            if is(Key::Escape) {
                self.menu_dismissed(st, i);
            } else if is(Key::UpArrow) || is(Key::DownArrow) {
                let w = &mut self.wins[i];
                w.menu.as_mut().unwrap().step(if is(Key::UpArrow) { -1 } else { 1 });
                let (snap, gone, sg) = (Self::data(st).1, self.gone_win.clone(), self.space_gone);
                Self::push_state(&self.wins[i], &gone, sg, &snap);
            } else {
                let c = self.wins[i].menu.as_ref().map(|m| m.current).unwrap_or(-1);
                self.menu_activate(st, i, c);
            }
            return;
        }
        if self.mode.keys() == Keys::Search {
            if is(Key::Escape) && self.mode.escape() == Esc::Clear {
                // (Esc with text: the text goes, the spaces come back; a second Esc closes)
                self.wins[i].view.set_text("");
                self.edited(st, String::new());
            } else {
                // (Enter, the arrows, Tab…: Search's, as in its own window)
                self.search.key(st, text, shift, ctrl);
                self.after_search(st);
            }
            return;
        }
        if is(Key::Escape) {
            self.close(st, true);
        } else if is(Key::Return) {
            let id = self.wins[i].picked;
            match layout::plus_row(id) {
                Some(row) => self.new_space(st, i, row),
                None => self.go(st, id),
            }
        } else if is(Key::LeftArrow) || is(Key::RightArrow) || is(Key::UpArrow) || is(Key::DownArrow) {
            let (dx, dy) = if is(Key::LeftArrow) { (-1, 0) } else if is(Key::RightArrow) { (1, 0) } else if is(Key::UpArrow) { (0, -1) } else { (0, 1) };
            let w = &mut self.wins[i];
            w.picked = layout::step(&layout::spots(&w.cells, &w.plus), w.picked, dx, dy);
            w.ui.set_picked(w.picked);
        } else if is(Key::Menu) || (shift && is(Key::F10)) {
            // the picked space's menu, its first row chosen
            let (wins, snap) = Self::data(st);
            let w = &self.wins[i];
            let Some(c) = w.cells.iter().find(|c| c.id == w.picked).cloned() else { return };
            let items = self.space_menu(st, &wins, &snap, w, c.id);
            let (x, y) = c.rect.center();
            self.open_menu(st, i, items, x, y);
            if let Some(m) = &mut self.wins[i].menu {
                m.step(1);
            }
            Self::push_state(&self.wins[i], &self.gone_win, self.space_gone, &snap);
        }
    }

    // ── Actions ─────────────────────────────────────────────────────────────

    fn go(&mut self, st: &mut State, id: i32) {
        self.close(st, true);
        wm::ask("spaces.go", serde_json::json!([id]));
    }

    /// A new space at the end of a row (its display's), and there
    fn new_space(&mut self, st: &mut State, i: usize, row: usize) {
        let Some(name) = self.wins.get(i).and_then(|w| w.rows.get(row)).map(|r| r.0.clone()) else { return };
        self.close(st, true);
        wm::ask("spaces.newSpace", serde_json::json!([name]));
    }

    /// Overview.focusWindow: a minimized one comes back; else its space and it
    fn focus_window(&mut self, st: &mut State, address: &str) {
        self.close(st, true);
        let (wins, _) = Self::data(st);
        match wins.clients.iter().find(|c| c.address == address) {
            Some(c) if c.aside() => wm::ask("apps.show", serde_json::json!([address])),
            _ => crate::services::clients::focus(address),
        }
    }

    fn move_window(&mut self, address: &str, id: i32) {
        wm::ask("spaces.sendWindow", serde_json::json!([address, id]));
    }

    fn move_window_to_display(&mut self, address: &str, name: &str) {
        wm::ask("spaces.sendWindowToDisplay", serde_json::json!([address, name]));
    }

    /// A dragged window let go (both styles): onto a zone's space, a display,
    /// a space, or where it makes a new one. `from`: the space it was in
    fn drop_window(&mut self, st: &State, i: usize, address: &str, from: i32) {
        let (wins, snap) = Self::data(st);
        let w = &self.wins[i];
        let (edge, chip, zone, target) = (w.edge_zone.clone(), w.chip_hot, w.zone_hot.clone(), w.drop_cell);
        let new = w.new_drop.as_ref().and_then(|d| w.rows.get(d.row).map(|r| (r.0.clone(), r.1.clone(), d.before)));
        let ws_of = wins.clients.iter().find(|c| c.address == address).map(|c| c.workspace.id).unwrap_or(0);
        let already = !edge.is_empty() && snap.active.get(&edge) == Some(&ws_of);
        if chip > 0 {
            self.move_window(address, chip);
        } else if !edge.is_empty() && !already {
            self.move_window_to_display(address, &edge);
        } else if !zone.is_empty() {
            self.move_window_to_display(address, &zone);
        } else if target > 0 && target != from && target != ws_of {
            self.move_window(address, target);
        } else if let Some((name, order, before)) = new {
            // a new space with it: after the last, or in front of `before`
            wm::ask("spaces.sendWindowNew", serde_json::json!([address, name, order, before]));
        } else {
            return;
        }
        self.gone_win = address.to_string();
        self.gone_from = ws_of;
        self.arm_ungone(st);
    }

    fn move_space(&mut self, st: &State, snap: &Snapshot, id: i32, name: &str) {
        if !snap.workspaces.iter().any(|w| w.id == id) {
            return;
        }
        self.space_gone = id;
        self.space_from = Self::host_of(snap).remove(&id).unwrap_or_default();
        self.arm_ungone(st);
        wm::ask("spaces.moveSpaceTo", serde_json::json!([id, name]));
    }

    fn window_menu(&self, wins: &Windows, snap: &Snapshot, w: &Win, address: &str) -> Vec<MenuItem> {
        let host = Self::host_of(snap);
        let c = wins.clients.iter().find(|c| c.address == address);
        let here = c.and_then(|c| host.get(&c.workspace.id).cloned()).unwrap_or_else(|| w.output.clone());
        let item = |text: String, act: Act| MenuItem::row(text, true, act);
        let mut out = vec![item("Move to a new space".into(), Act::WindowToNew(address.into(), here.clone()))];
        for n in self.displays(wins) {
            if n == here {
                continue;
            }
            out.push(MenuItem::line());
            let label = self.info.label_for_name(&n);
            out.push(item(format!("Move to {label}"), Act::WindowToDisplay(address.into(), n.clone())));
            let act = snap.active.get(&n).copied().unwrap_or(0);
            for id in self.info.ids_for(&n, snap).into_iter().filter(|i| self.info.is_own(*i, &n) && *i != act).take(8) {
                out.push(item(format!("Move to {} on {label}", self.info.title(id, &n, "Space")), Act::WindowToSpace(address.into(), id)));
            }
        }
        out
    }

    fn space_menu(&self, st: &State, wins: &Windows, snap: &Snapshot, w: &Win, id: i32) -> Vec<MenuItem> {
        let host = Self::host_of(snap);
        let owner = self.info.owner_name(id);
        let here = host.get(&id).cloned().unwrap_or(if owner.is_empty() { w.output.clone() } else { owner });
        let exists = snap.workspaces.iter().any(|x| x.id == id);
        // Open something there: another window of an app it has, or any app
        // (the App Drawer, once there: what opens lands on the space shown)
        let mut out: Vec<MenuItem> = st
            .shell
            .get::<Apps>()
            .map(|a| apps_on(wins, a, id))
            .unwrap_or_default()
            .into_iter()
            .map(|(app, name)| MenuItem::row(format!("New window of {name}"), true, Act::NewWindow(id, app)))
            .collect();
        out.push(MenuItem::row("Open an app here…".into(), true, Act::OpenApp(id, here.clone())));
        out.push(MenuItem::row(if self.info.names.contains_key(&id) { "Rename space…" } else { "Name space…" }.into(), exists, Act::NameSpace(id)));
        let mut others: Vec<MenuItem> =
            self.displays(wins).into_iter().filter(|n| *n != here).map(|n| MenuItem::row(format!("Move space to {}", self.info.label_for_name(&n)), exists, Act::SpaceToDisplay(id, n))).collect();
        if !others.is_empty() {
            out.push(MenuItem::line());
            out.append(&mut others);
        }
        // Saved layouts: this space's windows saved, or one put back (on
        // this space when it's empty, else a new one)
        let has_windows = wins.clients.iter().any(|c| c.workspace.id == id && !c.pinned);
        out.push(MenuItem::line());
        out.push(MenuItem { text: "Save as layout".into(), header: false, separator: false, enabled: has_windows, act: Some(Act::SaveLayout(id)) });
        let names = wm::layouts::names();
        if !names.is_empty() {
            out.push(MenuItem { text: "Restore layout".into(), header: true, separator: false, enabled: false, act: None });
            for n in names.into_iter().take(6) {
                out.push(MenuItem { text: format!("\u{201c}{n}\u{201d}"), header: false, separator: false, enabled: true, act: Some(Act::RestoreLayout(n)) });
            }
        }
        out
    }

    fn open_menu(&mut self, st: &State, i: usize, items: Vec<MenuItem>, x: f32, y: f32) {
        let h = self.wins[i].h;
        self.wins[i].menu = Some(Menu { items, x, y, up: y > h * 0.6, current: -1 });
        self.key_ctx.set(KeyCtx { searching: false, menu: true });
        let snap = Self::data(st).1;
        Self::push_state(&self.wins[i], &self.gone_win, self.space_gone, &snap);
    }

    fn menu_dismissed(&mut self, st: &mut State, i: usize) {
        self.wins[i].menu = None;
        self.key_ctx.set(KeyCtx { searching: self.mode.on, menu: false });
        let snap = Self::data(st).1;
        Self::push_state(&self.wins[i], &self.gone_win, self.space_gone, &snap);
        if self.open && self.wins[i].output == self.key_out {
            self.wins[i].view.focus();
        }
    }

    fn menu_activate(&mut self, st: &mut State, i: usize, row: i32) {
        let act = self.wins[i].menu.as_ref().and_then(|m| m.items.get(row.max(0) as usize)).filter(|it| it.enabled && row >= 0).and_then(|it| it.act.clone());
        self.menu_dismissed(st, i);
        let snap = Self::data(st).1;
        match act {
            Some(Act::WindowToDisplay(a, n)) => self.move_window_to_display(&a, &n),
            Some(Act::WindowToSpace(a, id)) => self.move_window(&a, id),
            // (after that display's last: no order needed)
            Some(Act::WindowToNew(a, n)) => wm::ask("spaces.sendWindowNew", serde_json::json!([a, n, [], 0])),
            Some(Act::NewWindow(id, app)) => {
                self.go(st, id);
                if let Some(e) = st.shell.get::<Apps>().and_then(|a| a.by_id(&app)) {
                    tessera_core::services::apps::launch(e);
                }
            }
            Some(Act::OpenApp(id, n)) => {
                self.go(st, id);
                tessera_core::shell::ask("panels.show", serde_json::json!(["launchpad", n]));
            }
            Some(Act::SpaceToDisplay(id, n)) => self.move_space(st, &snap, id, &n),
            Some(Act::NameSpace(id)) => self.start_naming(st, i, id),
            Some(Act::SaveLayout(id)) => wm::ask("tiling.saveLayout", serde_json::json!(["", id])),
            Some(Act::RestoreLayout(n)) => {
                wm::ask("panels.closeOpen", serde_json::json!([]));
                wm::ask("tiling.restoreLayout", serde_json::json!([n]));
            }
            None => {}
        }
    }

    // ── A space's name (for the session: host wm/names.rs) ──────────────────

    /// A click on a space: there; on its title: its name is typed there (a
    /// space Hyprland doesn't have yet can't be named: it isn't one)
    fn go_or_name(&mut self, st: &mut State, snap: &Snapshot, i: usize, id: i32, px: f32, py: f32) {
        let on_title = self.wins[i].cells.iter().any(|c| c.id == id && !c.rect.has(px, py) && Self::title_hit(c, px, py));
        if on_title && snap.workspaces.iter().any(|w| w.id == id) {
            self.start_naming(st, i, id);
        } else {
            self.go(st, id);
        }
    }

    fn start_naming(&mut self, st: &mut State, i: usize, id: i32) {
        let Some(t) = self.wins[i].cells.iter().find(|c| c.id == id).map(|c| c.title) else { return };
        // (the keyboard is on the focused display: here, for as long as it's typed)
        if self.wins[i].output != self.key_out {
            for w in &self.wins {
                w.surface.layer.set_keyboard_interactivity(if w.output == self.wins[i].output { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None });
                w.surface.layer.commit();
            }
        }
        let name = self.info.names.get(&id).cloned().unwrap_or_default();
        let hint = format!("Space {}", self.info.number(id));
        let w = &mut self.wins[i];
        w.naming = id;
        w.ui.set_naming_x(t.x + t.w / 2.0);
        w.ui.set_naming_y(t.y);
        w.ui.set_naming_text(name.as_str().into());
        w.ui.set_naming_hint(hint.as_str().into());
        w.ui.set_naming(true);
        let _ = st;
    }

    /// Typed (None: left as it was): the field goes, the keys are Search's again
    fn name_done(&mut self, _st: &mut State, out: &str, name: Option<String>) {
        let Some(i) = self.wins.iter().position(|w| w.output == out) else { return };
        let id = std::mem::take(&mut self.wins[i].naming);
        self.wins[i].ui.set_naming(false);
        if id == 0 || !self.open {
            return;
        }
        if let Some(n) = name {
            wm::ask("names.space", serde_json::json!([id, n]));
        }
        for w in &self.wins {
            let key = w.output == self.key_out;
            if out != self.key_out {
                w.surface.layer.set_keyboard_interactivity(if key { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None });
                w.surface.layer.commit();
            }
            if key {
                w.view.focus();
            }
        }
    }

    // ── The pointer ─────────────────────────────────────────────────────────

    /// The space (and the window in it) under a point
    fn hit(w: &Win, mac: bool, px: f32, py: f32) -> Option<(i32, usize, Option<String>)> {
        for c in &w.cells {
            if c.rect.has(px, py) {
                let (lx, ly) = (px - c.rect.x, py - c.rect.y);
                let win = w.minis.get(&c.id).and_then(|l| l.iter().rev().find(|m| {
                    let r = Rect { w: if mac { m.rect.w.max(4.0) } else { m.rect.w }, h: if mac { m.rect.h.max(4.0) } else { m.rect.h }, ..m.rect };
                    r.has(lx, ly)
                }));
                return Some((c.id, c.row, win.map(|m| m.address.clone())));
            }
        }
        None
    }

    fn zone_at(w: &Win, px: f32, py: f32) -> Option<&ZoneBox> {
        w.zones.iter().find(|z| z.rect.has(px, py))
    }

    fn chip_at(w: &Win, px: f32, py: f32) -> i32 {
        for z in &w.zones {
            for (id, r) in &z.chips {
                if (Rect { x: z.rect.x + r.x, y: z.rect.y + r.y, ..*r }).has(px, py) {
                    return *id;
                }
            }
        }
        0
    }

    fn edge_at(&self, wins: &Windows, w: &Win, px: f32, py: f32) -> String {
        let displays = self.displays(wins);
        if displays.len() < 2 {
            return String::new();
        }
        let here = geo_of(wins, &w.output, (w.w, w.h));
        let others: Vec<(String, Geo)> = displays.iter().filter(|n| **n != w.output).map(|n| (n.clone(), geo_of(wins, n, (w.w, w.h)))).collect();
        spaces::edge_target(here, &others, px, py, 3.0)
    }

    fn pointer(&mut self, st: &mut State, out: &str, px: f32, py: f32, _inside: bool) {
        let Some(i) = self.wins.iter().position(|w| w.output == out) else { return };
        if !self.open {
            return;
        }
        // (searching: the spaces are away, nothing there to point at)
        if self.mode.on && out == self.key_out {
            return;
        }
        let (wins, snap) = Self::data(st);
        let mac = Self::cfg(st).style == "macos";
        let edge = self.edge_at(&wins, &self.wins[i], px, py);
        let w = &mut self.wins[i];
        w.pointer = (px, py);
        let press = w.press.clone();
        match press {
            Press::Window { cell, address, from, moved, ofs } => {
                if !moved && (px - from.0).hypot(py - from.1) <= DRAG {
                    return;
                }
                if !moved {
                    w.drag_win = address.clone();
                    w.press = Press::Window { cell, address: address.clone(), from, moved: true, ofs };
                }
                // the miniature stays whole on screen; the pointer goes on
                let c = &w.ui.get_drag_copy();
                let (cw, chh) = (c.w, c.h);
                let mut copy = c.clone();
                copy.x = (px - ofs.0).clamp(0.0, (w.w - cw).max(0.0));
                copy.y = (py - ofs.1).clamp(0.0, (w.h - chh).max(0.0));
                w.ui.set_drag_copy(copy);
                w.ui.set_dragging_win(true);
                w.edge_zone = edge;
                w.drop_cell = layout::space_at(&w.cells, px, py);
                self.track_zone(st, i, px, py);
                Self::track_new(&mut self.wins[i], mac, px, py);
            }
            Press::Space { id, row, from, moved } => {
                let (cx, cy) = (px.clamp(0.0, w.w - 1.0), py.clamp(0.0, w.h - 1.0));
                let (dx, dy) = (cx - from.0, cy - from.1);
                if !moved && dx.hypot(dy) <= DRAG {
                    return;
                }
                w.press = Press::Space { id, row, from, moved: true };
                w.drag_space = id;
                w.drag_d = (dx, dy);
                w.space_zone = Self::zone_at(w, px, py).map(|z| z.name.clone()).unwrap_or(edge);
                // (over another display's spaces: it goes to that display)
                if let Some(o) = w.cells.iter().find(|c| c.row != row && c.rect.has(px, py)).map(|c| c.row).filter(|_| w.space_zone.is_empty()) {
                    w.space_zone = w.rows.get(o).map(|r| r.0.clone()).unwrap_or_default();
                }
                w.drop_on = if w.space_zone.is_empty() { layout::place_for(&w.cells, row, id, w.drag_d) } else { 0 };
            }
            Press::Tile { id, row, from, window, moved } => {
                let (dxp, dyp) = (px - from.0, py - from.1);
                if !moved && dxp.hypot(dyp) <= 8.0 {
                    return;
                }
                w.press = Press::Tile { id, row, from, window: window.clone(), moved: true };
                if let Some(a) = window {
                    // a window: its app's icon follows the pointer
                    w.drag_win = a.clone();
                    let class = wins.clients.iter().find(|c| c.address == a).map(|c| c.class.clone()).unwrap_or_default();
                    let scale = w.ui.window().scale_factor();
                    if let Some(img) = self.icons.get(st, &class, 30.0, scale, false) {
                        w.ui.set_proxy_icon(img);
                    }
                    w.ui.set_proxy_shown(true);
                    w.ui.set_proxy_x(px);
                    w.ui.set_proxy_y(py);
                    w.edge_zone = edge;
                    // (its title too: it said the window would go there, and
                    // letting go on it did nothing, 24 Dec)
                    w.drop_cell = layout::space_at(&w.cells, px, py);
                    self.icons.flush(send(st));
                    self.track_zone(st, i, px, py);
                    Self::track_new(&mut self.wins[i], mac, px, py);
                } else {
                    // the space, along the strip (and off it toward a zone)
                    let dx = px.clamp(0.0, w.w - 1.0) - from.0;
                    let dy = if w.zones.is_empty() { 0.0 } else { py.clamp(0.0, w.h - 1.0) - from.1 };
                    w.drag_space = id;
                    w.drag_d = (dx, dy);
                    w.space_zone = Self::zone_at(w, px, py).map(|z| z.name.clone()).unwrap_or(edge);
                    w.drop_on = if w.space_zone.is_empty() { layout::place_for(&w.cells, row, id, (dx, 0.0)) } else { 0 };
                }
            }
            Press::None => {
                let hit = Self::hit(w, mac, px, py);
                w.hover_cell = hit.as_ref().map(|h| h.0).unwrap_or(0);
                w.hover_win = hit.as_ref().and_then(|h| h.2.clone()).filter(|_| !mac).unwrap_or_default();
                let title = w.cells.iter().find(|c| Self::title_hit(c, px, py)).map(|c| c.id);
                if let Some(id) = hit.as_ref().map(|h| h.0).or(title) {
                    if !mac {
                        w.picked = id;
                    }
                } else if let (false, Some(row)) = (mac, layout::plus_at(&w.plus, true, px, py)) {
                    w.picked = layout::plus_id(row);
                }
            }
            _ => {}
        }
        let (gone, sg) = (self.gone_win.clone(), self.space_gone);
        Self::push_state(&self.wins[i], &gone, sg, &snap);
    }

    /// Where a dragged window would make a new space, when it's over nothing else
    fn track_new(w: &mut Win, mac: bool, px: f32, py: f32) {
        w.new_drop = if w.drop_cell != 0 || !w.edge_zone.is_empty() || !w.zone_hot.is_empty() || w.chip_hot != 0 {
            None
        } else if mac {
            layout::new_space_drop(&w.cells, &w.plus, w.bar_h, px, py)
        } else {
            layout::grid_space_drop(&w.cells, &w.plus, px, py)
        };
    }

    /// A window dragged over a zone: held there a moment, its spaces open
    fn track_zone(&mut self, st: &State, i: usize, px: f32, py: f32) {
        let w = &mut self.wins[i];
        let over = Self::zone_at(w, px, py).map(|z| z.name.clone()).unwrap_or_default();
        let chip = Self::chip_at(w, px, py);
        w.zone_hot = if chip > 0 { String::new() } else { over.clone() };
        w.chip_hot = chip;
        let out = w.output.clone();
        if !over.is_empty() && w.expanded.as_deref() != Some(over.as_str()) {
            if !w.timers[0].running() {
                let to = send(st);
                let (o, z) = (out.clone(), over.clone());
                w.timers[0].start(slint::TimerMode::SingleShot, Duration::from_millis(600), move || to(Box::new(M::Expand(o.clone(), z.clone()))));
            }
        } else {
            w.timers[0].stop();
        }
        let still = w.expanded.as_ref().is_some_and(|e| *e == over || chip > 0);
        if w.expanded.is_some() && !still {
            if !w.timers[1].running() {
                let to = send(st);
                let z = w.expanded.clone().unwrap_or_default();
                w.timers[1].start(slint::TimerMode::SingleShot, Duration::from_millis(350), move || to(Box::new(M::Collapse(out.clone(), z.clone()))));
            }
        } else {
            w.timers[1].stop();
        }
    }

    fn press(&mut self, st: &mut State, out: &str, px: f32, py: f32, button: i32) {
        let Some(i) = self.wins.iter().position(|w| w.output == out) else { return };
        if !self.open {
            return;
        }
        // (searching: a click outside Search's field and results closes, as
        // in Search's own window)
        if self.mode.on && out == self.key_out {
            if button == 0 {
                self.wins[i].press = Press::Background;
            }
            return;
        }
        // (a space still landing: it's done, the pointer has something new)
        if let Some(l) = &mut self.wins[i].landing {
            l.to.clear();
            self.rebuild(st);
        }
        let (wins, snap) = Self::data(st);
        let mac = Self::cfg(st).style == "macos";
        let w = &self.wins[i];
        let hit = Self::hit(w, mac, px, py);
        let title = w.cells.iter().find(|c| Self::title_hit(c, px, py)).map(|c| (c.id, c.row));
        let plus = layout::plus_at(&w.plus, !mac, px, py);
        let zone = Self::zone_at(w, px, py).map(|z| z.name.clone());
        if button == 1 {
            // right: a space's menu at once (a window's on release)
            if let Some((id, _, None)) = &hit {
                let items = self.space_menu(st, &wins, &snap, w, *id);
                self.open_menu(st, i, items, px, py);
            } else if let (None, Some((id, _)), false) = (&hit, title, mac) {
                let items = self.space_menu(st, &wins, &snap, w, id);
                self.open_menu(st, i, items, px, py);
            } else if let Some((id, _, Some(_))) = &hit {
                if mac {
                    let items = self.space_menu(st, &wins, &snap, w, *id);
                    self.open_menu(st, i, items, px, py);
                }
            }
            return;
        }
        if button != 0 {
            return;
        }
        let w = &mut self.wins[i];
        w.press = if let Some(p) = plus {
            Press::Plus(p)
        } else if let Some(z) = zone {
            Press::Zone(z)
        } else if let Some((id, row, win)) = hit {
            w.pressed_cell = if win.is_some() && !mac { 0 } else { id };
            if mac {
                Press::Tile { id, row, from: (px, py), window: win, moved: false }
            } else if let Some(a) = win {
                let c = w.cells.iter().find(|c| c.id == id).unwrap();
                let mi = w.minis.get(&id).and_then(|l| l.iter().find(|m| m.address == a)).unwrap();
                let (ax, ay) = (c.rect.x + mi.rect.x, c.rect.y + mi.rect.y);
                // its copy, for the drag (the picture it shows)
                let pic = self.thumbs.images.get(&a).cloned();
                let scale = w.ui.window().scale_factor();
                let icon = self.icons.get(st, &mi.class, 32f32.min(mi.rect.h * 0.4).max(12.0), scale, true);
                let m = st.shell.look.material;
                w.ui.set_drag_copy(ui::OvWin {
                    address: a.as_str().into(),
                    x: ax,
                    y: ay,
                    w: mi.rect.w,
                    h: mi.rect.h,
                    radius: if m { if mi.full { 28.0 } else { 12.0 } } else if mi.full { 13.0 } else { 4.0 },
                    has_picture: pic.is_some(),
                    picture: pic.unwrap_or_default(),
                    has_icon: icon.is_some(),
                    icon: icon.clone().unwrap_or_default(),
                    badge: icon.unwrap_or_default(),
                    name: mi.title.as_str().into(),
                    failed: false,
                });
                Press::Window { cell: id, address: a, from: (px, py), moved: false, ofs: (px - ax, py - ay) }
            } else {
                Press::Space { id, row, from: (px, py), moved: false }
            }
        } else if let Some((id, row)) = title {
            if mac {
                Press::Tile { id, row, from: (px, py), window: None, moved: false }
            } else {
                Press::Space { id, row, from: (px, py), moved: false }
            }
        } else if mac && py < w.bar_h {
            Press::None // (a click on the bar doesn't close)
        } else {
            Press::Background
        };
        let (gone, sg) = (self.gone_win.clone(), self.space_gone);
        Self::push_state(&self.wins[i], &gone, sg, &snap);
    }

    fn release(&mut self, st: &mut State, out: &str, px: f32, py: f32, button: i32) {
        let Some(i) = self.wins.iter().position(|w| w.output == out) else { return };
        let (wins, snap) = Self::data(st);
        let mac = Self::cfg(st).style == "macos";
        if button == 1 && self.open && !(self.mode.on && out == self.key_out) {
            // right-click on a window: its menu
            if let Some((_, _, Some(a))) = Self::hit(&self.wins[i], mac, px, py) {
                if !mac {
                    let items = self.window_menu(&wins, &snap, &self.wins[i], &a);
                    self.open_menu(st, i, items, px, py);
                }
            }
            return;
        }
        let press = std::mem::take(&mut self.wins[i].press);
        self.wins[i].pressed_cell = 0;
        let cancel = button == 3;
        match press {
            Press::Window { cell, address, moved, .. } => {
                if !cancel {
                    if moved {
                        self.drop_window(st, i, &address, cell);
                    } else {
                        self.focus_window(st, &address);
                    }
                }
                let w = &mut self.wins[i];
                w.ui.set_dragging_win(false);
                Self::reset_drag(w);
            }
            Press::Space { id, row, moved, .. } => {
                let w = &self.wins[i];
                if moved {
                    let (zone, drop) = (w.space_zone.clone(), w.drop_on);
                    let order = w.rows.get(row).map(|r| r.1.clone()).unwrap_or_default();
                    if !cancel {
                        if !zone.is_empty() {
                            self.move_space(st, &snap, id, &zone);
                        } else if drop > 0 && drop != id {
                            wm::ask("spaces.move", serde_json::json!([order, id, drop]));
                            self.land(st, i, &order, id, drop);
                            return;
                        }
                    }
                    Self::reset_drag(&mut self.wins[i]);
                } else if !cancel {
                    self.go_or_name(st, &snap, i, id, px, py);
                }
            }
            Press::Tile { id, row, window, moved, .. } => {
                if let (Some(a), true) = (&window, moved) {
                    if !cancel {
                        self.drop_window(st, i, a, id);
                    }
                    let w = &mut self.wins[i];
                    w.ui.set_proxy_shown(false);
                    Self::reset_drag(w);
                } else if let (Some(a), false) = (&window, moved) {
                    if !cancel {
                        let a = a.clone();
                        self.focus_window(st, &a);
                    }
                } else if moved {
                    let w = &self.wins[i];
                    let (zone, drop) = (w.space_zone.clone(), w.drop_on);
                    let order = w.rows.get(row).map(|r| r.1.clone()).unwrap_or_default();
                    if !cancel {
                        if !zone.is_empty() {
                            self.move_space(st, &snap, id, &zone);
                        } else if drop > 0 && drop != id {
                            wm::ask("spaces.move", serde_json::json!([order, id, drop]));
                            self.land(st, i, &order, id, drop);
                            return;
                        }
                    }
                    Self::reset_drag(&mut self.wins[i]);
                } else if !cancel {
                    self.go_or_name(st, &snap, i, id, px, py);
                }
            }
            Press::Plus(p) => {
                if !cancel && layout::plus_at(&self.wins[i].plus, !mac, px, py) == Some(p) {
                    self.new_space(st, i, p);
                }
            }
            Press::Zone(z) => {
                if !cancel && Self::zone_at(&self.wins[i], px, py).is_some_and(|zz| zz.name == z) {
                    let id = snap.active.get(&z).copied().filter(|x| *x > 0).unwrap_or_else(|| self.info.id_for(&z, 1));
                    self.go(st, id);
                }
            }
            Press::Background => {
                if !cancel {
                    self.close(st, true);
                }
            }
            Press::None => {}
        }
        if let Some(w) = self.wins.get_mut(i) {
            let (zone_defs_mac, m) = (Self::cfg(st).style == "macos", st.shell.look.material);
            Self::zones_into(&self.info, &snap, w, zone_defs_mac, m);
            Self::push_state(w, &self.gone_win, self.space_gone, &snap);
        }
        // (what changed while it was held)
        if std::mem::take(&mut self.missed) && self.open {
            self.rebuild(st);
        }
    }

    /// A space let go in its new place: it settles there, and stays till its
    /// windows are (rebuild)
    fn land(&mut self, st: &mut State, i: usize, order: &[i32], id: i32, drop: i32) {
        let (wins, snap) = Self::data(st);
        let w = &mut self.wins[i];
        w.landing = wm::Landing::new(order, id, drop, &wins.clients);
        if w.landing.is_none() {
            Self::reset_drag(w);
        } else if let Some(k) = w.cells.iter().position(|c| c.id == id) {
            w.drag_d = layout::aside(&w.cells, id, drop)[k];
            let to = send(st);
            w.land_timer.start(slint::TimerMode::SingleShot, wm::Landing::WAIT + Duration::from_millis(20), move || to(Box::new(M::Landed)));
        }
        Self::push_state(&self.wins[i], &self.gone_win, self.space_gone, &snap);
    }

    /// A window or space dropped elsewhere stays hidden until it lands (or
    /// 1.5 s pass: the move didn't happen)
    fn arm_ungone(&mut self, st: &State) {
        let to = send(st);
        self.gone_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(1500), move || to(Box::new(M::Ungone)));
    }

    /// Glass: the screen behind, the field, the zones and the menu on the plugin's glass
    fn glass(&mut self, st: &mut State) {
        let look = st.shell.look.clone();
        for w in &mut self.wins {
            if !w.surface.mapped.get() || !st.shell.plugin || look.material {
                continue;
            }
            let ui = &w.ui;
            let o = ui.get_openness().clamp(0.0, 1.0);
            // (the spaces as drawn: stepped back, slid down, faded while searching)
            let (k, dy, co) = (ui.get_content_k(), ui.get_content_dy(), ui.get_content_o().clamp(0.0, 1.0));
            let (cx, cy) = (w.w / 2.0, w.h / 2.0);
            let sc = |r: Rect| Rect { x: cx + (r.x - cx) * k, y: cy + (r.y - cy) * k + dy, w: r.w * k, h: r.h * k };
            let mut shapes = Vec::new();
            // the whole screen behind it, blurred: borderless, no lens, no rim
            // (Mission Control's backdrop)
            let mut back = theme::shadow_margin(theme::glass_shape(&look, 0.0, 0.0, w.w, w.h, 0.0, o, 0.0), 0.0);
            back[11] = 0.0;
            shapes.push(back);
            for z in &w.zones {
                let r = sc(z.rect);
                let rad = if !z.chips.is_empty() || z.side.vertical() { 18.0 } else { 22.0 };
                shapes.push(theme::glass_shape(&look, r.x, r.y, r.w, r.h, rad * k, co, 1.0));
            }
            // Search: the field where it is (resting, or rising to Search's
            // place), the results' and web results' panels as they grow
            shapes.extend(search::glass_shapes(&*w.view, &look));
            // (the menu as it's drawn, going back to the pointer too)
            shapes.extend(theme::morph_glass(&look, [ui.get_menu_at_x(), ui.get_menu_at_y(), ui.get_menu_at_w(), ui.get_menu_at_h(), ui.get_menu_at_r()], ui.get_menu_at_o() * o, 0.35));
            let key = tessera_core::theme::glass_key(&shapes);
            if key != w.glass_sent {
                st.shell.glass.set(&w.output, NS, &shapes);
                w.glass_sent = key;
            }
        }
    }
}

impl Part for Overview {
    // (the window it keeps while closed, made ahead and left unmapped)
    fn prewarm(&mut self, st: &mut State) {
        let Some(out) = st.likely_output() else { return };
        if self.wins.is_empty() {
            if let Some(i) = self.window(st, &out) {
                self.wins[i].surface.hide();
                self.search.load_pins(st);
                self.show_pins(st);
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
        self.search.start(st);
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
        // (Search's rows again in the new look, once the windows have it;
        // the field keeps the Overview's placeholder)
        self.search.config_changed(st);
        for w in &self.wins {
            w.view.set_placeholder(Self::placeholder(st));
        }
        if !self.wins.is_empty() {
            self.search.load_pins(st);
            self.show_pins(st);
        }
        // (battery saver went off)
        self.arm_ahead(st);
        if self.open {
            if Self::cfg(st).wallpapers {
                self.wall.want(st, NAME, (400, 250));
            }
            self.rebuild(st);
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        self.search.plugin_changed(st);
        for i in 0..self.wins.len() {
            st.shell.apply_theme(&self.wins[i].ui.global::<ui::Theme>());
            self.wins[i].glass_sent.clear();
            self.look(st, i);
        }
    }

    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        // (Search's apps and icons, while it searches)
        self.search.data(st, what);
        // (the pins' icons drawn ahead, so they're there as it opens)
        if [std::any::TypeId::of::<Apps>(), std::any::TypeId::of::<Icons>()].contains(&what) && !self.wins.is_empty() {
            self.search.load_pins(st);
            self.show_pins(st);
        }
        if what == std::any::TypeId::of::<Windows>() {
            let (wins, _) = Self::data(st);
            self.thumbs.follow(&wins.clients);
            self.forget_rows();
            self.arm_ahead(st);
        }
        // (unlocked)
        if what == std::any::TypeId::of::<ShellState>() {
            self.arm_ahead(st);
        }
        if what == std::any::TypeId::of::<Windows>() || what == std::any::TypeId::of::<Snapshot>() {
            // a window or a space dropped elsewhere shows again where it landed
            let (wins, snap) = Self::data(st);
            if !self.gone_win.is_empty() && landed(wins.clients.iter().find(|c| c.address == self.gone_win).map(|c| c.workspace.id), self.gone_from) {
                self.gone_win.clear();
            }
            if self.space_gone != 0 && landed(Self::host_of(&snap).remove(&self.space_gone), self.space_from.clone()) {
                self.space_gone = 0;
            }
        }
        if self.open && (what == std::any::TypeId::of::<Windows>() || what == std::any::TypeId::of::<Snapshot>() || what == std::any::TypeId::of::<Icons>() || what == std::any::TypeId::of::<Apps>()) {
            // (not mid-drag: the layout under the pointer stays put)
            if self.wins.iter().all(|w| matches!(w.press, Press::None)) {
                self.rebuild(st);
            } else {
                self.missed = true;
            }
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // From the shell (RustWindows.qml): the spaces' blocks and names;
        // and Search's lines while it searches here (its rows, the AI's
        // progress: tessera_core::search_route)
        let msg = match msg.downcast::<serde_json::Value>() {
            Ok(v) => {
                if v["extras"].is_object() || v["quick"].is_object() {
                    self.search.shell_line(st, &v);
                    self.after_search(st);
                }
                if v["spaces"].is_object() {
                    let count = wm::workspace_count(&st.shell.cfg);
                    self.info = spaces::Info::from_json(&v["spaces"], count);
                    self.info.open = wm::spaces_open(&st.shell.cfg);
                    if self.open {
                        self.rebuild(st);
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Shot>() {
            Ok(s) => {
                let new = self.thumbs.got(*s);
                // (taken ahead: it may have pushed an older one over the cap)
                self.forget_rows();
                if new && self.open && !self.shots_due {
                    self.shots_due = true;
                    let to = st.shell.sender(NAME);
                    self.shots_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(50), move || to(Box::new(ShotsDue)));
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<search::Msg>() {
            Ok(m) => {
                self.search_msg(st, *m);
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<ShotsDue>() {
            Ok(_) => {
                self.shots_due = false;
                // (not mid-drag, as data(): the layout under the pointer stays put)
                if self.open && self.wins.iter().all(|w| matches!(w.press, Press::None)) {
                    self.rebuild(st);
                } else {
                    self.missed = true;
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<IconsDone>() {
            Ok(d) => {
                self.icons.done(*d);
                if self.open {
                    self.rebuild(st);
                }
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
                if self.open {
                    self.rebuild(st);
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Ahead => self.take_ahead(st),
            M::Pointer(o, x, y, inside) => self.pointer(st, &o, x, y, inside),
            M::Press(o, x, y, b) => self.press(st, &o, x, y, b),
            M::Release(o, x, y, b) => self.release(st, &o, x, y, b),
            M::ActivateSpace(id) => {
                if id > 0 {
                    self.go(st, id);
                }
            }
            M::NewSpace(o, p) => {
                if let Some(i) = self.wins.iter().position(|w| w.output == o) {
                    self.new_space(st, i, p.max(0) as usize);
                }
            }
            M::ActivateZone(z) => {
                let (_, snap) = Self::data(st);
                let id = snap.active.get(&z).copied().filter(|x| *x > 0).unwrap_or_else(|| self.info.id_for(&z, 1));
                self.go(st, id);
            }
            M::MenuActivate(o, r) => {
                if let Some(i) = self.wins.iter().position(|w| w.output == o) {
                    self.menu_activate(st, i, r);
                }
            }
            M::NameDone(o, t) => self.name_done(st, &o, Some(t)),
            M::NameCancel(o) => self.name_done(st, &o, None),
            M::MenuDismissed(o) => {
                if let Some(i) = self.wins.iter().position(|w| w.output == o) {
                    self.menu_dismissed(st, i);
                }
            }
            M::Closed(o) => self.closed(st, &o),
            M::Expand(o, z) => {
                if let Some(i) = self.wins.iter().position(|w| w.output == o) {
                    let snap = Self::data(st).1;
                    let n = self.info.ids_for(&z, &snap).into_iter().filter(|id| self.info.is_own(*id, &z)).count();
                    let w = &mut self.wins[i];
                    if n > 1 && w.zone_hot == z {
                        w.expanded = Some(z);
                        let (mac, m) = (Self::cfg(st).style == "macos", st.shell.look.material);
                        Self::zones_into(&self.info, &snap, w, mac, m);
                    }
                }
            }
            M::Collapse(o, z) => {
                if let Some(i) = self.wins.iter().position(|w| w.output == o) {
                    let snap = Self::data(st).1;
                    let w = &mut self.wins[i];
                    if w.expanded.as_deref() == Some(z.as_str()) && w.zone_hot != z && w.chip_hot == 0 {
                        w.expanded = None;
                        let (mac, m) = (Self::cfg(st).style == "macos", st.shell.look.material);
                        Self::zones_into(&self.info, &snap, w, mac, m);
                    }
                }
            }
            M::Landed => self.rebuild(st),
            M::Ungone => {
                self.gone_win.clear();
                self.space_gone = 0;
                let snap = Self::data(st).1;
                for w in &self.wins {
                    Self::push_state(w, "", 0, &snap);
                }
            }
        }
    }

    fn keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        // (another window took the keyboard: as the QML panel, close)
        if self.open && self.wins.iter().any(|w| Rc::ptr_eq(&w.surface, s) && w.output == self.key_out && w.menu.is_none()) {
            self.close(st, true);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if let Some(i) = self.wins.iter().position(|w| w.output == name) {
            if self.key_out == name && self.open {
                self.close(st, true);
            }
            let w = self.wins.remove(i);
            if self.key_out == name {
                self.search.attach(st, None);
            }
            Glass::clear_now(&w.output, NS);
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if let Some(w) = self.wins.iter().find(|w| Rc::ptr_eq(&w.surface, s)) {
            let name = w.output.clone();
            self.output_removed(st, &name);
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        for w in &mut self.wins {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
            if let Some(a) = w.a11y.as_mut() {
                a.update(false, f);
            }
            if f && self.refocus && self.open && w.output == self.key_out {
                self.refocus = false;
                w.ui.invoke_refocus();
            }
        }
        if !self.open {
            self.refocus = false;
        }
        self.glass(st);
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.wins.iter_mut().filter_map(|w| w.a11y.as_mut()).collect()
    }

    fn quit(&mut self, _st: &mut State) {
        self.search.quit();
        for w in &self.wins {
            Glass::clear_now(&w.output, NS);
        }
    }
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
    fn a_dropped_window_is_hidden_until_it_has_moved() {
        assert!(!super::landed(Some(3), 3), "other news: still on its way");
        assert!(super::landed(Some(4), 3));
        assert!(super::landed(None, 3), "closed");
    }

    #[test]
    fn the_field_keeps_typing_keys() {
        let k = |t: Key| SharedString::from(t).to_string();
        let empty = KeyCtx::default();
        let typed = KeyCtx { searching: true, menu: false };
        assert!(handles(empty, &k(Key::Escape)) && handles(empty, &k(Key::LeftArrow)));
        // with text the arrows move the cursor
        assert!(!handles(typed, &k(Key::LeftArrow)) && handles(typed, &k(Key::DownArrow)));
        assert!(!handles(empty, "a"));
        // a menu takes Space too
        assert!(handles(KeyCtx { searching: false, menu: true }, " "));
    }

    #[test]
    fn searching_the_keys_are_searchs() {
        let k = |t: Key| SharedString::from(t).to_string();
        let s = search::KeyCtx::default();
        let searching = KeyCtx { searching: true, menu: false };
        // Search's keys, as in its own window: Esc, Enter, the arrows, Tab
        for key in [Key::Escape, Key::Return, Key::UpArrow, Key::DownArrow, Key::Tab] {
            assert!(takes(searching, s, &k(key), false, false));
        }
        // Left and Right move the caret; letters are typed
        assert!(!takes(searching, s, &k(Key::LeftArrow), false, false) && !takes(searching, s, "a", false, false));
        // Quick Look on a file row, as Search's
        let file = search::KeyCtx { has_path: true, ..Default::default() };
        assert!(takes(searching, file, " ", true, false) && !takes(KeyCtx::default(), file, " ", true, false));
        // nothing typed: the spaces' keys (Left and Right pick a space; no Tab)
        assert!(takes(KeyCtx::default(), s, &k(Key::LeftArrow), false, false));
        assert!(!takes(KeyCtx::default(), s, &k(Key::Tab), false, false));
        // the picked space's menu: the Menu key, or Shift+F10
        assert!(takes(KeyCtx::default(), s, &k(Key::Menu), false, false));
        assert!(takes(KeyCtx::default(), s, &k(Key::F10), true, false) && !takes(KeyCtx::default(), s, &k(Key::F10), false, false));
        // a menu open: its keys, searching or not
        let menu = KeyCtx { searching: true, menu: true };
        assert!(takes(menu, s, " ", false, false) && !takes(menu, s, &k(Key::Tab), false, false));
    }

    #[test]
    fn a_spaces_menu_offers_a_new_window_of_its_apps() {
        use tessera_core::services::{apps::Entry, clients::WsRef};
        let e = |id: &str, name: &str, exec: &str| Entry { id: id.into(), name: name.into(), exec: exec.into(), ..Default::default() };
        let apps = Apps::from_entries(vec![e("firefox", "Firefox", "firefox"), e("foot", "Foot", "foot"), e("broken", "Broken", "")]);
        let c = |class: &str, ws: i32, focus: i32| Client { address: format!("{class}{focus}"), class: class.into(), workspace: WsRef { id: ws, name: ws.to_string() }, focus_history_id: focus, ..Default::default() };
        let w = Windows { clients: vec![c("firefox", 1, 3), c("foot", 1, 1), c("foot", 1, 2), c("tessera-settings", 1, 0), c("broken", 1, 4), c("firefox", 2, 5)], ..Default::default() };
        let got = |id: i32| apps_on(&w, &apps, id).into_iter().map(|a| a.1).collect::<Vec<_>>();
        // each once, the last used first; not the shell's own, nor one that can't be started
        assert_eq!(got(1), vec!["Foot", "Firefox"]);
        assert_eq!(got(2), vec!["Firefox"]);
        assert!(got(3).is_empty());
    }

    #[test]
    fn menus_step_over_what_cant_be_chosen() {
        let it = |t: &str, enabled: bool| MenuItem { text: t.into(), header: false, separator: false, enabled, act: None };
        let sep = MenuItem { text: String::new(), header: false, separator: true, enabled: false, act: None };
        let mut m = Menu { items: vec![it("Move to U2720Q", true), sep, it("x", false), it("Move to Space 2 on U2720Q", true)], x: 100.0, y: 100.0, up: false, current: -1 };
        m.step(1);
        assert_eq!(m.current, 0);
        m.step(1);
        assert_eq!(m.current, 3);
        m.step(1);
        assert_eq!(m.current, 3);
        assert_eq!(m.width(), "Move to Space 2 on U2720Q".len() as f32 * 7.5 + 40.0);
        assert_eq!(m.rows_h(), 28.0 * 3.0 + 11.0);
        // near the bottom it opens upward
        let r = Menu { y: 1000.0, up: true, ..m }.rect(1920.0, 1080.0);
        assert!(r.y + r.h <= 1000.0);
        // taller than the screen: held to it, 8 px each side (its rows scroll; #882)
        let long = Menu { items: (0..40).map(|i| it(&format!("Space {i}"), true)).collect(), x: 100.0, y: 300.0, up: false, current: -1 };
        let r = long.rect(1366.0, 768.0);
        assert_eq!((r.y, r.h), (8.0, 768.0 - 16.0));
    }
}
