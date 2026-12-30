//! Settings (rust.surfaces: settings): the window, its sidebar and search,
//! and every page, in both looks with Material's own, as
//! shell/modules/settings (Settings.qml's logic: history, search, paging,
//! finding a row; SettingsGlass.qml and SettingsMaterial.qml's looks; the
//! pages in pages/*.qml).
//!
//! The pieces: config.rs (config.json with Config.qml's keys and defaults,
//! written back atomically), map.rs (SettingsMap.js: sections, parts,
//! aliases), index.rs (what search finds: the rows of the real pages, each
//! built for it), model.rs (a page as blocks of rows and what each
//! control does), pages/ (one module per page group), ui/settings.slint (the
//! window) with ui/settings-kit.slint (the controls) and each page group's
//! own views (ui/settings-<group>.slint).
//!
//! How it opens: Panels.openSettings(page, target) in the QML shell, as
//! before (the shortcut, IPC, the menu bar's system menu, Quick Settings…).
//! shell/modules/settings/RustBridge.qml forwards Panels.settingsOpen,
//! .settingsPage and .settingsTarget while this draws it:
//!   {"cmd":"open","surface":"settings","screen":"DP-1","page":"dock","target":""}
//!   {"cmd":"page","surface":"settings","page":"…","target":"…"}
//!   {"cmd":"close","surface":"settings"}
//! and tells it what only the shell knows (`RustUi.tell("settings", {feed:
//! {<group>: …}})`) and a file chooser's answer (`{picked: {id, path}}`).
//! This asks back with `shell::ask("settings", [what, …])`: ["close"] (it
//! closed itself: Esc), ["page", id] (Panels.settingsPage follows), ["pick",
//! id, folder, title, start, filter] (a file chooser) and ["act", group,
//! what, …] (something only the shell does: a sign-in, a root helper's
//! patch, an install; the bridge's page group files answer).
//!
//! As the QML: a regular window (an xdg toplevel, `prepare_window`), which
//! the compositor places, stacks and resizes (a minimum of 640x480); Esc
//! or the compositor's close button closes it. Not as the QML: the mouse's
//! back and forward buttons aren't told apart (the platform reports other
//! buttons as one). Material's page cookie turns, but Material Symbols draw
//! outlined (Slint can't set the font's FILL axis).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod config;
pub mod index;
pub mod map;
pub mod model;
pub mod pages;

use tessera_core::shell::{self, Command as ShellCommand, Part};
use tessera_core::wayland::{State, Surface, WindowSpec};
use config::Cfg;
use model::{Arg, Ctx, Local, MenuItem, Out, Page, Pages};
use tessera_core::rows::Rows;
use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc};
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

pub const NS: &str = "tessera:settings";
pub const NAME: &str = "settings";
/// The Wi-Fi list's open parts, dropped when the page changes
const WIFI_TRANSIENT: &[&str] = &["wifi.form", "wifi.asking", "wifi.typed", "wifi.hint", "wifi.sharing", "wifi.shareSeen"];
/// The account pages' typed state (forms, a typed password, a question
/// asked): gone when you go to another page or Settings opens again, as
/// the QML's pages made anew
const PAGE_TRANSIENT: &[&str] = &["acct.", "ai.", "cal.", "wr.", "gest.", "focus.", "dict.refreshed", "look.bootRefreshed", "look.login.", "kb.", "dock.filter", "bio.", "fp.", "ie.", "pk.", "displays.selected", "about.rebootAsk"];

/// A page-local key that goes when the page is left or Settings closes
fn transient(k: &str) -> bool {
    k.starts_with("more:") || WIFI_TRANSIENT.iter().any(|w| k.starts_with(w)) || PAGE_TRANSIENT.iter().any(|w| k.starts_with(w))
}
/// Material's cookie steps this often (ms)
const SPIN_MS: u64 = 80;
/// The services' updates (every service's, every tick) wait this long and
/// make one build together, instead of a build of the whole page for each
const DATA_MS: u64 = 120;

/// Something to decode off the UI thread
enum Job {
    /// (key, path, width, height): a picture covering that box
    Picture(String, String, u32, u32),
    /// (key, path, px, style): an app icon (appicon.rs)
    Icon(String, std::path::PathBuf, u32, crate::appicon::Style),
}

/// Its own messages (Msg::Part("settings", …))
pub enum M {
    /// a control's action: its id, what it says, and the build of the page it
    /// was on (Settings::build_no)
    Act(String, Arg, u64),
    Go(String),
    Query(String),
    QueryCommit,
    Back,
    Forward,
    Crumb,
    Menu(String, f32, f32, f32, f32),
    /// a control that opens a popover: where it is in the window
    Anchor(f32, f32, f32, f32),
    /// a key the window got while a menu is open: the menu's
    MenuKey(String),
    PopoverDismiss,
    /// a closed menu or popover is back in its control
    PopupGone,
    MenuPick(i32),
    MenuDismiss,
    Undo,
    ToastOver,
    Close,
    Drag(f32, f32),
    KeyNav(i32),
    /// a background job's result for page-local state
    Local(String, Value),
    /// show the search target, once the page is drawn
    Reveal,
    RevealAgain,
    Unflash,
    /// what a change took away has folded up: left out now
    Folded,
    /// the services' data changed meanwhile: the page built again (DATA_MS)
    DataChanged,
    /// a while after the window, its menu or popover lost the keyboard:
    /// still none of them has it (another window took it): they close
    FocusCheck,
    Picture(String, Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>>),
    /// an app icon drawn (Ctx::icon)
    Icon(String, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>),
}

/// A popover's popup window (settings-popover.slint)
struct PopWin {
    surface: Rc<Surface>,
    ui: ui::SettingsPopover,
    /// the page-local switch that keeps it open (the block's `text`)
    key: String,
    sub: String,
}

/// The menu's popup window (settings-menu.slint)
struct MenuWin {
    surface: Rc<Surface>,
    ui: ui::SettingsMenu,
}

/// A popup closed and going back into its control (Glass): it takes no clicks,
/// and goes for good when it's back (M::PopupGone), or before another popup
/// opens or the window goes (one popup's grab at a time)
enum Leaving {
    Menu(MenuWin),
    Popover(PopWin),
}

/// A build's number, its page and its actions
type Past = (u64, String, Vec<model::Action>);
/// How many earlier builds' actions are kept
const PAST: usize = 8;

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::SettingsWindow,
    a11y: Option<crate::a11y::A11y>,
    /// where it is on its screen (its top-left corner, logical px)
    pos: (f32, f32),
    size: (u32, u32),
}

#[derive(Default)]
pub struct Settings {
    win: Option<Win>,
    open: bool,
    cfg: Cfg,
    page: String,
    /// the file chooser waiting for its answer: the row's id, the page it was
    /// on and that row's own action (a positional id alone ran whatever row
    /// had that place when the answer came back; audit #109)
    picking: Option<(String, String, model::Action)>,
    back: Vec<String>,
    forward: Vec<String>,
    /// how the next page shown comes in (`arrival`), and the pages this
    /// window has shown (their groups come in one by one once)
    arrival: Option<(i32, i32)>,
    seen: std::collections::HashSet<String>,
    /// when something was last done on the page: rows that come with it move in
    touched: Option<std::time::Instant>,
    /// the field being typed in, by its id
    typed: String,
    /// a row or part to show on the page (a search hit, an older link)
    target: String,
    flashing: String,
    query: String,
    index: Vec<index::Entry>,
    index_material: Option<bool>,
    results: Vec<index::Entry>,
    local: Local,
    feed: Value,
    actions: Vec<model::Action>,
    /// which build of the page `actions` are, for M::Act (its ids are places
    /// in one build)
    build_no: Rc<std::cell::Cell<u64>>,
    /// the last few builds' actions (build, page, actions), newest first: a
    /// field that loses the keyboard to a click elsewhere says its text after
    /// the click's page is shown, and ran whatever had its place there (24 Dec)
    past: std::collections::VecDeque<Past>,
    /// the page `actions` were built for, and its first build since it was opened
    built: String,
    built_since: u64,
    menus: HashMap<String, Vec<MenuItem>>,
    menu_id: String,
    /// the open menu's action, as it was when the menu opened: a pick runs
    /// this, never whatever has that position after a rebuild (audit #14: a
    /// Wi-Fi row dropping out above moved "Forget" onto its neighbour)
    menu_action: Option<model::Action>,
    toast_undo: Option<model::Action>,
    toast_timer: slint::Timer,
    reveal_timer: slint::Timer,
    flash_timer: slint::Timer,
    went_timer: slint::Timer,
    /// (a part or row just shown: the page scrolls back to it while it
    /// settles, rows arriving above it, for a few seconds)
    hold_timer: slint::Timer,
    /// the pages made in this window, kept (model.rs Pages)
    pages: Pages,
    /// the sidebar's pages and the search's results: changed in place (a
    /// new model each time made the whole sidebar again on every switch)
    sections: Rows<ui::SSection>,
    found: Rows<ui::SResult>,
    menu_rows: Rows<ui::SOpt>,
    /// the page's choices that are Dropdown.qml's (their own list's size)
    dropdowns: std::collections::HashSet<String>,
    /// the menu open (ActionMenu.qml): its own popup next to its control
    menu: Option<MenuWin>,
    /// the menu a click elsewhere just closed (its id, when): the same click
    /// on its own control must not open it again (Choice.qml toggles)
    menu_dismissed: Option<(String, std::time::Instant)>,
    /// where the last control that opens a popover is (SBus.anchor)
    anchor: (f32, f32, f32, f32),
    /// the page's popover open (Glass › Appearance's Advanced…)
    popover: Option<PopWin>,
    leaving: Vec<Leaving>,
    /// when a click elsewhere closed it: that click on its own button must
    /// not open it again
    popover_dismissed: Option<std::time::Instant>,
    /// Material's open-page cookie: a slow turn, stepped (SPIN_MS)
    spin_timer: slint::Timer,
    /// the keyboard left the window or its menu (FocusCheck, FOCUS_CHECK_MS)
    focus_timer: slint::Timer,
    /// the services' updates, a build for each burst (DATA_MS)
    data_timer: slint::Timer,
    /// every 30 s while open: what shows a time ("Last synced 3 min ago",
    /// the look previews' clocks) moves on, as the QML's 30 s timers
    minute_timer: slint::Timer,
    reveal_tries: u32,
    pictures: HashMap<String, Option<slint::Image>>,
    decoding: std::collections::HashSet<String>,
    waiting: std::collections::VecDeque<Job>,
    running: usize,
}

/// Where a press landed, for an open menu or popover
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pressed {
    Menu,
    Popover,
    Window,
    /// another of the shell's surfaces (the bar, the dock, the desktop…)
    Elsewhere,
}

/// What a press closes (menu, popover), as the QML's popups' CloseOnPressOutside:
/// the menu on any press but its own; the popover on any press outside it
/// (a press in the popover leaves it, but closes a menu over the window).
/// The compositor's popup grab isn't enough: Hyprland counts the popup's
/// parent window as inside the grab, so a press elsewhere in Settings never
/// dismissed the menu (18 Nov)
pub fn closes_on_press(at: Pressed) -> (bool, bool) {
    match at {
        Pressed::Menu => (false, false),
        Pressed::Popover => (true, false),
        Pressed::Window | Pressed::Elsewhere => (true, true),
    }
}

/// How long after the keyboard left the window (or its menu) the menu and
/// popover close if none of them has it again: the keyboard may move from the
/// window to its own popup in between (leave, then enter)
pub const FOCUS_CHECK_MS: u64 = 200;

/// The press on a menu's own control within this long of a press elsewhere
/// closing it: the same click, not one to open it again (Choice.qml toggles)
pub const REOPEN_GUARD_MS: u64 = 500;

/// The window's size in each look (Settings.qml's implicit size)
pub fn window_size(material: bool) -> (u32, u32) {
    if material {
        (1040, 700)
    } else {
        (860, 620)
    }
}

/// Where a window of size `w`×`h` sits on a screen of `sw`×`sh`: centred,
/// or kept where it was moved to (inside the screen)
pub fn place(sw: f32, sh: f32, w: f32, h: f32, at: Option<(f32, f32)>) -> (f32, f32) {
    let (x, y) = at.unwrap_or(((sw - w) / 2.0, (sh - h) / 2.0));
    (x.clamp(0.0, (sw - w).max(0.0)).round(), y.clamp(0.0, (sh - h).max(0.0)).round())
}

/// The page an id names now (an older id goes where it lives), and the
/// part to show there
pub fn resolve(page: &str, target: &str) -> (String, String) {
    let (p, t) = match map::alias(page) {
        Some((p, part)) => (p.to_string(), if target.is_empty() { part.to_string() } else { target.to_string() }),
        None => (if page.is_empty() { "appearance".to_string() } else { page.to_string() }, target.to_string()),
    };
    // (a row that moved to another page: that page, showing it)
    (map::moved(&p, &t).to_string(), t)
}

/// A menu's size (logical px) for its longest label (in characters) and
/// its number of items (ActionMenu.qml: width max(240/220, the label +
/// 60/44 + 10), height min(360/320, items × 44/32 + 10))
pub fn menu_size(material: bool, longest: usize, n: usize) -> (u32, u32) {
    menu_box(&MenuKind::Menu, material, longest, n, 0, 0.0)
}

/// Which list a menu is: ActionMenu.qml's (a Choice, a row's "…"),
/// Dropdown.qml's (its own list: 36/28 px rows, at least the control's width
/// and 200, at most 280 tall), or a pointer menu (PointerMenu.qml)
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MenuKind {
    Menu,
    Dropdown,
    Pointer,
}

/// A row's height in a menu of this kind
pub fn menu_item_h(kind: &MenuKind, material: bool) -> f32 {
    match kind {
        MenuKind::Dropdown => if material { 36.0 } else { 28.0 },
        // (a row's right-click menu is PointerMenu → ContextMenu.qml: 28 px rows in both looks)
        MenuKind::Pointer => 28.0,
        _ => if material { 44.0 } else { 32.0 },
    }
}

/// A separator's height: 11 px in a pointer menu (ContextMenu.qml), 9 in ActionMenu's
pub fn sep_h(kind: &MenuKind) -> f32 {
    if *kind == MenuKind::Pointer { 11.0 } else { 9.0 }
}

/// Rows that come within this of something done on the page came with it
/// (a switch's own rows: the setting saved, then the feed's answer)
const TOUCHED_MS: u64 = 400;

/// Whether something done on the page is a letter typed (a field says 0 and
/// its text; emptied, only the field's id tells): a list filtered as you
/// type must not come in again at every key. (A switch says "toggle": taken for
/// typing, the rows it shows and hides never moved; 25 Dec)
fn types(id: &str, arg: &Arg, typed: &str) -> bool {
    arg.i == 0 && arg.s != "toggle" && (!arg.s.is_empty() || id == typed)
}

/// Where the middle of the control (`aw` wide) is over its popup's top edge
/// (`w` wide): the popup grows out of it. At the pointer: its corner; else
/// the right edges line up, or the left ones when the popup is narrower
pub fn grow_x(kind: &MenuKind, aw: f32, w: f32) -> f32 {
    if *kind == MenuKind::Pointer {
        return 0.0;
    }
    ((w - aw).max(0.0) + aw / 2.0).clamp(0.0, w)
}

/// That control's footprint inside the popup's top edge (x, w, h), for the
/// morph; no width: at the pointer
fn grow_box(kind: &MenuKind, aw: f32, ah: f32, w: f32, h: f32) -> [f32; 3] {
    if *kind == MenuKind::Pointer {
        return [0.0; 3];
    }
    let fw = aw.clamp(1.0, w.max(1.0));
    [(grow_x(kind, aw, w) - fw / 2.0).clamp(0.0, (w - fw).max(0.0)), fw, ah.clamp(1.0, h.max(1.0))]
}

/// A menu's size (logical px): its longest label (characters), its rows,
/// its separators (`sep_h` each), the control's width
pub fn menu_box(kind: &MenuKind, material: bool, longest: usize, n: usize, lines: usize, control_w: f32) -> (u32, u32) {
    let item = menu_item_h(kind, material);
    let (max_h, min_w, pad, per_char) = if material { (360.0, 240.0, 70.0, 7.6) } else { (320.0, 220.0, 54.0, 7.4) };
    // (Dropdown.qml: as wide as the control, 200 at least, and wide enough
    // for its longest item (480 at most) so long options aren't cut; 4/5 px
    // above and below)
    let (w, h) = match kind {
        MenuKind::Dropdown => (control_w.max(200.0).max((longest as f32 * per_char + pad).min(480.0)), (n as f32 * item + if material { 8.0 } else { 10.0 }).min(280.0)),
        _ => ((longest as f32 * per_char + pad).max(min_w).min(480.0), (n as f32 * item + lines as f32 * sep_h(kind) + 10.0).min(max_h)),
    };
    (w.ceil() as u32, h.ceil() as u32)
}

/// How a page comes in (Glass, 24 Dec): (x, y) as settings.slint's
/// page-changed takes them. Along the toolbar's arrows and into or out of a
/// subpage sideways, between sections up or down as they are in the sidebar
pub fn travel(from: &str, to: &str, step: Option<bool>) -> (i32, i32) {
    if from.is_empty() || from == to {
        return (0, 0);
    }
    if let Some(forward) = step {
        return (if forward { 1 } else { -1 }, 0);
    }
    let sub = |p: &str| p.contains('/') || map::standalone_part(p).is_some();
    let depth = |p: &str| if sub(p) { p.matches('/').count().max(1) } else { 0 };
    let (a, b) = (map::section_id_of(from), map::section_id_of(to));
    if a == b {
        return (if depth(to) < depth(from) { -1 } else { 1 }, 0);
    }
    if sub(to) {
        return (1, 0);
    }
    let at = |id: &str| map::SECTIONS.iter().position(|s| s.id == id);
    (0, if at(b) < at(a) { -1 } else { 1 })
}

/// The next page shown comes in: which way (`travel`), and its groups one
/// after another if it's new. None with a row to show on it (a search hit):
/// the page scrolls to it, and a page still moving would give the wrong place
fn arrival(from: &str, to: &str, target: &str, step: Option<bool>) -> Option<(i32, i32)> {
    target.is_empty().then(|| travel(from, to, step))
}

/// Back and forward, like a browser: going to a page puts the one shown on
/// the back list (50 at most) and clears forward
pub fn visit(back: &mut Vec<String>, forward: &mut Vec<String>, shown: &str, to: &str) {
    if shown != to && !shown.is_empty() {
        back.push(shown.to_string());
        if back.len() > 50 {
            back.remove(0);
        }
        forward.clear();
    }
}

impl Settings {
    fn sender(st: &State) -> impl Fn(M) + Clone + 'static {
        let to = st.shell.sender(NAME);
        move |m: M| to(Box::new(m))
    }

    // ── The window ──────────────────────────────────────────────────────

    /// The window's size on the screen it opens on (the focused one when none is named)
    fn fitted(st: &State, name: &str) -> (u32, u32) {
        let screen = tessera_core::surfaces::kit::screen_named(st, name).unwrap_or((1920.0, 1080.0));
        tessera_core::surfaces::kit::fit_window(window_size(st.shell.look.material), screen)
    }

    fn make_window(&mut self, st: &mut State, name: &str) {
        let size = Self::fitted(st, name);
        // (a regular window, an xdg toplevel: the compositor places, stacks
        // and resizes it, as the QML's FloatingWindow)
        let surface = st.prepare_window(WindowSpec {
            title: "Tessera Settings",
            app_id: "tessera-settings",
            namespace: NS,
            size,
            // (no minimum: given before the first frame, Hyprland opens a floating
            // window at its minimum instead of the size asked for)
            min_size: (0, 0),
        });
        let ui = ui::SettingsWindow::new().expect("SettingsWindow");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        self.pages.clear();
        self.seen.clear();
        ui.set_pages(ModelRc::from(self.pages.model.clone()));
        ui.set_sections(self.sections.model());
        ui.set_results(self.found.model());
        ui.set_cookie(crate::surfaces::shapes::outline("cookie9").into());
        let s = Self::sender(st);
        macro_rules! on {
            ($set:ident, |$($a:ident),*| $m:expr) => {{
                let s = s.clone();
                ui.$set(move |$($a),*| s($m));
            }};
            ($set:ident, $m:expr) => {{
                let s = s.clone();
                ui.$set(move || s($m));
            }};
        }
        on!(on_go, |p| M::Go(p.to_string()));
        on!(on_query, |q| M::Query(q.to_string()));
        on!(on_query_commit, M::QueryCommit);
        on!(on_back, M::Back);
        on!(on_forward, M::Forward);
        on!(on_crumb_clicked, M::Crumb);
        on!(on_menu_pick, |i| M::MenuPick(i));
        on!(on_menu_dismiss, M::MenuDismiss);
        on!(on_undo, M::Undo);
        on!(on_close_window, M::Close);
        on!(on_drag, |dx, dy| M::Drag(dx, dy));
        on!(on_key_nav, |d| M::KeyNav(d));
        on!(on_menu_key, |k| M::MenuKey(k.to_string()));
        {
            let bus = ui.global::<ui::SBus>();
            let s1 = s.clone();
            let no = self.build_no.clone();
            bus.on_act(move |id, i, f, t| s1(M::Act(id.to_string(), Arg { i, f, s: t.to_string(), id: id.to_string() }, no.get())));
            let s2 = s.clone();
            bus.on_menu(move |id, x, y, w, h| s2(M::Menu(id.to_string(), x, y, w, h)));
            let s3 = s.clone();
            bus.on_anchor(move |x, y, w, h| s3(M::Anchor(x, y, w, h)));
        }
        ui.show().expect("show settings");
        {
            let s = s.clone();
            self.minute_timer.start(slint::TimerMode::Repeated, Duration::from_secs(30), move || s(M::DataChanged));
        }
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: name.to_string(), surface, ui, a11y, pos: (0.0, 0.0), size });
    }

    fn drop_window(&mut self, st: &mut State) {
        self.close_menu(st);
        self.close_popover(st);
        self.drop_leaving(st);
        self.focus_timer.stop();
        self.spin_timer.stop();
        self.minute_timer.stop();
        if let Some(w) = self.win.take() {
            // (its pages' elements go with it; the next window makes its own)
            self.pages.clear();
            // (hidden first: Slint keeps a shown window, and with it the surface, alive)
            let _ = w.ui.hide();
            w.surface.hide();
            st.drop_surface(&w.surface);
        }
    }

    // ── The menu (ActionMenu.qml) ───────────────────────────────────────

    /// The menu for `id` as a popup by its control (x, y, w, h: the control
    /// in the window, logical px): below it, right edges lined up, 4 px
    /// apart; the compositor flips it above or slides it when there's no
    /// room. Sized from its items as ActionMenu.qml: 44/32 px each, 360/320
    /// at most (it scrolls inside), at least 240/220 wide.
    fn open_menu(&mut self, st: &mut State, id: String, at: (f32, f32, f32, f32)) {
        self.drop_leaving(st);
        let Some(items) = self.menus.get(&id) else { return };
        let Some(win) = &self.win else { return };
        let material = st.shell.look.material;
        let rows: Vec<ui::SOpt> = items
            .iter()
            .map(|m| ui::SOpt { text: m.text.as_str().into(), on: m.checked, off: !m.enabled, style: if m.danger { 2 } else { 0 }, icon: model::ic(&m.icon), num: if m.separator { 1.0 } else { 0.0 }, ..Default::default() })
            .collect();
        let checked = rows.iter().position(|r| r.on).map_or(0, |i| i as i32);
        let (x, y, aw, ah) = at;
        // (a 0 height: opened at the pointer, its left edge there)
        let kind = if ah <= 0.0 { MenuKind::Pointer } else if self.dropdowns.contains(&id) { MenuKind::Dropdown } else { MenuKind::Menu };
        let lines = rows.iter().filter(|r| r.num > 0.5).count();
        let (w, h) = menu_box(&kind, material, rows.iter().map(|r| r.text.chars().count()).max().unwrap_or(0), rows.len(), lines, aw);
        self.menu_rows.set(rows);
        let spec = tessera_core::wayland::PopupSpec {
            namespace: "tessera:settings-menu",
            anchor: (x.round() as i32, y.round() as i32, aw.round().max(1.0) as i32, ah.round().max(1.0) as i32),
            size: (w, h),
            offset: if kind == MenuKind::Pointer { (0, 0) } else { ((aw.round() as i32 - w as i32).min(0), 4) },
            above: false,
            grab: true,
        };
        let Some(surface) = st.prepare_popup(&win.surface, spec) else {
            eprintln!("tessera-ui: settings: no popup for the menu");
            return;
        };
        let ui = ui::SettingsMenu::new().expect("SettingsMenu");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.set_items(self.menu_rows.model());
        ui.set_item_h(menu_item_h(&kind, material));
        ui.set_at_pointer(kind == MenuKind::Pointer);
        // (Dropdown.qml: the keys start on the chosen one)
        if kind == MenuKind::Dropdown {
            ui.set_current(checked);
            ui.set_dropdown(true);
        }
        let s = Self::sender(st);
        {
            let s = s.clone();
            ui.on_pick(move |i| s(M::MenuPick(i)));
        }
        ui.on_dismiss(move || s(M::MenuDismiss));
        let [fx, fw, fh] = grow_box(&kind, aw, ah, w as f32, h as f32);
        ui.set_from_x(fx);
        ui.set_from_w(fw);
        ui.set_from_h(fh);
        let s = Self::sender(st);
        ui.on_gone(move || s(M::PopupGone));
        ui.show().expect("show the settings menu");
        ui.invoke_opened();
        ui.invoke_settle(checked);
        win.ui.set_menu_id(id.as_str().into());
        win.ui.set_menu_open(true);
        win.ui.global::<ui::SBus>().set_menu_shown(id.as_str().into());
        self.local.insert("menu.open".into(), Value::Bool(true));
        self.menu_action = action_for(&self.actions, &id);
        self.menu_id = id;
        self.menu = Some(MenuWin { surface, ui });
    }

    // ── A popover (a page's QQC.Popup) ──────────────────────────────────

    /// The page's popover as built now: opened by the control that asked
    /// (below it, right edges lined up, 8 px apart, as the QML's
    /// `y: parent.height + 8; x: parent.width - width`), kept up to date in
    /// place (its lists kept: a slider being dragged in it stays), closed
    /// when the page no longer has it
    fn sync_popover(&mut self, st: &mut State, want: Option<ui::SBlock>) {
        let Some(mut b) = want else {
            self.close_popover(st);
            return;
        };
        if let Some(p) = &self.popover {
            if p.sub == b.sub.as_str() {
                let old = p.ui.get_b();
                b.data = model::keep(&old.data, b.data);
                if old != b {
                    p.ui.set_b(b);
                }
                return;
            }
            self.close_popover(st);
        }
        let key = b.text.to_string();
        // (the click that closed it, on its own button, asked to open it again)
        if self.popover_dismissed.take().is_some_and(|t| t.elapsed() < Duration::from_millis(REOPEN_GUARD_MS)) {
            self.local.remove(&key);
            return;
        }
        self.drop_leaving(st);
        let Some(win) = &self.win else { return };
        let (x, y, aw, ah) = self.anchor;
        // (300 wide; as tall as the window has room for, at most 840, the rest scrolls)
        let (w, h) = (300u32, (win.size.1 as i32 - 56).clamp(240, 840) as u32);
        let spec = tessera_core::wayland::PopupSpec {
            namespace: "tessera:settings-popover",
            anchor: (x.round() as i32, y.round() as i32, aw.round().max(1.0) as i32, ah.round().max(1.0) as i32),
            size: (w, h),
            offset: ((aw.round() as i32 - w as i32).min(0), 8),
            above: false,
            grab: true,
        };
        let Some(surface) = st.prepare_popup(&win.surface, spec) else {
            eprintln!("tessera-ui: settings: no popup for the popover");
            return;
        };
        let ui = ui::SettingsPopover::new().expect("SettingsPopover");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let s = Self::sender(st);
        {
            let s = s.clone();
            let no = self.build_no.clone();
            ui.global::<ui::SBus>().on_act(move |id, i, f, t| s(M::Act(id.to_string(), Arg { i, f, s: t.to_string(), id: id.to_string() }, no.get())));
        }
        ui.on_dismiss(move || s(M::PopoverDismiss));
        let sub = b.sub.to_string();
        ui.set_b(b);
        let [fx, fw, fh] = grow_box(&MenuKind::Menu, aw, ah, w as f32, h as f32);
        ui.set_from_x(fx);
        ui.set_from_w(fw);
        ui.set_from_h(fh);
        let s = Self::sender(st);
        ui.on_gone(move || s(M::PopupGone));
        ui.show().expect("show the settings popover");
        ui.invoke_opened();
        self.popover = Some(PopWin { surface, ui, key, sub });
    }

    /// The popover gone, and the page's switch that kept it open off
    fn close_popover(&mut self, st: &mut State) {
        if let Some(p) = self.popover.take() {
            self.local.remove(&p.key);
            p.ui.invoke_leave();
            self.leave(st, Leaving::Popover(p));
        }
    }

    /// Clicks go through it at once; it goes when it's back in its control
    /// (Material's now, as the QML's)
    fn leave(&mut self, st: &mut State, l: Leaving) {
        let (s, t) = match &l {
            Leaving::Menu(m) => (&m.surface, m.ui.get_t()),
            Leaving::Popover(p) => (&p.surface, p.ui.get_t()),
        };
        st.set_input_region(s, Some(&[]));
        self.leaving.push(l);
        // (closed before its first frame: it never moved, so nothing will
        // say it's back; unseen, it kept the keys and took the next click)
        if st.shell.look.material || t <= 0.001 {
            self.drop_leaving(st);
        }
    }

    fn drop_leaving(&mut self, st: &mut State) {
        // (in the order they were closed: a menu before the popover under it)
        for l in std::mem::take(&mut self.leaving) {
            let s = match l {
                Leaving::Menu(m) => {
                    let _ = m.ui.hide();
                    m.surface
                }
                Leaving::Popover(p) => {
                    let _ = p.ui.hide();
                    p.surface
                }
            };
            s.hide();
            st.drop_surface(&s);
        }
    }

    /// The window, its menu or its popover
    fn owns(&self, s: &Rc<Surface>) -> bool {
        self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s))
            || self.menu.as_ref().is_some_and(|m| Rc::ptr_eq(&m.surface, s))
            || self.popover.as_ref().is_some_and(|p| Rc::ptr_eq(&p.surface, s))
    }

    fn close_menu(&mut self, st: &mut State) {
        if let Some(m) = self.menu.take() {
            m.ui.invoke_leave();
            self.leave(st, Leaving::Menu(m));
        }
        self.menu_id.clear();
        self.menu_action = None;
        self.local.remove("menu.open");
        if let Some(w) = &self.win {
            w.ui.set_menu_open(false);
            w.ui.global::<ui::SBus>().set_menu_shown("".into());
        }
    }

    fn open(&mut self, st: &mut State, screen: Option<&str>, page: &str, target: &str) {
        let name = screen.filter(|s| !s.is_empty()).map(String::from).or_else(|| self.win.as_ref().map(|w| w.output.clone())).unwrap_or_default();
        let size = Self::fitted(st, &name);
        if self.win.as_ref().is_some_and(|w| w.output != name || w.size != size) {
            self.drop_window(st);
        }
        let fresh = self.win.is_none();
        if fresh {
            self.make_window(st, &name);
        }
        if !self.open {
            // (opening again: the page's own state starts over, as the QML
            // window is made anew each time)
            self.forget_page_state();
            // (what was read once is read again: audit #111)
            model::read_again(&mut self.local);
            self.query.clear();
            self.results.clear();
            if let Some(w) = &self.win {
                w.ui.invoke_clear_search();
            }
        }
        let reopened = !self.open;
        self.open = true;
        self.cfg.reload(tessera_core::saver::raw(&st.shell.cfg));
        // (each opening: the search list made afresh at the first search,
        // from the pages as they are then)
        self.read_index(st);
        if !page.is_empty() || self.page.is_empty() {
            self.go(st, page, target, None);
        } else {
            self.arrival = arrival("", &self.page, target, None);
            self.target = target.to_string();
            self.flashing.clear();
            self.rebuild(st);
        }
        if reopened {
            // (a window opened anew has no history yet, as the QML's: the
            // page it was on last isn't a step back)
            self.back.clear();
            self.forward.clear();
        }
        self.sync_chrome(st);
    }

    /// The page's typed state goes (forms, typed passwords and keys, a
    /// question asked); a fingerprint enrolment the sheet was showing is
    /// stopped, so the reader isn't left claimed
    fn forget_page_state(&mut self) {
        if self.local.get("fp.sheet").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
            // (the shell cancels only when it is enrolling)
            shell::ask("settings", json!(["act", "system", "fpCancel"]));
        }
        self.local.retain(|k, _| !transient(k));
    }

    fn close(&mut self, st: &mut State, say: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        // (the note being typed is kept as leaving its box keeps it: the window
        // goes before the box can say so)
        if let Some(Value::String(t)) = self.local.remove("ai.note") {
            self.cfg.set("ai.customInstructions", pages::accounts::ai::clean(&t).into());
        }
        // (secrets typed but not sent don't stay in memory until next time)
        self.forget_page_state();
        self.past.clear();
        self.spin_timer.stop();
        self.close_menu(st);
        self.close_popover(st);
        // (their window goes from under them)
        self.drop_leaving(st);
        self.toast_timer.stop();
        self.toast_undo = None;
        if let Some(w) = &self.win {
            w.ui.set_menu_open(false);
            w.ui.set_toast_shown(false);
        }
        // (the window goes; the next open makes a fresh one, as the QML's)
        self.drop_window(st);
        // (decoded pictures and icons go with it: kept for ever, every
        // wallpaper folder visited stayed in memory, and a file replaced
        // under the same name kept its old picture; audit #110)
        self.pictures.clear();
        self.decoding.clear();
        self.waiting.clear();
        self.picking = None;
        if say {
            shell::ask("settings", json!(["close"]));
        }
    }

    /// The search list is made again at the next search (from the real
    /// pages, in this look: `live_index`)
    fn read_index(&mut self, st: &State) {
        self.index_material = Some(st.shell.look.material);
        self.index.clear();
    }

    /// The search list from the pages themselves (#887): each built as it
    /// would show now, with a copy of the settings and the page state, and
    /// nothing it asks for run (model::while_indexing), then its rows read
    fn live_index(&self, st: &State) -> Vec<index::Entry> {
        let t = std::time::Instant::now();
        let material = st.shell.look.material;
        let screens: Vec<String> = st.outputs_now().into_iter().map(|o| o.1).collect();
        let built: Vec<(String, Page)> = model::while_indexing(|| {
            index::PAGE_IDS
                .iter()
                .filter_map(|id| {
                    let mut cfg = Cfg::default();
                    cfg.file = self.cfg.file.clone();
                    let mut local = self.local.clone();
                    let mut out = Out::default();
                    let mut page = Page::default();
                    // (a page that can't be built as things are now is left
                    // out of the list, never the end of Settings)
                    let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let mut cx = Ctx {
                            shell: &st.shell,
                            cfg: &mut cfg,
                            feed: &self.feed,
                            local: &mut local,
                            page: id,
                            material,
                            dark: st.shell.look.dark,
                            out: &mut out,
                            tx: st.tx.clone(),
                            screens: screens.clone(),
                            pictures: &self.pictures,
                        };
                        pages::build(&mut cx, &mut page);
                    }));
                    built.is_ok().then(|| (id.to_string(), page))
                })
                .collect()
        });
        let idx = index::from_pages(&built);
        if crate::env::is_set("DEBUG") {
            eprintln!("debug: settings: search list from {} pages, {} rows, in {:.1} ms", built.len(), idx.len(), t.elapsed().as_secs_f64() * 1000.0);
        }
        idx
    }

    // ── Paging ──────────────────────────────────────────────────────────

    /// Go to a page (an older id goes where it lives) and show `target` on it;
    /// `step`: through the history, forward or back
    fn go(&mut self, st: &mut State, page: &str, target: &str, step: Option<bool>) {
        let (page, target) = resolve(page, target);
        if step.is_none() {
            visit(&mut self.back, &mut self.forward, &self.page.clone(), &page);
        }
        let changed = page != self.page;
        self.arrival = arrival(&self.page, &page, &target, step);
        self.page = page.clone();
        self.target = target;
        self.flashing.clear();
        if changed {
            // (another page: a reveal on the last one holds nothing now)
            self.hold_timer.stop();
            if let Some(w) = &self.win {
                w.ui.global::<ui::SBus>().set_reveal_hold(false);
            }
            shell::ask("settings", json!(["page", page]));
            // (another page: More options close, and the Wi-Fi list's password
            // row, join form and share card go, as WifiList.qml's when hidden)
            self.forget_page_state();
            // (a picture that couldn't be read is tried again on the next
            // page, and a long browse never keeps more than a few hundred)
            self.pictures.retain(|_, p| p.is_some());
            if self.pictures.keys().filter(|k| !model::last_look(k)).count() > 600 {
                self.pictures.clear();
            }
        }
        self.rebuild(st);
        self.sync_chrome(st);
    }

    fn step(&mut self, st: &mut State, forward: bool) {
        let to = if forward {
            if self.forward.is_empty() {
                return;
            }
            let to = self.forward.remove(0);
            self.back.push(self.page.clone());
            to
        } else {
            let Some(to) = self.back.pop() else { return };
            self.forward.insert(0, self.page.clone());
            to
        };
        self.go(st, &to, "", Some(forward));
    }

    /// The sidebar, the search results, the toolbar
    fn sync_chrome(&mut self, st: &State) {
        let Some(w) = &self.win else { return };
        let material = st.shell.look.material;
        let current = map::section_id_of(&self.page).to_string();
        let mut last_group = "";
        let sections: Vec<ui::SSection> = map::SECTIONS
            .iter()
            .map(|s| {
                let group = if s.group != last_group { s.group } else { "" };
                last_group = s.group;
                ui::SSection { id: s.id.into(), name: s.name.into(), group: group.into(), icon: model::ic(s.icon), color: model::color(s.color), current: s.id == current }
            })
            .collect();
        self.sections.set(sections);
        let results: Vec<ui::SResult> = self
            .results
            .iter()
            .map(|e| {
                let sec = map::section_of(&e.page);
                ui::SResult {
                    page: e.page.as_str().into(),
                    text: e.text.as_str().into(),
                    r#where: sec.map_or("", |s| s.name).into(),
                    icon: model::ic(sec.map_or("gear", |s| s.icon)),
                    color: sec.map_or(slint::Color::from_rgb_u8(0x8e, 0x8e, 0x93), |s| model::color(s.color)),
                    section: e.section,
                }
            })
            .collect();
        self.found.set(results);
        w.ui.set_searching(!self.query.trim().is_empty());
        w.ui.set_section_id(current.as_str().into());
        w.ui.set_can_back(!self.back.is_empty());
        w.ui.set_can_forward(!self.forward.is_empty());
        let _ = material;
    }

    // ── The page ────────────────────────────────────────────────────────

    /// Build the page on show again (after a change, new data, another page)
    fn rebuild(&mut self, st: &mut State) {
        if !self.open || self.win.is_none() {
            return;
        }
        let material = st.shell.look.material;
        let mut out = Out::default();
        let mut page = Page::default();
        let page_id = self.page.clone();
        {
            let mut cx = Ctx {
                shell: &st.shell,
                cfg: &mut self.cfg,
                feed: &self.feed,
                local: &mut self.local,
                page: &page_id,
                material,
                dark: st.shell.look.dark,
                out: &mut out,
                tx: st.tx.clone(),
                screens: st.outputs_now().into_iter().map(|o| o.1).collect(),
                pictures: &self.pictures,
            };
            pages::build(&mut cx, &mut page);
        }
        // A row to show: open the More options it's in, then mark it
        let mut reveal = false;
        if !self.target.is_empty() {
            if let Some(key) = page.folded_key_of(&self.target) {
                self.local.insert(key, Value::Bool(true));
                return self.rebuild(st);
            }
            reveal = self.target != self.flashing;
        }
        // (until M::Unflash: a build for something else meanwhile, a service's
        // update, took the mark off again at once)
        if !self.flashing.is_empty() {
            page.mark(&self.flashing);
        }
        for s in std::mem::take(&mut out.want) {
            st.shell.want(s);
        }
        let before = std::mem::replace(&mut self.actions, std::mem::take(&mut out.actions));
        let no = self.build_no.get();
        if self.built != page_id {
            self.built_since = no + 1;
        }
        self.past.push_front((no, std::mem::replace(&mut self.built, page_id.clone()), before));
        self.past.truncate(PAST);
        self.build_no.set(no + 1);
        self.menus = model::menus(&page, &out.menus);
        self.dropdowns = model::dropdowns(&page);
        let t = std::time::Instant::now();
        let mut blocks = model::to_ui(&page, material);
        let by_hand = self.touched.is_some_and(|t| t.elapsed() < Duration::from_millis(TOUCHED_MS));
        let brought = self.pages.mark_came(&page_id, &mut blocks, by_hand);
        // (Reduce motion: rows go at once)
        let went = !self.cfg.b("appearance.reduceMotion") && self.pages.mark_went(&page_id, &mut blocks, by_hand);
        let fresh = self.pages.show(&page_id, blocks);
        // (taken by every build: one kept would play on a later one)
        let arrival = self.arrival.take();
        let first = fresh && self.seen.insert(page_id.clone());
        if fresh && crate::env::is_set("DEBUG") {
            eprintln!("debug: settings: {page_id} shown in {:.1} ms (kept: {})", t.elapsed().as_secs_f64() * 1000.0, self.pages.ids().join(" "));
        }
        let sec = map::section_of(&page_id);
        // (a part opened on its own, `settings biometrics`: its own title
        // under its section's crumb, as a subpage)
        let part = map::standalone_part(&page_id);
        let is_sub = page_id.contains('/') || part.is_some();
        if let Some(w) = &self.win {
            let name = sec.map_or("", |s| s.name);
            let title = match part {
                Some((_, t)) => t,
                None if is_sub => page.title.as_str(),
                None => name,
            };
            w.ui.set_page_title(title.into());
            w.ui.set_crumb(name.into());
            w.ui.set_is_sub(is_sub);
            w.ui.global::<ui::SBus>().set_picker_busy(self.feed["look"]["pickerBusy"].as_bool().unwrap_or(false) || self.feed["devices"]["pickerBusy"].as_bool().unwrap_or(false));
            let spin = !self.cfg.b("appearance.reduceMotion");
            w.ui.set_spin(spin);
            // (the cookie turns 24 s a round: a step every SPIN_MS is smooth
            // enough at its size, where a per-frame tick redrew the window
            // 60 times a second the whole time it was open)
            if spin && material {
                if !self.spin_timer.running() {
                    let weak = w.ui.as_weak();
                    self.spin_timer.start(slint::TimerMode::Repeated, Duration::from_millis(SPIN_MS), move || {
                        if let Some(u) = weak.upgrade() {
                            u.set_spin_angle((u.get_spin_angle() + 360.0 * SPIN_MS as f32 / 24000.0) % 360.0);
                        }
                    });
                }
            } else {
                self.spin_timer.stop();
            }
            w.ui.set_radius(self.cfg.f("appearance.windowRadius").clamp(0.0, 40.0) as f32);
            if fresh {
                let (dx, dy) = arrival.unwrap_or_default();
                w.ui.invoke_page_changed(dx, dy, first && arrival.is_some());
            } else {
                if brought {
                    w.ui.invoke_unfold();
                }
                if went {
                    w.ui.invoke_fold_away();
                    let s = Self::sender(st);
                    self.went_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(model::WENT_MS), move || s(M::Folded));
                }
            }
        }
        self.sync_popover(st, model::popover_ui(&page));
        self.after(st, out);
        if reveal {
            // (once it's laid out: mark the row, it scrolls itself there)
            self.reveal_tries = 0;
            let s = Self::sender(st);
            self.reveal_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(80), move || s(M::Reveal));
        }
    }

    /// Pictures decode two at a time (a folder of wallpapers waits its turn)
    fn decode_next(&mut self, st: &State) {
        while self.running < 2 {
            let Some(job) = self.waiting.pop_front() else { return };
            self.running += 1;
            let tx = st.tx.clone();
            std::thread::spawn(move || {
                let m = match job {
                    Job::Picture(key, path, w, h) => M::Picture(key, crate::picture::decode(&path, w.max(1), h.max(1))),
                    Job::Icon(key, path, px, style) => M::Icon(key, crate::appicon::render(&path, px, &style, None)),
                };
                let _ = tx.send(crate::Msg::Part(NAME, Box::new(m)));
            });
        }
    }

    /// What a build or an action asked for besides its rows
    fn after(&mut self, st: &mut State, mut out: Out) {
        for job in std::mem::take(&mut out.pictures) {
            if self.decoding.insert(job.0.clone()) {
                self.waiting.push_back(Job::Picture(job.0, job.1, job.2, job.3));
            }
        }
        for (key, path, px, style) in std::mem::take(&mut out.icons) {
            if self.decoding.insert(key.clone()) {
                // (icons first: they're small, and a page shows many)
                self.waiting.push_front(Job::Icon(key, path, px, style));
            }
        }
        self.decode_next(st);
        if let Some((text, undo)) = out.toast.take() {
            self.show_toast(st, &text, undo);
        }
        if let Some((id, folder, title, start, filter)) = out.pick.take() {
            self.picking = action_for(&self.actions, &id).map(|f| (id.clone(), self.page.clone(), f));
            shell::ask("settings", json!(["pick", id, folder, title, start, filter]));
        }
        if out.close {
            self.close(st, true);
        }
        if let Some((page, target)) = out.go.take() {
            self.go(st, &page, &target, None);
        }
    }

    fn act(&mut self, st: &mut State, id: &str, arg: Arg, no: u64) {
        let Some((f, left)) = action_of(no, (self.built_since, self.build_no.get()), &self.built, &self.actions, &self.past, id) else { return };
        let left = left.is_some_and(|p| p != self.page);
        let typing = types(id, &arg, &self.typed);
        self.typed = if typing { id.to_string() } else { String::new() };
        self.touched = (!typing).then(std::time::Instant::now);
        self.run(st, f, arg);
        if left {
            // (a page already left: what it keeps while it shows, a typed
            // password too, goes again)
            self.local.retain(|k, _| !transient(k));
            self.rebuild(st);
        }
    }

    fn run(&mut self, st: &mut State, f: model::Action, arg: Arg) {
        let material = st.shell.look.material;
        let mut out = Out::default();
        let page_id = self.page.clone();
        {
            let mut cx = Ctx {
                shell: &st.shell,
                cfg: &mut self.cfg,
                feed: &self.feed,
                local: &mut self.local,
                page: &page_id,
                material,
                dark: st.shell.look.dark,
                out: &mut out,
                tx: st.tx.clone(),
                screens: st.outputs_now().into_iter().map(|o| o.1).collect(),
                pictures: &self.pictures,
            };
            f(&mut cx, &arg);
        }
        let go = out.go.is_some();
        self.after(st, out);
        if !go {
            self.rebuild(st);
        }
    }

    fn show_toast(&mut self, st: &State, text: &str, undo: Option<model::Action>) {
        let Some(w) = &self.win else { return };
        w.ui.set_toast_text(text.into());
        w.ui.set_toast_undo(undo.is_some());
        w.ui.set_toast_shown(true);
        let ms = if undo.is_some() { 8000 } else { 5000 };
        self.toast_undo = undo;
        let s = Self::sender(st);
        self.toast_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), move || s(M::ToastOver));
    }

    fn search(&mut self, st: &State, q: &str) {
        self.query = q.to_string();
        // (made at the first search, from the pages as they are now)
        if self.index.is_empty() && !q.trim().is_empty() {
            self.index = self.live_index(st);
            self.index_material = Some(st.shell.look.material);
        }
        self.results = index::search(&self.index, q);
        self.sync_chrome(st);
    }
}

impl Part for Settings {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        self.cfg = Cfg::new(tessera_core::saver::raw(&st.shell.cfg));
    }

    fn command(&mut self, st: &mut State, c: &ShellCommand) {
        let a = &c.args;
        let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
        match c.cmd.as_str() {
            "open" => self.open(st, c.screen.as_deref(), &s("page"), &s("target")),
            "close" => self.close(st, false),
            // the assistant's "Search Settings": open (if it isn't) with these words searched
            "search" => {
                if !self.open {
                    self.open(st, c.screen.as_deref(), "", "");
                }
                let q = s("query");
                if let Some(w) = &self.win {
                    w.ui.invoke_set_search(q.as_str().into());
                }
                self.search(st, &q);
            }
            "page" => {
                let (page, target) = resolve(&s("page"), &s("target"));
                if page != self.page || !target.is_empty() {
                    self.go(st, &page, &target, None);
                }
            }
            other => eprintln!("tessera-ui: settings: no command {other:?}"),
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // From the shell (stdin): what only it knows, a chosen file
        let msg = match msg.downcast::<Value>() {
            Ok(v) => {
                if let Some(f) = v.get("feed").and_then(Value::as_object) {
                    if !self.feed.is_object() {
                        self.feed = json!({});
                    }
                    // (merged by field: a group's feed comes from its host-system
                    // bridge and from the services that know a part of it,
                    // through `settings.feed`; a field sent again replaces itself)
                    for (k, x) in f {
                        match (self.feed.get_mut(k), x) {
                            (Some(Value::Object(old)), Value::Object(new)) => {
                                for (kk, vv) in new {
                                    old.insert(kk.clone(), vv.clone());
                                }
                            }
                            _ => self.feed[k] = x.clone(),
                        }
                    }
                    // Out of the way while you sign in to Google (the
                    // sign-in window and the browser would open behind it);
                    // back by itself when it's done, failed or cancelled
                    let aside = self.feed["accounts"]["signingIn"].as_bool().unwrap_or(false);
                    if let (true, Some(w)) = (self.open, &self.win) {
                        if aside && w.surface.mapped.get() {
                            w.surface.hide();
                        } else if !aside && !w.surface.mapped.get() {
                            w.surface.show(w.size.0, w.size.1);
                        }
                    }
                    self.rebuild(st);
                }
                if let Some(p) = v.get("picked") {
                    let (id, path) = (p["id"].as_str().unwrap_or(""), p["path"].as_str().unwrap_or(""));
                    // (only to the row that asked, and only while its page is
                    // still the one shown: else the answer is dropped)
                    if let Some((want, page, f)) = self.picking.take() {
                        if !path.is_empty() && want == id && page == self.page {
                            self.run(st, f, Arg { i: 1, f: 0.0, s: path.to_string(), id: id.to_string() });
                        }
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Act(id, arg, no) => {
                // (a list says the pointer is over it: kept for its order, no build)
                if let Some(list) = id.strip_prefix("hover:") {
                    self.local.insert(format!("{list}.hover"), Value::Bool(arg.i == 1));
                    if arg.i == 0 {
                        self.rebuild(st);
                    }
                    return;
                }
                if let Some(page) = id.strip_prefix("search:") {
                    // a search result: its page, and the row on it (not for a section)
                    let target = if arg.i == 1 { String::new() } else { arg.s.clone() };
                    let page = page.to_string();
                    self.go(st, &page, &target, None);
                    return;
                }
                if let Some(to) = id.strip_prefix("go:") {
                    let (page, target) = to.split_once('\t').unwrap_or((to, ""));
                    let (page, target) = (page.to_string(), target.to_string());
                    self.go(st, &page, &target, None);
                    return;
                }
                self.act(st, &id, arg, no);
            }
            M::Go(p) => self.go(st, &p, "", None),
            M::Query(q) => self.search(st, &q),
            M::QueryCommit => {
                if let Some(e) = self.results.first().cloned() {
                    let target = if e.section { String::new() } else { e.text.clone() };
                    self.go(st, &e.page, &target, None);
                }
            }
            M::Back => self.step(st, false),
            M::Forward => self.step(st, true),
            M::Crumb => {
                let sec = map::section_id_of(&self.page).to_string();
                self.go(st, &sec, "", None);
            }
            M::Menu(id, x, y, w, h) => {
                // (its control again while it's open: closes it, as Choice.qml)
                let just = self.menu_dismissed.take().is_some_and(|(d, t)| d == id && t.elapsed() < Duration::from_millis(REOPEN_GUARD_MS));
                let again = just || (self.menu.is_some() && self.menu_id == id);
                self.close_menu(st);
                if !again {
                    self.open_menu(st, id, (x, y, w, h));
                }
            }
            M::MenuPick(i) => {
                let id = self.menu_id.clone();
                let f = self.menu_action.take();
                self.close_menu(st);
                if let Some(f) = f {
                    self.touched = Some(std::time::Instant::now());
                    self.run(st, f, Arg { i, f: 0.0, s: String::new(), id });
                }
            }
            M::MenuDismiss => self.close_menu(st),
            M::PopupGone => self.drop_leaving(st),
            M::FocusCheck => {
                let k = st.keyboard_surface();
                if !k.is_some_and(|k| self.owns(&k)) {
                    self.close_menu(st);
                    if self.popover.is_some() {
                        self.close_popover(st);
                        self.rebuild(st);
                    }
                }
            }
            M::Anchor(x, y, w, h) => self.anchor = (x, y, w, h),
            M::MenuKey(k) => {
                if let Some(m) = &self.menu {
                    m.ui.invoke_key(k.into());
                }
            }
            M::PopoverDismiss => {
                self.close_popover(st);
                self.rebuild(st);
            }
            M::Undo => {
                self.toast_timer.stop();
                if let Some(w) = &self.win {
                    w.ui.set_toast_shown(false);
                }
                if let Some(f) = self.toast_undo.take() {
                    self.touched = Some(std::time::Instant::now());
                    self.run(st, f, Arg::default());
                }
            }
            M::ToastOver => {
                self.toast_undo = None;
                if let Some(w) = &self.win {
                    w.ui.set_toast_shown(false);
                }
            }
            M::Close => self.close(st, true),
            M::Drag(..) => {} // (the compositor moves the window)
            M::KeyNav(d) => {
                let cur = map::section_id_of(&self.page);
                let i = map::SECTIONS.iter().position(|s| s.id == cur).unwrap_or(0) as i32;
                // (Up and Down step; Home and End go to the first and last)
                let last = map::SECTIONS.len() as i32 - 1;
                let j = match d {
                    -2 => 0,
                    2 => last,
                    d => (i + d).clamp(0, last),
                } as usize;
                if j as i32 != i {
                    let id = map::SECTIONS[j].id;
                    self.go(st, id, "", None);
                }
            }
            M::Local(k, v) => {
                self.local.remove(&format!("{k}.busy"));
                self.local.insert(k, v);
                self.rebuild(st);
            }
            M::Reveal => {
                if self.target.is_empty() {
                    return;
                }
                self.flashing = self.target.clone();
                self.rebuild(st);
                self.target.clear();
                let s = Self::sender(st);
                self.flash_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(1050), move || s(M::Unflash));
                // (again every 300 ms for 3 s: on a busy machine the window
                // is laid out after the first look, and it stayed at the top)
                self.reveal_tries = 0;
                let s2 = Self::sender(st);
                self.reveal_timer.start(slint::TimerMode::Repeated, Duration::from_millis(300), move || s2(M::RevealAgain));
                if let Some(w) = &self.win {
                    w.ui.global::<ui::SBus>().set_reveal_hold(true);
                    let weak = w.ui.as_weak();
                    self.hold_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(8000), move || {
                        if let Some(u) = weak.upgrade() {
                            u.global::<ui::SBus>().set_reveal_hold(false);
                        }
                    });
                }
            }
            M::DataChanged => {
                if self.open {
                    self.rebuild(st);
                }
            }
            M::RevealAgain => {
                self.reveal_tries += 1;
                if self.reveal_tries >= 10 {
                    self.reveal_timer.stop();
                }
                if let Some(w) = &self.win {
                    let bus = w.ui.global::<ui::SBus>();
                    if bus.get_reveal_hold() {
                        bus.set_reveal_again(bus.get_reveal_again() + 1);
                    } else {
                        self.reveal_timer.stop();
                    }
                }
            }
            M::Folded => self.rebuild(st),
            M::Unflash => {
                self.flashing.clear();
                self.rebuild(st);
            }
            M::Icon(key, px) => {
                self.decoding.remove(&key);
                self.running = self.running.saturating_sub(1);
                model::keep_icon(&mut self.pictures, key, px.map(slint::Image::from_rgba8));
                self.decode_next(st);
                // (one build for a batch of icons: the next one when the
                // queue is empty, or now and then while it drains)
                if self.running == 0 || self.waiting.len() % 8 == 0 {
                    self.rebuild(st);
                }
            }
            M::Picture(key, px) => {
                self.decoding.remove(&key);
                self.running = self.running.saturating_sub(1);
                self.pictures.insert(key, px.map(slint::Image::from_rgb8));
                self.decode_next(st);
                if self.running == 0 || self.waiting.len() % 4 == 0 {
                    self.rebuild(st);
                }
            }
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            self.close(st, true);
            self.drop_window(st);
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        self.cfg.reload(tessera_core::saver::raw(&st.shell.cfg));
        if look {
            // (another look: the window's size changes; made anew)
            let was = self.open;
            let out = self.win.as_ref().map(|w| w.output.clone());
            if let Some(w) = &self.win {
                st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            }
            if self.win.as_ref().is_some_and(|w| w.size != Self::fitted(st, out.as_deref().unwrap_or(""))) {
                self.open = false;
                self.drop_window(st);
                if was {
                    let page = self.page.clone();
                    self.open(st, out.as_deref(), &page, "");
                }
                return;
            }
            if self.index_material != Some(st.shell.look.material) && self.open {
                self.read_index(st);
            }
        }
        self.rebuild(st);
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
        }
    }

    fn data(&mut self, st: &mut State, _what: TypeId) {
        if self.open && !self.data_timer.running() {
            let s = Self::sender(st);
            self.data_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(DATA_MS), move || s(M::DataChanged));
        }
    }

    fn pointer_pressed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.menu.is_none() && self.popover.is_none() {
            return;
        }
        let is = |o: Option<&Rc<Surface>>| o.is_some_and(|x| Rc::ptr_eq(x, s));
        let at = if is(self.menu.as_ref().map(|m| &m.surface)) {
            Pressed::Menu
        } else if is(self.popover.as_ref().map(|p| &p.surface)) {
            Pressed::Popover
        } else if is(self.win.as_ref().map(|w| &w.surface)) {
            Pressed::Window
        } else {
            Pressed::Elsewhere
        };
        let (menu, popover) = closes_on_press(at);
        if menu && self.menu.is_some() {
            // (the press may be on the menu's own control: its click mustn't open it again)
            self.menu_dismissed = Some((self.menu_id.clone(), std::time::Instant::now()));
            self.close_menu(st);
        }
        if popover && self.popover.is_some() {
            self.popover_dismissed = Some(std::time::Instant::now());
            self.close_popover(st);
            self.rebuild(st);
        }
    }

    fn keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        // (another window took the keyboard: the menu and popover go, as the
        // QML's popups do when their window loses focus; checked a moment
        // later, as the keyboard may only be moving to the menu itself)
        if (self.menu.is_some() || self.popover.is_some()) && self.owns(s) {
            let to = Self::sender(st);
            self.focus_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(FOCUS_CHECK_MS), move || to(M::FocusCheck));
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        // (the popover: a click elsewhere, or its window went)
        if self.popover.as_ref().is_some_and(|m| Rc::ptr_eq(&m.surface, s)) {
            self.popover_dismissed = Some(std::time::Instant::now());
            self.close_popover(st);
            // (the compositor has taken it off the screen already)
            self.drop_leaving(st);
            self.rebuild(st);
            return;
        }
        // (the menu: a click elsewhere, or its window went)
        if self.menu.as_ref().is_some_and(|m| Rc::ptr_eq(&m.surface, s)) {
            self.menu_dismissed = Some((self.menu_id.clone(), std::time::Instant::now()));
            self.close_menu(st);
            self.drop_leaving(st);
            return;
        }
        // (one on its way back already)
        if self.leaving.iter().any(|l| matches!(l, Leaving::Menu(MenuWin { surface, .. }) | Leaving::Popover(PopWin { surface, .. }) if Rc::ptr_eq(surface, s))) {
            self.drop_leaving(st);
            return;
        }
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.close(st, true);
            self.drop_window(st);
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    fn stats(&self) {
        if let Some(w) = &self.win {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report("settings"));
        }
    }
}

/// A control's action by its id ("a17@about": its place in the last build,
/// and its page)
fn action_for(actions: &[model::Action], id: &str) -> Option<model::Action> {
    let id = id.split_once('@').map_or(id, |(place, _)| place);
    actions.get(id.strip_prefix('a')?.parse::<usize>().ok()?).cloned()
}

/// The action control `id` had in build `no` of the page (`since`, `now`: the
/// shown page's first build and its latest), and its page when that build
/// isn't the latest. A build too old to be kept: the latest's if the page is
/// the same (a slider dragged faster than the page is built), else None.
/// `built`: the page shown. A control of another page that speaks only now
/// (a field losing the keyboard as this page came in, 30 Dec: the note to the
/// assistant pressed "Open CUPS"): its own page's latest build, never this one's
fn action_of<'a>(no: u64, (since, now): (u64, u64), built: &str, actions: &[model::Action], past: &'a std::collections::VecDeque<Past>, id: &str) -> Option<(model::Action, Option<&'a str>)> {
    if let Some((_, on)) = id.split_once('@').filter(|(_, on)| *on != built) {
        let own = past.iter().find(|p| p.0 == no && p.1 == on).or_else(|| past.iter().find(|p| p.1 == on));
        return own.and_then(|(_, page, then)| action_for(then, id).map(|f| (f, Some(page.as_str()))));
    }
    if no == now {
        return action_for(actions, id).map(|f| (f, None));
    }
    match past.iter().find(|p| p.0 == no) {
        Some((_, page, then)) => action_for(then, id).map(|f| (f, Some(page.as_str()))),
        None if no >= since => action_for(actions, id).map(|f| (f, None)),
        None => None,
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    #[test]
    fn a_menu_keeps_the_action_it_opened_with() {
        // (audit #14: the page rebuilt while a row's menu was open, a row
        // above it gone, and "Forget" ran the neighbour's)
        let hit = Rc::new(std::cell::RefCell::new(String::new()));
        let row = |name: &'static str| -> model::Action {
            let hit = hit.clone();
            Rc::new(move |_: &mut model::Ctx, _: &model::Arg| *hit.borrow_mut() = name.into())
        };
        let before = vec![row("Cafe"), row("Home")];
        let kept = action_for(&before, "a1").unwrap();
        let after = [row("Home")]; // ("Cafe" dropped out of the scan)
        assert!(Rc::ptr_eq(&kept, &before[1]));
        assert!(!Rc::ptr_eq(&kept, &after[0]));
        assert!(action_for(&after, "a1").is_none());
        assert!(action_for(&before, "x1").is_none() && action_for(&before, "a").is_none());
    }

    #[test]
    fn a_field_left_for_another_page_runs_its_own_action() {
        // (24 Dec: Digest's "At" said its text after Notifications was shown,
        // and the sound style there took it)
        let row = || -> model::Action { Rc::new(|_: &mut model::Ctx, _: &model::Arg| {}) };
        let (at, style) = (row(), row());
        let shown = vec![style.clone()];
        let past = std::collections::VecDeque::from([(6u64, "notifications/digest".to_string(), vec![at.clone()])]);
        let (f, page) = action_of(6, (7, 7), "notifications", &shown, &past, "a0").unwrap();
        assert!(Rc::ptr_eq(&f, &at) && page == Some("notifications/digest"));
        let (f, page) = action_of(7, (7, 7), "notifications", &shown, &past, "a0").unwrap();
        assert!(Rc::ptr_eq(&f, &style) && page.is_none());
        assert!(action_of(5, (7, 7), "notifications", &shown, &past, "a0").is_none());
        // (the same page all along: the latest build's)
        assert!(Rc::ptr_eq(&action_of(5, (3, 7), "notifications", &shown, &past, "a0").unwrap().0, &style));
    }

    #[test]
    fn a_field_that_speaks_after_the_next_page_is_shown_runs_its_own_action() {
        // (30 Dec: Settings opened at Printers while the note to the assistant
        // was typed in; its text came as the new build's, and pressed a button)
        let row = || -> model::Action { Rc::new(|_: &mut model::Ctx, _: &model::Arg| {}) };
        let (note, older, cups) = (row(), row(), row());
        let shown = vec![cups.clone()];
        let past = std::collections::VecDeque::from([(6u64, "ai/sidebar".to_string(), vec![note.clone()]), (5, "ai/sidebar".to_string(), vec![older])]);
        let (f, page) = action_of(7, (7, 7), "printers", &shown, &past, "a0@ai/sidebar").unwrap();
        assert!(Rc::ptr_eq(&f, &note) && page == Some("ai/sidebar"));
        assert!(Rc::ptr_eq(&action_of(7, (7, 7), "printers", &shown, &past, "a0@printers").unwrap().0, &cups));
        // (a page whose builds are gone: nothing, never this page's)
        assert!(action_of(7, (7, 7), "printers", &shown, &past, "a0@wifi").is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_page_state_is_transient() {
        for k in ["kb.view", "kb.text", "dock.filter", "bio.confirming", "fp.sheet", "ie.keyboard.path", "pk.retried", "displays.selected", "acct.icloud.pw", "ai.cred", "ai.klipy", "more:x", "wifi.typed"] {
            assert!(transient(k), "{k}");
        }
        assert!(!transient("about.bk.file"));
    }

    #[test]
    fn a_page_comes_from_where_you_go() {
        // (down and up the sidebar)
        assert_eq!(travel("appearance", "sound", None), (0, 1));
        assert_eq!(travel("sound", "appearance", None), (0, -1));
        // (into a subpage and out by the crumb)
        assert_eq!(travel("appearance", "appearance/glass", None), (1, 0));
        assert_eq!(travel("appearance/glass", "appearance", None), (-1, 0));
        assert_eq!(travel("security", "biometrics", None), (1, 0));
        // (a link to another section's subpage goes deeper)
        assert_eq!(travel("lock", "appearance/glass", None), (1, 0));
        // (the toolbar's arrows, whatever the pages)
        assert_eq!(travel("sound", "appearance", Some(false)), (-1, 0));
        assert_eq!(travel("sound", "appearance", Some(true)), (1, 0));
        // (the window opening, the same page: nothing moves)
        assert_eq!(travel("", "sound", None), (0, 0));
        assert_eq!(travel("sound", "sound", None), (0, 0));
        // (a search hit: the page is there at once, scrolled to the row)
        assert_eq!(arrival("sound", "appearance", "Accent", None), None);
        assert_eq!(arrival("sound", "appearance", "", None), Some((0, -1)));
    }

    #[test]
    fn typing_brings_no_motion() {
        let say = |i: i32, s: &str| Arg { i, f: 0.0, s: s.into(), id: "3".into() };
        assert!(types("3", &say(0, "f"), ""));
        // (the last letter deleted)
        assert!(types("3", &say(0, ""), "3"));
        // (a switch, More options, Return in a field)
        assert!(!types("4", &say(1, ""), "3"));
        assert!(!types("4", &say(0, ""), "3"));
        assert!(!types("4", &say(0, "toggle"), "") && !types("4", &say(0, "toggle"), "4"));
        assert!(!types("3", &say(1, "fire"), "3"));
    }

    #[test]
    fn a_menu_grows_out_of_its_control() {
        assert_eq!(grow_x(&MenuKind::Pointer, 1.0, 220.0), 0.0);
        assert_eq!(grow_x(&MenuKind::Menu, 40.0, 220.0), 200.0);
        // (a list narrower than its control: left edges line up)
        assert_eq!(grow_x(&MenuKind::Dropdown, 300.0, 280.0), 150.0);
        // its box, never wider or taller than the popup (it's cut to it)
        assert_eq!(grow_box(&MenuKind::Menu, 40.0, 28.0, 220.0, 160.0), [180.0, 40.0, 28.0]);
        assert_eq!(grow_box(&MenuKind::Dropdown, 300.0, 28.0, 280.0, 20.0), [0.0, 280.0, 20.0]);
        assert_eq!(grow_box(&MenuKind::Pointer, 1.0, 0.0, 220.0, 160.0), [0.0; 3]);
    }

    #[test]
    fn a_press_outside_closes_menus_and_popovers() {
        // (its own menu: stays; the popover: a menu over the window goes, the popover stays)
        assert_eq!(closes_on_press(Pressed::Menu), (false, false));
        assert_eq!(closes_on_press(Pressed::Popover), (true, false));
        // (elsewhere in Settings, which Hyprland's grab counts as inside, or on the bar, dock, desktop)
        assert_eq!(closes_on_press(Pressed::Window), (true, true));
        assert_eq!(closes_on_press(Pressed::Elsewhere), (true, true));
        // (a click is down and up well within the guard; the keyboard's move to the menu within the check)
        assert!(REOPEN_GUARD_MS >= 300 && FOCUS_CHECK_MS >= 100 && FOCUS_CHECK_MS < 500);
    }

    #[test]
    fn older_ids_go_where_they_live() {
        assert_eq!(resolve("dock", ""), ("menubar".into(), "Dock".into()));
        assert_eq!(resolve("trackpad/gestures", ""), ("mouse/gestures".into(), "".into()));
        assert_eq!(resolve("dock", "Size"), ("menubar".into(), "Size".into()));
        assert_eq!(resolve("", ""), ("appearance".into(), "".into()));
        // (About → System health is part of the one Health page)
        assert_eq!(resolve("about/health", ""), ("health".into(), "".into()));
        // (28 Nov: AI & Sidebar's pages; the deep links the shell sends)
        assert_eq!(resolve("assistant", ""), ("ai/assistant".into(), "".into()));
        assert_eq!(resolve("assistant", "Steps per request"), ("ai/assistant".into(), "Steps per request".into()));
        assert_eq!(resolve("sidebar", ""), ("ai/sidebar".into(), "".into()));
        assert_eq!(resolve("ai", "GIFs"), ("ai/sidebar".into(), "GIFs".into()));
        assert_eq!(resolve("ai", "Your models"), ("ai/models".into(), "Your models".into()));
        assert_eq!(resolve("ai", "Live Translate"), ("ai/writing".into(), "Live Translate".into()));
        assert_eq!(resolve("ai", ""), ("ai".into(), "".into()));
        assert_eq!(resolve("appearance", "Search the web"), ("ai/circle".into(), "Search the web".into()));
        assert_eq!(resolve("appearance", "Edge light"), ("appearance".into(), "Edge light".into()));
        assert_eq!(resolve("notifications/digest", "Private apps"), ("ai/privacy".into(), "Private apps".into()));
        assert_eq!(resolve("shortcuts", "Dictation"), ("shortcuts".into(), "Dictation".into()));
        assert_eq!(resolve("screentime", ""), ("screentime".into(), "".into()));
        assert_eq!(resolve("automations", ""), ("automations".into(), "".into()));
    }

    #[test]
    fn history_like_a_browser() {
        let (mut b, mut f) = (Vec::new(), vec!["x".to_string()]);
        visit(&mut b, &mut f, "appearance", "dock");
        assert_eq!((b.clone(), f.len()), (vec!["appearance".to_string()], 0));
        visit(&mut b, &mut f, "dock", "dock");
        assert_eq!(b.len(), 1);
        for i in 0..60 {
            visit(&mut b, &mut f, &format!("p{i}"), "z");
        }
        assert_eq!(b.len(), 50);
    }

    #[test]
    fn a_dropdowns_list_is_as_big_as_dropdown_makes_it() {
        // (36/28 px rows, at least the control and 200 wide, 280 tall at most)
        assert_eq!(menu_box(&MenuKind::Dropdown, true, 5, 3, 0, 260.0), (260, 116));
        assert_eq!(menu_box(&MenuKind::Dropdown, false, 5, 3, 0, 100.0), (200, 94));
        assert_eq!(menu_box(&MenuKind::Dropdown, true, 5, 30, 0, 100.0).1, 280);
        // (a long option widens the list, to 480 at most)
        assert_eq!(menu_box(&MenuKind::Dropdown, false, 40, 3, 0, 100.0).0, 350);
        assert_eq!(menu_box(&MenuKind::Dropdown, true, 60, 3, 0, 100.0).0, 480);
        assert_eq!(menu_box(&MenuKind::Dropdown, true, 60, 3, 0, 600.0).0, 600);
        // (a pointer menu: ContextMenu.qml's 28 px rows and 11 px separators, both looks)
        assert_eq!(menu_box(&MenuKind::Pointer, false, 5, 3, 1, 1.0).1, 105);
        assert_eq!(menu_box(&MenuKind::Pointer, true, 5, 3, 1, 1.0).1, 105);
        // (ActionMenu's separators: 9 px each)
        assert_eq!(menu_box(&MenuKind::Menu, false, 5, 3, 1, 1.0).1, 115);
    }

    #[test]
    fn a_menu_is_as_big_as_actionmenu_makes_it() {
        assert_eq!(menu_size(true, 5, 3), (240, 142));
        assert_eq!(menu_size(false, 5, 3), (220, 106));
        // (long lists scroll inside: 360 / 320 at most)
        assert_eq!(menu_size(true, 5, 30).1, 360);
        assert_eq!(menu_size(false, 5, 30).1, 320);
        assert!(menu_size(true, 40, 2).0 > 240);
    }

    #[test]
    fn the_window_sits_centred_and_stays_on_screen() {
        assert_eq!(window_size(false), (860, 620));
        assert_eq!(window_size(true), (1040, 700));
        // (a 1280×720 laptop at 1.5, a portrait 1080×1920 at 1.5: smaller, on screen)
        use tessera_core::surfaces::kit::fit_window;
        assert_eq!(fit_window((1040, 700), (1280.0, 720.0)), (1040, 624));
        assert_eq!(fit_window((860, 620), (720.0, 1280.0)), (672, 620));
        assert_eq!(fit_window((860, 620), (1920.0, 1080.0)), (860, 620));
        assert_eq!(place(1920.0, 1080.0, 860.0, 620.0, None), (530.0, 230.0));
        assert_eq!(place(1920.0, 1080.0, 860.0, 620.0, Some((-50.0, 2000.0))), (0.0, 460.0));
    }
}
