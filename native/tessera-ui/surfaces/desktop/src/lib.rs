//! The desktop (rust.surfaces: desktop): the widgets on their grid, the
//! files on the desktop, and the right-click menus, on the first screen, on
//! the bottom layer above the wallpaper (the wallpaper itself is the
//! `background` surface's, or the QML shell's). Compare shell/modules/desktop/:
//! DesktopWidgets.qml, WidgetFrame.qml, WidgetDefs.qml, each *Widget.qml,
//! AnalogClock.qml, GaugeRing.qml, DesktopIcons.qml, and Material's
//! overrides inside them (Theme.material: tonal cards per kind, the cookie
//! clock, the weather circle, state layers).
//!
//! What the QML shell still owns reaches it through DesktopFeed.qml (feed.rs:
//! weather, events, to-dos, Screen Time, the player, Bluetooth batteries,
//! Spotlight's actions, the notes' text, Edit Widgets); what only the shell
//! does it asks for (`shell::ask("desktop", [what, …])`: ticking a to-do,
//! the media keys, a shortcut, saving a note, opening Notification Center,
//! Today, Widget Options, the wallpaper picker, Quick Preview, Share).
//! Clock, world clock, System (/proc), Photos, Battery History, Stocks and
//! the Desktop folder are read here.
//!
//! Not here yet, and why:
//! - Edit Widgets' gallery (gallery.rs, here since its previews are these
//!   widgets) and Widget Options (options.rs, its own part `widgetOptions`)
//!   draw only standalone; with the QML shell running they stay its windows,
//!   and the QML gallery's picks reach this surface as
//!   `{"to":"desktop","add":…}` lines.
//! - The large Calendar is Notification Center's calendar in QML (Month /
//!   Week / To-do, editing); here it's the medium layout at the large size.
//! - Glass widgets sit on the glass plugin's glass (shapes sent per widget);
//!   while a widget springs back after a drag, its glass is already at the
//!   new cell. Without the plugin they're a tint.
//! - Slint can't clip a picture to a Material shape: Now Playing's cover is
//!   round while playing (the QML's cookie), a small photo round (clover).
//! - Material's icons are Material Symbols (SymIcon, as the bar) but
//!   outlined: Slint can't set the font's FILL axis the QML fills them with.
//! - An open stack's panel is a see-through tint, not glass refracting the
//!   wallpaper: over a widget, that widget shows through (QML's doesn't).
//! - No lock/unlock zoom (LockFx), no GPU graph in System, no drag of files
//!   into or out of the desktop (no drag and drop between apps here).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod clip;
pub mod feed;
pub mod files;
mod gallery;
mod options;
pub use options::WidgetOptions;
pub mod glyphs;
pub mod grid;
pub mod sysstat;
pub mod view;

use tessera_core::appicon::{self, Style};
use tessera_core::services::icons::Icons;
use tessera_core::shell::{self, Part};
use tessera_core::theme;
use tessera_core::rows::Rows;
use tessera_core::wayland::{Spec, State, Surface};
use feed::Feed;
use grid::{Grid, IconItem, W};
use serde_json::{json, Value};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

pub const NS: &str = "tessera:desktop";
pub const MENU_NS: &str = "tessera:desktopmenu";
const NAME: &str = "desktop";

type Pixels = slint::SharedPixelBuffer<slint::Rgba8Pixel>;

enum M {
    Act(i32, String, String),
    Drag(i32, f32, f32, bool),
    Menu(i32, f32, f32),
    Bare,
    Icon(i32, String, f32, f32),
    StackFile(i32),
    StackFileMenu(i32, f32, f32),
    /// an open stack's "+N more": the Desktop folder in the file manager
    StackMore,
    Tick,
    Slow,
    SaveNote,
    Image(String, Option<Pixels>),
    /// File icons and thumbnails that arrived in the last moment: the icon
    /// list made afresh once for all of them (see M::Image)
    IconsArrived,
    Zones(Vec<(String, view::ZoneTime)>),
    Quotes(Vec<view::Quote>, bool),
    Battery(Vec<(i64, f64, bool)>),
    Folder(Vec<grid::Entry>),
    MenuChosen(i32),
    MenuDismissed,
    MenuClosed,
    // Edit Widgets' gallery (gallery.rs)
    GalPick(i32),
    GalAdd(i32),
    GalDone,
    GalClosed,
    /// a web clip's renderer (clip.rs): its id, which start, what it said
    Clip(String, u64, clip::Event),
}

#[derive(Clone, Debug)]
enum Act {
    Resize(usize, &'static str),
    StackKind(String, String),
    SmartRotate,
    Button(String, String),
    TodayOptions,
    /// what the options are of, and which widget asked (its place in `placed`)
    WidgetOptions(String, usize),
    EditWidgets,
    Remove(usize),
    Wallpaper,
    UseStacks(bool),
    ShowFiles,
    Settings,
    Open(String),
    QuickLook(String),
    Share(Vec<String>),
    Reveal(String),
    CopyPath(String),
    Trash(String),
    OpenStack(String),
    /// a web clip: render it again now (its id)
    ClipRefresh(String),
    /// a web clip: its page in the quick-look browser
    ClipOpen(String),
}

struct Row {
    text: String,
    enabled: bool,
    danger: bool,
    /// can be on or off, and which (a tick before the words)
    tick: Option<bool>,
    act: Option<Act>,
}

fn row(text: impl Into<String>, act: Act) -> Row {
    Row { text: text.into(), enabled: true, danger: false, tick: None, act: Some(act) }
}
fn sep() -> Row {
    Row { text: String::new(), enabled: false, danger: false, tick: None, act: None }
}
fn check(on: bool, text: impl Into<String>, act: Act) -> Row {
    Row { tick: Some(on), ..row(text, act) }
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Desktop,
    widgets: Rows<ui::DeskWidget>,
    icons: Rows<ui::DeskIcon>,
    stack_files: Rows<ui::DeskFile>,
    a11y: Option<crate::a11y::A11y>,
    keys: Vec<String>,
    glass_sent: String,
    kbd: Option<bool>,
}

struct MenuWin {
    surface: Rc<Surface>,
    ui: ui::DeskMenu,
    a11y: Option<crate::a11y::A11y>,
    open: bool,
    rows: Vec<Row>,
    ui_rows: Rows<ui::DeskMenuRow>,
    glass_sent: String,
}

/// One widget's own lists, kept while the widget is (by its key): a refresh
/// changes their rows in place, so the widget's row only changes when its own
/// words or figures do, and nothing in it is made again (a fresh model in the
/// row would compare unequal every time and rebuild what it lists)
#[derive(Default)]
struct Lists {
    lines: Rows<ui::DLine>,
    lines2: Rows<ui::DLine>,
    gauges: Rows<ui::DGauge>,
    days: Rows<ui::DDay>,
    hours: Rows<ui::DHour>,
    clocks: Rows<ui::DClock>,
    stats: Rows<ui::DStat>,
    stocks: Rows<ui::DStock>,
    buttons: Rows<ui::DButton>,
    bars: Rows<ui::DBar>,
    apps: Rows<ui::DApp>,
    runs: Rows<ui::DRun>,
    chars: Rows<SharedString>,
}

#[derive(Default)]
struct Photo {
    list: Vec<String>,
    a: String,
    b: String,
    front_a: bool,
    /// the folder the list is of, and when it was read: another folder
    /// (Widget Options) or a quarter of an hour reads it again, so new
    /// pictures come and deleted ones go (audit #46)
    folder: String,
    listed_at: i64,
    /// pictures of it that wouldn't decode (too large, broken)
    bad: HashSet<String>,
}

/// How long a tick made here is kept over lists that don't have it yet
const HOLD_TICK_MS: i64 = 10_000;

/// The reminders ticked here (by key: ticked or not, and when) over a list
/// from the shell: one sent before it heard of the tick put the reminder
/// back for a moment
fn hold_ticks(held: &mut HashMap<String, (bool, i64)>, todos: &mut [feed::Todo], now: i64) {
    held.retain(|_, (_, at)| now - *at < HOLD_TICK_MS);
    for t in todos {
        match held.get(&t.key) {
            Some((done, _)) if *done == t.done => {
                held.remove(&t.key);
            }
            Some((done, _)) => t.done = *done,
            None => {}
        }
    }
}

/// Which photo shows (true: a): the one whose turn it is once its picture is
/// there; until then the other stays (it faded to nothing, and the new one
/// popped in when it was decoded)
fn photo_front(front_a: bool, a_there: bool, b_there: bool) -> bool {
    match (front_a, a_there, b_there) {
        (true, false, true) => false,
        (false, true, false) => true,
        _ => front_a,
    }
}

impl Photo {
    /// The photo whose turn it is
    fn front(&self) -> &str {
        if self.front_a { &self.a } else { &self.b }
    }

    /// `next`'s turn. `there`: the front one's picture is decoded; while it
    /// isn't the other one is still on screen, and the front gives way
    fn turn(&mut self, next: String, there: bool) {
        if there {
            self.front_a = !self.front_a;
        }
        if self.front_a {
            self.a = next;
        } else {
            self.b = next;
        }
    }

    /// The folder read (again). None: its drive hasn't answered, so the
    /// pictures known stay
    fn relist(&mut self, list: Option<Vec<String>>, folder: &str, now: i64, key: &str) {
        let moved = self.folder != folder;
        if moved {
            self.bad.clear();
        }
        match list {
            Some(l) => self.list = l,
            None if moved => self.list.clear(),
            None => {}
        }
        self.list.retain(|x| !self.bad.contains(x));
        self.folder = folder.to_string();
        self.listed_at = now;
        // (another folder, or the shown picture gone: start again from this list)
        if moved || !self.list.iter().any(|x| x == self.front()) {
            self.a.clear();
            self.b.clear();
        }
        if !self.list.is_empty() && self.front().is_empty() {
            self.a = self.list[pick(key, self.list.len())].clone();
            self.front_a = true;
        }
    }

    /// A picture wouldn't decode: another takes its place. True if it was
    /// one of the two shown
    fn failed(&mut self, path: &str, key: &str) -> bool {
        if self.a != path && self.b != path {
            return false;
        }
        self.bad.insert(path.to_string());
        self.list.retain(|p| p != path);
        let next = self.list.get(pick(key, self.list.len())).cloned().unwrap_or_default();
        for slot in [&mut self.a, &mut self.b] {
            if slot.as_str() == path {
                *slot = next.clone();
            }
        }
        true
    }
}

#[derive(Default)]
pub struct Desktop {
    win: Option<Win>,
    /// the wallpaper showing now, measured for the icons' names over it
    wall_ink: tessera_core::services::wallpaper::Follow,
    menu: Option<MenuWin>,
    feed: Feed,
    list: Vec<W>,
    unknown: Vec<String>,
    placed: Vec<W>,
    grid: Option<Grid>,
    // files on the desktop
    entries: Vec<grid::Entry>,
    items: Vec<IconItem>,
    spots: HashMap<String, (i32, i32)>,
    selected: String,
    open_stack: String,
    /// the one opened last (it goes back into its icon after `open_stack` is cleared)
    stack_was: String,
    // per widget (by key)
    cal_day: HashMap<String, (i64, i64, i64)>,
    stack_at: HashMap<String, usize>,
    stack_dir: HashMap<String, i32>,
    manual_at: i64,
    photos: HashMap<String, Photo>,
    lists: HashMap<String, Lists>,
    fans: HashMap<String, Rows<slint::Image>>,
    /// notes typed in and not sent yet, by note id (one slot for all lost
    /// note A's last edit when note B was typed in within the 500 ms)
    note_pending: std::collections::BTreeMap<String, String>,
    /// reminders ticked here that the shell's list may not have yet (hold_ticks)
    ticked: HashMap<String, (bool, i64)>,
    note_timer: slint::Timer,
    // data read here
    images: HashMap<String, slint::Image>,
    pending: HashSet<String>,
    /// which decode lane the next picture goes to
    lane: usize,
    /// Pictures that wouldn't decode, and when (not tried again on every
    /// update: once a second with the System widget. Tried again after
    /// RETRY_FAILED_MS, or when the Desktop folder changes)
    failed: HashMap<String, i64>,
    /// When each image key was last asked for: the cache drops those not
    /// asked for in KEEP_IMAGE_MS (a rotating Photos widget's old photos,
    /// thumbnails of files gone; a stack's other kinds come back in time)
    used: HashMap<String, i64>,
    /// One icon-list rebuild for a burst of arriving file icons
    icons_timer: slint::Timer,
    // a file kind's icon as last drawn (by its theme name and size): shown
    // while a new drawing of it (another file, another theme) is on its way
    last_icon: HashMap<String, slint::Image>,
    zones: HashMap<String, view::ZoneTime>,
    quotes: HashMap<String, view::Quote>,
    stocks_failed: bool,
    stocks_for: Vec<String>,
    battery: Vec<(i64, f64, bool)>,
    sampler: sysstat::Sampler,
    stats: Vec<sysstat::Stat>,
    tick: slint::Timer,
    slow_timer: slint::Timer,
    minute: i64,
    ghost: Option<(i32, i32, String)>,
    live: Option<(usize, f32, f32)>,
    menu_timer: slint::Timer,
    roles: HashMap<String, Color>,
    /// Edit Widgets' gallery (standalone only), and the kind it shows
    gal: Option<gallery::Gal>,
    gal_picked: usize,
    /// web clips' renderers and their pictures (clip.rs)
    clips: clip::Clips,
}

/// How long a picture that wouldn't decode is left before it's tried again
const RETRY_FAILED_MS: i64 = 60_000;

/// Whether a picture may be decoded (again): never failed, or failed long enough ago
fn retry_ok(failed_at: Option<i64>, now: i64) -> bool {
    failed_at.is_none_or(|t| now - t >= RETRY_FAILED_MS)
}

/// How long a decoded picture nothing asks for is kept
const KEEP_IMAGE_MS: i64 = 10 * 60_000;

/// The decoded pictures kept: those asked for in the last KEEP_IMAGE_MS
fn prune_images<V>(images: &mut HashMap<String, V>, used: &mut HashMap<String, i64>, now: i64) {
    used.retain(|_, t| now - *t < KEEP_IMAGE_MS);
    images.retain(|k, _| used.contains_key(k));
}

fn hexc(s: &str) -> Option<Color> {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h.get(0..6)?, 16).ok()?;
    Some(Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// `over` laid on `base` at `alpha` (Qt.tint)
fn tint(base: Color, over: Color, alpha: f32) -> Color {
    let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * alpha).round() as u8;
    Color::from_argb_u8(base.alpha(), m(base.red(), over.red()), m(base.green(), over.green()), m(base.blue(), over.blue()))
}

fn rgb(c: Color) -> [u8; 3] {
    [c.red(), c.green(), c.blue()]
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// An icon's picture on the desktop, from its spot (desktop.slint's IconCell:
/// 48 px, centred in the cell less its 6 px gap, 3 px down)
fn icon_box((c, r): (i32, i32)) -> [f32; 4] {
    [grid::ORIGIN.0 + c as f32 * grid::SPOT + (grid::SPOT - 6.0 - 48.0) / 2.0, grid::ORIGIN.1 + r as f32 * grid::SPOT + 3.0, 48.0, 48.0]
}

fn ask(what: &str, args: Vec<Value>) {
    let mut a = vec![json!(what)];
    a.extend(args);
    shell::ask("desktop", Value::Array(a));
}

/// Write `desktop.<key>` (or another section's) into config.json, as one
/// write in place (the shell and this process both watch the file)
fn write_cfg(section: &str, key: &str, value: Value) {
    let (section, key) = (section.to_string(), key.to_string());
    // (the file as it is now, under a lock, written whole; a broken one kept
    // aside, never written over: tessera_core::cfgfile)
    // (queued on the files lane: no thread per write, read as set at once)
    tessera_core::cfgfile::edit_config_later(move |m| {
        let sec = m.entry(section.clone()).or_insert_with(|| json!({}));
        if !sec.is_object() {
            *sec = json!({});
        }
        sec[&key] = value.clone();
        true
    });
}

/// Config.qml's defaults for the desktop section
fn default_widgets() -> Vec<String> {
    ["clock:m:0:0", "weather:m:0:1", "calendar:s:0:2", "batteries:s:1:2"].iter().map(|s| s.to_string()).collect()
}
fn default_cities() -> Vec<String> {
    ["Cupertino|America/Los_Angeles", "London|Europe/London", "Tokyo|Asia/Tokyo", "Sydney|Australia/Sydney"].iter().map(|s| s.to_string()).collect()
}
fn default_stocks() -> Vec<String> {
    ["AAPL", "MSFT", "^GSPC", "BTC-USD", "NVDA", "GOOGL"].iter().map(|s| s.to_string()).collect()
}

struct Cfg {
    widgets: Vec<String>,
    icons: bool,
    use_stacks: bool,
    positions: Vec<String>,
    smart_rotate: bool,
    photos: String,
    cities: Vec<String>,
    stocks: Vec<String>,
    graph: String,
    h24: bool,
    /// the week's first day, 0 Sunday … 6 Saturday (appearance.weekStart or the language)
    week_start: u32,
    /// desktop.screen: "primary" or a connector name (#501)
    screen: String,
}

impl Cfg {
    fn read(cfg: &Value) -> Self {
        let d = &cfg["desktop"];
        let list = |k: &str, def: fn() -> Vec<String>| if d[k].is_array() { strs(&d[k]) } else { def() };
        let home = std::env::var("HOME").unwrap_or_default();
        Cfg {
            widgets: list("widgets", default_widgets),
            icons: d["icons"].as_bool().unwrap_or(true),
            use_stacks: d["useStacks"].as_bool().unwrap_or(false),
            positions: strs(&d["iconPositions"]),
            smart_rotate: d["smartRotate"].as_bool().unwrap_or(true),
            photos: d["photosFolder"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or(format!("{home}/Pictures")),
            cities: list("worldClocks", default_cities),
            stocks: list("stocks", default_stocks),
            graph: cfg["resources"]["graphStyle"].as_str().unwrap_or("area").to_string(),
            h24: tessera_core::locale::clock24(&cfg),
            week_start: tessera_core::locale::week_start(&cfg),
            screen: d["screen"].as_str().unwrap_or("primary").to_string(),
        }
    }
}

/// Where an icon's name sits on the screen (x, y, w, h px), from the
/// icon's spot (IconCell: the name 54 px down, two lines at most)
fn label_region(x: f32, y: f32) -> (f32, f32, f32, f32) {
    (x, y + 54.0, grid::SPOT - 6.0, 34.0)
}

impl Desktop {
    fn cfg(st: &State) -> Cfg {
        Cfg::read(&st.shell.cfg)
    }

    /// Material roles the Theme global doesn't carry, and the accents
    fn colors(&mut self, st: &State) {
        let look = &st.shell.look;
        self.roles.clear();
        if look.material {
            for (n, v) in theme::look_roles(look) {
                if let Some(c) = hexc(&v) {
                    self.roles.insert(n, c);
                }
            }
        }
        if let Some(w) = &self.win {
            let d = w.ui.global::<ui::Desk>();
            let a = |n: &str| hexc(&theme::accent_hex(n, look.dark)).unwrap_or_default();
            d.set_green(a("green"));
            d.set_red(a("red"));
            d.set_yellow(a("yellow"));
            let accent = w.ui.global::<ui::Theme>().get_accent();
            // (Theme.accentInk: the accent where it reads on the window; a
            // lighter blue in light mode, as AccentRamp picks it)
            d.set_accent_ink(if look.material { accent } else if look.dark { accent } else { tint(accent, Color::from_rgb_u8(0, 0, 0), 0.12) });
            d.set_m3_on_tertiary(self.role("onTertiary"));
            d.set_m3_secondary(self.role("secondary"));
            d.set_tile(if look.material { 28.0 } else { 36.0 });
        }
    }

    fn role(&self, n: &str) -> Color {
        self.roles.get(n).copied().unwrap_or(Color::from_rgb_u8(0x0a, 0x84, 0xff))
    }

    fn accent(&self, st: &State, n: &str) -> Color {
        hexc(&theme::accent_hex(n, st.shell.look.dark)).unwrap_or_default()
    }

    fn theme_accent(&self) -> Color {
        self.win.as_ref().map(|w| w.ui.global::<ui::Theme>().get_accent()).unwrap_or_default()
    }

    /// The screen the widgets and files live on (desktop.screen, #501):
    /// the one chosen while it's connected, else the primary one
    fn primary(&self, st: &State) -> Option<(WlOutput, String)> {
        Self::primary_for(st, self.win.as_ref().map(|w| w.output.as_str()))
    }

    /// The same, from outside (Widget Options): `current`, the display
    /// showing them now, if known
    pub(crate) fn primary_for(st: &State, current: Option<&str>) -> Option<(WlOutput, String)> {
        let outs = st.outputs_now();
        let placed: Vec<(String, (i32, i32))> = outs
            .iter()
            .map(|(o, n)| (n.clone(), st.outputs.info(o).map(|i| i.logical_position.unwrap_or(i.location)).unwrap_or((0, 0))))
            .collect();
        let name = desktop_screen(&Self::cfg(st).screen, &placed, current)?;
        outs.into_iter().find(|(_, n)| *n == name)
    }

    fn make(&mut self, st: &mut State, output: &WlOutput, name: &str) {
        let surface = st.prepare_surface(Spec {
            layer: Layer::Bottom,
            namespace: NS,
            output: Some((output, name)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        let ui = ui::Desktop::new().expect("Desktop");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        // (Material: the Material Symbols glyph for a Phosphor one, as the bar)
        ui.global::<ui::Symbols>().on_of(|g| crate::icons::symbol(&g).into());
        let widgets = Rows::new();
        let icons = Rows::new();
        let stack_files = Rows::new();
        ui.set_widgets(widgets.model());
        ui.set_icons(icons.model());
        ui.set_stack_files(stack_files.model());
        ui.set_cookie12(view_shape("cookie12").into());
        ui.set_cookie9(crate::surfaces::shapes::outline("cookie9").into());
        ui.set_spot(grid::SPOT);
        ui.set_cell(grid::CELL);
        ui.set_gap(grid::GAP);
        ui.set_ox(grid::ORIGIN.0);
        ui.set_oy(grid::ORIGIN.1);
        let to = st.shell.sender(NAME);
        let t = to.clone();
        ui.on_act(move |i, a, b| t(Box::new(M::Act(i, a.into(), b.into()))));
        let t = to.clone();
        ui.on_drag(move |i, x, y, on| t(Box::new(M::Drag(i, x, y, on))));
        let t = to.clone();
        ui.on_menu(move |i, x, y| t(Box::new(M::Menu(i, x, y))));
        let t = to.clone();
        ui.on_bare(move || t(Box::new(M::Bare)));
        let t = to.clone();
        ui.on_file(move |i, a, x, y| t(Box::new(M::Icon(i, a.into(), x, y))));
        let t = to.clone();
        ui.on_stack_file(move |i, _| t(Box::new(M::StackFile(i))));
        let t = to.clone();
        ui.on_stack_file_menu(move |i, x, y| t(Box::new(M::StackFileMenu(i, x, y))));
        let t = to;
        ui.on_open_stack_more(move || t(Box::new(M::StackMore)));
        ui.show().expect("show desktop");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: name.to_string(), surface, ui, widgets, icons, stack_files, a11y, keys: Vec::new(), glass_sent: String::new(), kbd: None });
        self.colors(st);
    }

    fn unmake(&mut self, st: &mut State) {
        self.clips.stop_all();
        if let Some(w) = self.win.take() {
            st.shell.glass.set(&w.output, NS, &[]);
            st.drop_surface(&w.surface);
        }
        if let Some(m) = self.menu.take() {
            st.drop_surface(&m.surface);
        }
    }

    /// The layout from config.json, placed on this screen
    fn read_layout(&mut self, st: &State) {
        let c = Self::cfg(st);
        let (list, unknown) = grid::read(&c.widgets);
        self.list = list;
        self.unknown = unknown;
        let g = self.grid_now(st);
        self.placed = g.placed(&self.list);
        self.grid = Some(g);
    }

    /// The grid on this screen, above the dock as it is now (its size, on,
    /// off or auto-hiding: a change to `dock.*` or the look re-places the
    /// widgets and files through config_changed, #499)
    fn grid_now(&self, st: &State) -> Grid {
        let (w, h) = self.win.as_ref().map(|w| w.surface.logical_size()).unwrap_or((1920, 1080));
        // (not on the screen yet: its display's size, or everything was placed
        // for 1920×1080 first and slid from there)
        let (w, h) = if w == 0 || h == 0 {
            let out = self.win.as_ref().and_then(|w| st.output_named(&w.output));
            out.and_then(|o| st.outputs.info(&o)).and_then(|i| i.logical_size).map_or((1920, 1080), |s| (s.0.max(1) as u32, s.1.max(1) as u32))
        } else {
            (w, h)
        };
        Grid::new(w as f32, h as f32, grid::dock_room(&st.shell.cfg, st.shell.look.material))
    }

    fn save(&mut self, list: Vec<W>) {
        write_cfg("desktop", "widgets", json!(grid::entries(&list, &self.unknown)));
        // (shown at once; the config change confirms it)
        self.list = list;
        if let Some(g) = self.grid {
            self.placed = g.placed(&self.list);
        }
    }

    /// Each widget's key, unique: its kind, id and which one of those it is
    fn keys(&self) -> Vec<String> {
        let mut seen: HashMap<String, usize> = HashMap::new();
        self.list
            .iter()
            .map(|w| {
                let k = format!("{}:{}", w.kind, w.id);
                let n = seen.entry(k.clone()).or_insert(0);
                *n += 1;
                format!("{k}#{n}")
            })
            .collect()
    }

    // ── Building what's drawn ────────────────────────────────────────────

    fn update(&mut self, st: &mut State) {
        self.gallery_sync(st);
        if self.win.is_none() {
            return;
        }
        let keys = self.keys();
        let rows: Vec<ui::DeskWidget> = (0..self.placed.len()).map(|i| self.widget(st, i, &keys[i])).collect();
        let icons = self.icon_rows(st);
        let c = Self::cfg(st);
        let editing = self.feed.editing && self.win.as_ref().is_some_and(|w| self.feed.edit_screen.is_empty() || self.feed.edit_screen == w.output);
        let want_keys = self.list.iter().any(|w| w.kind == "notes" || ((w.kind == "reminders" || w.kind == "calendar") && w.size == "l"));
        let glass = st.shell.plugin && !st.shell.look.material;
        let stack = self.items.iter().find(|i| i.key == self.open_stack && i.is_stack()).cloned();
        let stack_at = stack.as_ref().map(|it| self.stack_panel_at(it));
        // (the icon it opens from, or goes back into: the last one's as it leaves)
        let stack_from = stack.as_ref().map(|i| i.key.clone()).or_else(|| Some(self.stack_was.clone())).and_then(|k| self.items.iter().find(|i| i.key == k).and_then(|_| self.spots.get(&k))).map(|&s| icon_box(s)).unwrap_or_default();
        let win = self.win.as_mut().unwrap();
        // one row per widget, by its key, changed in place: adding or removing
        // one inserts or removes just that one; the rest keep their elements
        win.widgets.set_keyed(rows, |r| r.key.clone());
        // (the lists of widgets no longer there go with them)
        let gallery_open = self.gal.is_some();
        self.lists.retain(|k, _| keys.contains(k) || (gallery_open && k.starts_with("gallery:")));
        win.keys = keys;
        win.icons.set_keyed(icons, |r| r.key.clone());
        win.ui.set_editing(editing);
        win.ui.set_glass_plugin(glass);
        if let Some(g) = self.grid {
            win.ui.set_cols(g.cols);
            win.ui.set_rows(g.rows);
        }
        match &self.ghost {
            Some((c, r, size)) => {
                let (x, y) = Grid::home(*c, *r);
                let (pw, ph) = grid::pixel_size(size);
                win.ui.set_ghost_x(x);
                win.ui.set_ghost_y(y);
                win.ui.set_ghost_w(pw);
                win.ui.set_ghost_h(ph);
                win.ui.set_ghost_on(true);
            }
            None => win.ui.set_ghost_on(false),
        }
        // an open stack's files
        let open = stack.is_some() && c.icons;
        if let Some(it) = stack.as_ref().filter(|it| open && it.key != self.stack_was) {
            // (another one while the last is still up: from its own icon)
            win.ui.set_stack_cut(true);
            win.ui.get_stack_t();
            win.ui.set_stack_cut(false);
            self.stack_was = it.key.clone();
        }
        let [fx, fy, fw, fh] = stack_from;
        win.ui.set_stack_from_x(fx);
        win.ui.set_stack_from_y(fy);
        win.ui.set_stack_from_w(fw);
        win.ui.set_stack_from_h(fh);
        win.ui.set_stack_open(open);
        if let (Some(it), Some((sx, sy))) = (stack, stack_at) {
            win.ui.set_stack_x(sx);
            win.ui.set_stack_y(sy);
            win.ui.set_stack_name(it.name.as_str().into());
        }
        if win.kbd != Some(want_keys) && win.surface.mapped.get() {
            win.surface.layer.set_keyboard_interactivity(if want_keys { KeyboardInteractivity::OnDemand } else { KeyboardInteractivity::None });
            win.surface.layer.commit();
            win.kbd = Some(want_keys);
        }
        self.stack_files(st);
        self.clips_sync(st);
        // (only the pictures shown lately stay decoded)
        prune_images(&mut self.images, &mut self.used, crate::util::now_ms());
        self.failed.retain(|k, _| self.used.contains_key(k));
    }

    /// The System widget's sample, once a second: only the rows showing it
    /// are made again (a whole update() rebuilt every widget and icon)
    fn update_system(&mut self, st: &mut State) {
        let Some(keys) = self.win.as_ref().map(|w| w.keys.clone()) else { return };
        let mut fresh: Vec<ui::DeskWidget> = Vec::new();
        for i in 0..self.placed.len().min(keys.len()) {
            let w = self.placed[i].clone();
            let shows = w.kind == "system" || (w.kind == "stack" && self.stack_kinds(&w).iter().any(|k| k == "system"));
            if shows {
                fresh.push(self.widget(st, i, &keys[i]));
            }
        }
        if fresh.is_empty() {
            return;
        }
        let Some(win) = self.win.as_ref() else { return };
        let mut rows: Vec<ui::DeskWidget> = (0..win.widgets.len()).filter_map(|j| win.widgets.get(j)).collect();
        for r in fresh {
            if let Some(slot) = rows.iter_mut().find(|x| x.key == r.key) {
                *slot = r;
            }
        }
        // (the other rows are the same values: set_keyed leaves them be)
        win.widgets.set_keyed(rows, |r| r.key.clone());
    }

    /// A file's picture on the desktop, or in the open stack (x, y, w, h)
    fn file_box(&self, path: &str) -> Option<[f32; 4]> {
        if let Some(it) = self.items.iter().find(|i| !i.is_stack() && i.path == path) {
            return self.spots.get(&it.key).map(|&s| icon_box(s));
        }
        let it = self.items.iter().find(|i| i.key == self.open_stack && i.is_stack())?;
        let i = it.stack.iter().position(|e| e.path == path)?;
        let (x, y) = self.stack_panel_at(it);
        Some([x + 12.0 + (i % 4) as f32 * 96.0 + 24.0, y + 36.0 + (i / 4) as f32 * 96.0 + 10.0, 48.0, 48.0])
    }

    fn stack_panel_at(&self, it: &IconItem) -> (f32, f32) {
        let (c, r) = self.spots.get(&it.key).copied().unwrap_or((0, 0));
        let (_, sh) = self.win.as_ref().map(|w| w.surface.logical_size()).unwrap_or((1920, 1080));
        let rows = ((it.stack.len().min(grid::STACK_CELLS) + 3) / 4) as f32;
        let h = rows * 96.0 + 48.0;
        let x = (grid::ORIGIN.0 + c as f32 * grid::SPOT - (4.0 * 96.0 + 24.0) + 8.0).max(8.0);
        let y = (grid::ORIGIN.1 + r as f32 * grid::SPOT).min(sh as f32 - h - 100.0);
        (x, y)
    }

    fn stack_files(&mut self, st: &mut State) {
        let Some(it) = self.items.iter().find(|i| i.key == self.open_stack).cloned() else { return };
        // (ElideMiddle on one 88 px line; more than fit: the last cell is
        // "+N more", #502)
        let (shown, more) = grid::stack_cells(it.stack.len(), grid::STACK_CELLS);
        let files: Vec<ui::DeskFile> = it.stack.iter().take(shown).map(|e| ui::DeskFile { name: elide_middle(&e.name, 14).into(), icon: self.file_icon(st, e) }).collect();
        if let Some(w) = &self.win {
            w.stack_files.set(files);
            w.ui.set_stack_more(more as i32);
        }
    }

    /// An image loaded off the UI thread (once; default until it's there)
    fn image(&mut self, st: &State, key: String, job: impl FnOnce() -> Option<Pixels> + Send + 'static) -> Option<slint::Image> {
        self.used.insert(key.clone(), crate::util::now_ms());
        if let Some(i) = self.images.get(&key) {
            return Some(i.clone());
        }
        if !retry_ok(self.failed.get(&key).copied(), crate::util::now_ms()) {
            return None;
        }
        if self.pending.insert(key.clone()) {
            // (two lanes, taken in turn: a thread a picture decoded a desktop
            // of photos all at once, gigabytes for a few seconds; audit #44)
            static LANES: [tessera_core::work::Lane; 2] = [tessera_core::work::Lane::new("desktop-images-a"), tessera_core::work::Lane::new("desktop-images-b")];
            self.lane = self.lane.wrapping_add(1);
            let to = st.shell.sender(NAME);
            LANES[self.lane % 2].run(move || {
                let px = job();
                to(Box::new(M::Image(key, px)));
            });
        }
        None
    }

    fn scale(&self) -> f32 {
        self.win.as_ref().map_or(1.0, |w| w.ui.window().scale_factor()).max(1.0)
    }

    /// A file's icon from the icon theme (or its folder icon), unstyled
    fn file_icon(&mut self, st: &State, e: &grid::Entry) -> slint::Image {
        let Some(icons) = st.shell.get::<Icons>() else { return slint::Image::default() };
        let Some(path) = icons.path(&[files::icon_name(e)], &["text-x-generic"]) else { return slint::Image::default() };
        let px = (48.0 * self.scale()).ceil() as u32;
        let style = Style { mode: 0, tiled: false, dark: st.shell.look.dark, contrast: 60, tint: [0; 3], tile: None, tile_from: "auto".into(), accent: [0; 3] };
        let key = format!("icon:{}@{px}", path.display());
        let kind = format!("{}@{px}", files::icon_name(e));
        match self.image(st, key, move || appicon::render(&path, px, &style, None)) {
            Some(i) => {
                self.last_icon.insert(kind, i.clone());
                i
            }
            None => self.last_icon.get(&kind).cloned().unwrap_or_default(),
        }
    }

    fn icon_rows(&mut self, st: &State) -> Vec<ui::DeskIcon> {
        if !Self::cfg(st).icons {
            return Vec::new();
        }
        let items = self.items.clone();
        let px = (104.0 * self.scale() / 2.0).ceil() as u32 * 2;
        // (each name's ink follows the wallpaper under it: dark on a light patch)
        let wall = self.win.as_ref().and_then(|w| self.wall_ink.top_on(st, &w.output));
        let screen = self.win.as_ref().map(|w| w.surface.logical_size()).map_or((1920.0, 1080.0), |(w, h)| (w as f32, h as f32));
        items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| {
                // (no free spot left: not drawn, rather than all of them piled
                // on the top-left cell over each other; audit #45. The folder
                // has them, and Use Stacks fits them)
                let (c, r) = self.spots.get(&it.key).copied()?;
                let (x, y) = (grid::ORIGIN.0 + c as f32 * grid::SPOT, grid::ORIGIN.1 + r as f32 * grid::SPOT);
                let mut row = ui::DeskIcon {
                    index: i as i32,
                    key: it.key.as_str().into(),
                    // (ElideMiddle over two lines of about 13 characters)
                    name: elide_middle(&it.name, 26).into(),
                    x,
                    y,
                    dark_ink: wall.as_ref().is_some_and(|w| w.dark_ink_under(screen, label_region(x, y)) == Some(true)),
                    selected: self.selected == it.key,
                    stack: it.is_stack(),
                    ..Default::default()
                };
                if it.is_stack() {
                    let fan: Vec<slint::Image> = it.stack.iter().take(3).map(|e| self.file_icon(st, e)).collect::<Vec<_>>().into_iter().rev().collect();
                    let rows = self.fans.entry(it.key.clone()).or_default();
                    rows.set(fan);
                    row.fan = rows.model();
                } else {
                    let e = grid::Entry { name: it.name.clone(), path: it.path.clone(), dir: it.dir, modified: 0 };
                    let thumb = if files::is_picture(&e) {
                        let p = it.path.clone();
                        self.image(st, format!("thumb:{p}@{px}"), move || files::thumbnail(&p, px))
                    } else {
                        None
                    };
                    row.has_pic = thumb.is_some();
                    row.pic = thumb.unwrap_or_else(|| self.file_icon(st, &e));
                }
                Some(row)
            })
            .collect()
    }

    /// The files on the desktop, placed around the widgets
    fn place_icons(&mut self, st: &State) {
        let c = Self::cfg(st);
        self.items = if c.icons { grid::items(&self.entries, c.use_stacks) } else { Vec::new() };
        let g = self.grid.unwrap_or(Grid { cols: 1, rows: 1 });
        let saved = grid::saved_positions(&c.positions);
        self.spots = grid::place_icons(&self.items, &saved, &grid::blocked(&self.placed), g.cols * 2, g.rows * 2);
    }

    /// One widget's row (a stack: the widget on top, with its dots)
    fn widget(&mut self, st: &State, i: usize, key: &str) -> ui::DeskWidget {
        let w = self.placed[i].clone();
        self.widget_of(st, w, i, key)
    }

    /// One widget of this kind and size, as the desktop draws it (the gallery's previews too)
    fn widget_of(&mut self, st: &State, w: W, i: usize, key: &str) -> ui::DeskWidget {
        let material = st.shell.look.material;
        let (x, y) = Grid::home(w.col, w.row);
        let (pw, ph) = grid::pixel_size(&w.size);
        let mut kind = w.kind.clone();
        let mut row = ui::DeskWidget { index: i as i32, key: key.into(), size: w.size.as_str().into(), x, y, w: pw, h: ph, ..Default::default() };
        if w.kind == "stack" {
            let kinds = self.stack_kinds(&w);
            let n = kinds.len();
            let at = self.stack_at.get(key).copied().unwrap_or(0).min(n.saturating_sub(1));
            row.stack = true;
            row.stack_n = n as i32;
            row.stack_i = at as i32;
            row.stack_dir = self.stack_dir.get(key).copied().unwrap_or(1);
            kind = kinds.get(at).cloned().unwrap_or_default();
            if kind.is_empty() {
                row.t1 = "Right-click to add widgets".into();
            }
        }
        row.kind = kind.as_str().into();
        // the card (Material: its tonal container per kind; a stack's is the stack's)
        let card = grid::material_card(&w.kind, &w.size);
        let bleed = grid::kind(&kind).is_some_and(|k| k.bleed);
        if material {
            row.has_card = !card.bg.is_empty();
            // (Settings' transparency: containers let the desktop through,
            // Theme.controlAlpha)
            row.card = self.role(card.bg).with_alpha(1.0 - 0.4 * st.shell.look.transparency);
            row.pill = card.pill;
            row.pad = if bleed { 0.0 } else { card.pad };
            row.pad_x = if bleed { 0.0 } else { card.pad_x };
        } else {
            row.pad = if bleed { 0.0 } else { 16.0 };
            row.pad_x = row.pad;
        }
        let cw = pw - 2.0 * row.pad_x - if row.stack && row.stack_n > 1 { 10.0 } else { 0.0 };
        let ch = ph - 2.0 * row.pad;
        let id = if w.kind == "stack" { format!("{}-{kind}", w.id) } else { w.id.clone() };
        self.fill(st, &mut row, &kind, &w.size, key, &id, cw, ch);
        row
    }

    fn stack_kinds(&self, w: &W) -> Vec<String> {
        let chosen: Vec<String> = self.feed.stacks.get(&w.id).cloned().unwrap_or_else(|| feed::STACK_DEFAULTS.iter().map(|s| s.to_string()).collect());
        chosen.into_iter().filter(|k| k != "stack" && grid::kind(k).is_some_and(|d| d.sizes.contains(&w.size.as_str()))).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(&mut self, st: &State, r: &mut ui::DeskWidget, kind: &str, size: &str, key: &str, id: &str, cw: f32, ch: f32) {
        let c = Self::cfg(st);
        // (this widget's lists, changed in place: see Lists)
        macro_rules! keep {
            ($f:ident, $v:expr) => {{
                let v = $v;
                let l = self.lists.entry(key.to_string()).or_default();
                l.$f.set(v);
                l.$f.model()
            }};
            ($f:ident, $v:expr, keyed) => {{
                let v = $v;
                let l = self.lists.entry(key.to_string()).or_default();
                l.$f.set_keyed(v, |x| x.key.clone());
                l.$f.model()
            }};
        }
        let material = st.shell.look.material;
        let dark = st.shell.look.dark;
        let now = crate::util::now_ms();
        let (today, hh, mm) = view::local(now);
        let accent = self.theme_accent();
        let s: fn(&str) -> SharedString = |x| x.into();
        let f = self.feed.clone();
        let ev_tint = |e: &feed::Event| hexc(&e.color).unwrap_or(accent);
        match kind {
            "clock" => {
                r.clocks = keep!(clocks, vec![clock(hh, mm, String::new(), String::new(), now)]);
                r.shape = view_shape("cookie12").into();
                r.t1 = view::fmt("%A", now).to_uppercase().into();
                r.t2 = view::hm_short(now, c.h24).into();
                r.chars = keep!(chars, view::hm_short(now, c.h24).chars().map(|ch| SharedString::from(ch.to_string())).collect::<Vec<_>>());
                r.t3 = view::fmt("%-d %B %Y", now).into();
            }
            "worldClock" => {
                let n = if size == "s" { 1 } else { 4 };
                let list: Vec<ui::DClock> = c
                    .cities
                    .iter()
                    .take(n)
                    .map(|e| {
                        let (name, zone) = view::city(e);
                        let t = self.zones.get(&zone);
                        let (h, m) = t.map_or((0, 0), |t| (t.h, t.m));
                        clock(h, m, name, t.map(view::describe).unwrap_or_default(), now)
                    })
                    .collect();
                r.clocks = keep!(clocks, list);
            }
            "weather" => {
                let wx = &f.weather;
                r.on = wx.ready;
                r.t1 = s(&wx.place);
                r.t2 = format!("{}{}", wx.temp, wx.unit).into();
                r.t3 = s(&wx.condition);
                r.t4 = format!("H:{}°  L:{}°", wx.high, wx.low).into();
                // (on: the medium's bottom line when no hours came, so its
                // lower part isn't left empty; #263)
                r.t5 = if wx.ready { weather_day_line(wx.rain_chance).into() } else if wx.error.is_empty() { "Loading weather…".into() } else { s(&wx.error) };
                r.t6 = format!("{}°", wx.temp).into();
                r.g1 = glyphs::glyph(if wx.icon.is_empty() { "cloud" } else { &wx.icon }).into();
                r.shape = crate::surfaces::shapes::outline("circle").into();
                let hours: Vec<ui::DHour> = wx.hourly.iter().map(|h| ui::DHour { time: s(&h.time), glyph: glyphs::glyph(&h.icon).into(), temp: format!("{}°", h.temp).into() }).collect();
                r.hours = keep!(hours, hours);
            }
            "today" => {
                let wx = &f.weather;
                r.t1 = if f.greeting.is_empty() { "Good day".into() } else { s(&f.greeting) };
                r.t2 = view::fmt(if size == "l" { "%A, %-d %B" } else { "%a, %-d %b" }, now).into();
                r.on = wx.ready;
                r.g1 = glyphs::glyph(&wx.icon).into();
                r.t3 = format!("{}{}", wx.temp, wx.unit).into();
                r.t4 = format!("High {}{u} · Low {}{u}{}", wx.high, wx.low, if wx.rain_chance > 0 { format!(" · {}% rain", wx.rain_chance) } else { String::new() }, u = wx.unit).into();
                let day0 = view::midnight_ms(today.0, today.1, today.2);
                let evs: Vec<ui::DLine> = f
                    .events_between(day0, view::midnight_ms(today.0, today.1, today.2 + 1))
                    .into_iter()
                    .filter(|e| e.all_day || e.end > now)
                    .take(if size == "l" { 3 } else { 2 })
                    .map(|e| ui::DLine { text: s(&e.title), sub: if e.all_day { "All day".into() } else { view::hm(e.start, c.h24).into() }, tint: ev_tint(e), ..Default::default() })
                    .collect();
                r.lines = keep!(lines, evs);
                r.t5 = "Nothing else today".into();
                let todos: Vec<ui::DLine> = f.open_todos().into_iter().take(3).map(|t| ui::DLine { text: s(&t.text), key: s(&t.key), ..Default::default() }).collect();
                r.lines2 = keep!(lines2, todos, keyed);
                r.t6 = "No to-dos".into();
            }
            "calendar" => {
                let sel = self.cal_day.get(key).copied().filter(|d| d.0 == today.0 && d.1 == today.1).unwrap_or(today);
                let on_today = sel == today;
                let small = size == "s";
                let sel_ms = view::midnight_ms(sel.0, sel.1, sel.2) + 12 * 3_600_000;
                r.t1 = if on_today { view::fmt("%A", sel_ms) } else { view::fmt("%a %-d %b", sel_ms) }.to_uppercase().into();
                r.t2 = today.2.to_string().into();
                r.on = small || on_today;
                let evs: Vec<&feed::Event> = if small {
                    f.upcoming.iter().take(1).collect()
                } else {
                    let d0 = view::midnight_ms(sel.0, sel.1, sel.2);
                    let d1 = view::midnight_ms(sel.0, sel.1, sel.2 + 1);
                    f.events_between(d0, d1).into_iter().filter(|e| !on_today || e.all_day || e.end > now).take(if on_today { 2 } else { 3 }).collect()
                };
                let lines: Vec<ui::DLine> = evs.iter().map(|e| ui::DLine { text: s(&e.title), sub: view::when(e.start, e.all_day, today, small, c.h24).into(), tint: ev_tint(e), ..Default::default() }).collect();
                r.lines = keep!(lines, lines);
                r.t3 = if small || on_today { "No more events today" } else { "No events" }.into();
                let busy: HashSet<String> = f.busy.iter().cloned().collect();
                let (days, weeks) = view::month(today, sel, &busy, c.week_start);
                let days: Vec<ui::DDay> = days.iter().map(|d| ui::DDay { label: d.day.to_string().into(), col: d.col as i32, row: d.row as i32, today: d.today, selected: d.selected, busy: d.busy }).collect();
                r.days = keep!(days, days);
                r.n1 = weeks as f32;
                // (the header's letters, from the week's first day: chars, the clock's slots elsewhere)
                r.chars = keep!(chars, tessera_core::locale::weekday_letters(c.week_start).into_iter().map(SharedString::from).collect::<Vec<_>>());
                r.t4 = view::fmt("%B", now).to_uppercase().into();
            }
            "reminders" => {
                let rows = match size {
                    "l" => 8,
                    "m" => 3,
                    _ => 2,
                };
                let open = f.open_todos();
                r.t1 = open.len().to_string().into();
                let lines: Vec<ui::DLine> = open.iter().take(rows).map(|t| ui::DLine { text: s(&t.text), sub: s(&t.due_label), flag: t.overdue, key: s(&t.key), ..Default::default() }).collect();
                r.lines = keep!(lines, lines, keyed);
                r.t3 = if f.todos.is_empty() { "No reminders" } else { "All done" }.into();
                r.t4 = if open.len() > rows { format!("{} more", open.len() - rows).into() } else { SharedString::new() };
            }
            "batteries" => {
                let green = self.accent(st, "green");
                let red = self.accent(st, "red");
                let mut gauges = Vec::new();
                for b in f.batteries.iter().take(4) {
                    let charging = b.icon == "lightning";
                    let tint = if material {
                        if !charging && b.value <= 0.2 { self.role("error") } else { self.role("primary") }
                    } else if !charging && b.value <= 0.2 {
                        red
                    } else {
                        green
                    };
                    let pic = if b.picture.is_empty() {
                        None
                    } else {
                        let p = b.picture.trim_start_matches("file://").to_string();
                        let px = (76.0 * self.scale()) as u32;
                        // (the shell's device drawings are SVG)
                        let plain = Style { mode: 0, tiled: false, dark, contrast: 60, tint: [0; 3], tile: None, tile_from: "auto".into(), accent: [0; 3] };
                        self.image(st, format!("pic:{p}@{px}"), move || if p.ends_with(".svg") { appicon::render(std::path::Path::new(&p), px, &plain, None) } else { files::thumbnail(&p, px) })
                    };
                    gauges.push(ui::DGauge { value: b.value as f32, glyph: glyphs::glyph(&b.icon).into(), has_picture: pic.is_some(), picture: pic.unwrap_or_default(), tint, text: format!("{}%", (b.value * 100.0).round()).into(), name: s(&b.name) });
                }
                r.gauges = keep!(gauges, gauges);
                r.t1 = "No batteries".into();
            }
            "nowPlaying" => {
                let m = &f.media;
                r.t1 = if m.title.is_empty() { "Nothing playing".into() } else { s(&m.title) };
                r.t2 = s(&m.artist);
                r.on = m.playing;
                r.flag = m.has;
                if !m.art.is_empty() {
                    let url = m.art.clone();
                    let px = (164.0 * 2.0 * self.scale()) as u32;
                    let u = url.clone();
                    let img = self.image(st, format!("art:{url}"), move || art(&u, px));
                    r.has_img = img.is_some();
                    r.img = img.unwrap_or_default();
                    // Material: the cover cut to the cookie it morphs to while
                    // it plays (MaterialShape "cookie9"; square while paused)
                    if material {
                        let cut = self.image(st, format!("art:{url}#cookie9"), move || {
                            art(&url, px).map(|p| {
                                let side = p.width().min(p.height());
                                let mut sq = square(&p, side);
                                files::cut_to_shape(&mut sq, "cookie9");
                                sq
                            })
                        });
                        r.img2 = cut.unwrap_or_default();
                    }
                }
            }
            "system" => {
                let have: Vec<&str> = self.stats.iter().map(|s| s.key).collect();
                let keys = sysstat::keys_for(size, &have);
                let cols = if size == "s" { 1 } else { 2 };
                let rows = keys.len().div_ceil(cols);
                let sw = (cw - (cols - 1) as f32 * 20.0) / cols as f32;
                let sh = (ch - (rows.max(1) - 1) as f32 * 14.0) / rows.max(1) as f32;
                let gh = (sh - 22.0).max(1.0);
                let stats: Vec<ui::DStat> = keys
                    .iter()
                    .filter_map(|k| self.stats.iter().find(|s| s.key == k))
                    .map(|x| {
                        let (area, line) = sysstat::graph(&x.history, x.max, sw, gh, &c.graph, 1.5);
                        let tone = if material {
                            self.role(match x.tone {
                                "green" | "teal" => "tertiary",
                                "purple" | "orange" => "secondary",
                                _ => "primary",
                            })
                        } else {
                            self.accent(st, x.tone)
                        };
                        // (bars are filled shapes: drawn as the area, full strength)
                        let (area, line, tone) = if c.graph == "bars" { (area, String::new(), tone) } else { (area, line, tone) };
                        ui::DStat { label: x.label.into(), text: s(&x.text), tint: tone, area: area.into(), line: line.into(), gw: sw, gh }
                    })
                    .collect();
                if c.graph == "bars" {
                    // (the area's alpha is for the soft fill; bars want the solid tone)
                    r.flag = true;
                }
                r.stats = keep!(stats, stats);
                r.n1 = cols as f32;
            }
            "photos" => {
                let p = self.photos.entry(key.to_string()).or_default();
                let now = crate::util::now_ms();
                // (an empty folder is listed again once a minute, not on every update)
                if (p.list.is_empty() && now - p.listed_at > 60_000) || p.folder != c.photos || now - p.listed_at > 15 * 60_000 {
                    let list = tessera_core::away::known("photos", std::path::Path::new(&c.photos), |d| files::pictures(&d.to_string_lossy()));
                    p.relist(list, &c.photos, now, key);
                }
                let (a, b, front_a, n) = (p.a.clone(), p.b.clone(), p.front_a, p.list.len());
                // Material, small: cut to a clover (MaterialShape "clover4")
                let shaped = material && size == "s";
                let corner = 36.0 * self.scale(); // (Desk.tile, as its glass)
                let (w, h) = ((cw * self.scale()) as u32, (ch * self.scale()) as u32);
                let (w, h) = if shaped { (w.min(h), w.min(h)) } else { (w, h) };
                let load = |me: &mut Self, path: &str| -> Option<slint::Image> {
                    if path.is_empty() {
                        return None;
                    }
                    let p = path.to_string();
                    me.image(st, format!("photo:{p}@{w}x{h}{}", if shaped { "#clover4" } else if material { "" } else { "#glass" }), move || {
                        let mut px = files::cover(&p, w.max(1), h.max(1))?;
                        if shaped {
                            files::cut_to_shape(&mut px, "clover4");
                        } else if !material {
                            files::cut_to_glass(&mut px, corner);
                        }
                        Some(px)
                    })
                };
                let ia = load(self, &a);
                let ib = load(self, &b);
                r.has_img = n > 0;
                if shaped {
                    r.shape = crate::surfaces::shapes::outline("clover4").into();
                }
                r.front = photo_front(front_a, ia.is_some(), ib.is_some());
                r.img = ia.unwrap_or_default();
                r.img2 = ib.unwrap_or_default();
                r.on = n > 1;
                let home = std::env::var("HOME").unwrap_or_default();
                r.t1 = format!("Add pictures to {}", c.photos.replacen(&home, "~", 1)).into();
            }
            "notes" => {
                r.note = s(f.notes.get(id).map(String::as_str).unwrap_or(""));
            }
            "webClip" => {
                let cfg = clip::ClipCfg::read(&clip::cfg_value(&st.shell.cfg, id));
                r.g1 = crate::icons::glyph("globe").into();
                r.g2 = crate::icons::glyph("warning-circle").into();
                r.on = cfg.is_some();
                r.t1 = cfg.as_ref().map(|c| tessera_core::readlist::host(&c.url)).unwrap_or_default().into();
                let failed = self.clips.failed.get(id) == Some(&true);
                r.flag = failed;
                let shot = self.clips.shots.get(id).cloned().filter(|_| cfg.is_some());
                if let Some(shot) = shot {
                    let (w, h) = ((cw * self.scale()).round().max(1.0) as u32, (ch * self.scale()).round().max(1.0) as u32);
                    let p = shot.png.clone();
                    let corner = 36.0 * self.scale(); // (Desk.tile, as its glass)
                    let keep = format!("clip:{id}");
                    let img = match self.image(st, format!("clip:{id}#{}@{w}x{h}{}", shot.seq, if material { "" } else { "#glass" }), move || {
                        let mut px = clip::picture(&p, w, h)?;
                        if !material {
                            files::cut_to_glass(&mut px, corner);
                        }
                        Some(px)
                    }) {
                        Some(i) => {
                            self.last_icon.insert(keep, i.clone());
                            Some(i)
                        }
                        // (the last picture while the new one decodes)
                        None => self.last_icon.get(&keep).cloned(),
                    };
                    r.has_img = img.is_some();
                    r.img = img.unwrap_or_default();
                }
                r.t2 = if cfg.is_none() {
                    "Right-click and choose Web clip options to pick a page".into()
                } else if failed {
                    "Couldn't show this page. Click to open it.".into()
                } else {
                    "Loading…".into()
                };
            }
            "shortcuts" => {
                let slots = if size == "s" { 4 } else { 8 };
                let chosen: Vec<String> = f.shortcut_buttons.get(id).cloned().unwrap_or_else(|| feed::SHORTCUT_DEFAULTS.iter().map(|s| s.to_string()).collect());
                let tints = ["blue", "purple", "orange", "green", "red", "pink", "yellow", "graphite"];
                let roles = [("primaryContainer", "onPrimaryContainer"), ("secondaryContainer", "onSecondaryContainer"), ("tertiaryContainer", "onTertiaryContainer")];
                let buttons: Vec<ui::DButton> = chosen
                    .iter()
                    .filter_map(|t| f.actions.iter().find(|a| &a.title == t))
                    .take(slots)
                    .enumerate()
                    .map(|(i, a)| ui::DButton {
                        title: s(&a.title),
                        label: feed::short_name(&a.title).into(),
                        glyph: glyphs::glyph(&a.glyph).into(),
                        tint: self.accent(st, tints[i % 8]),
                        bg: self.role(roles[i % 3].0).with_alpha(1.0 - 0.4 * st.shell.look.transparency),
                        ink: self.role(roles[i % 3].1),
                    })
                    .collect();
                r.buttons = keep!(buttons, buttons);
                r.t1 = "Right-click to choose buttons".into();
            }
            "screenTime" => {
                let t = &f.screen_time;
                // (off: nothing is recorded; "Turn on" opens Settings → Screen time)
                r.on = t.enabled;
                r.t2 = "Turn on".into();
                r.t1 = if !t.enabled { "Off".into() } else if t.total > 0 { view::duration(t.total).into() } else { "—".into() };
                let max = t.week.iter().map(|d| d.seconds).max().unwrap_or(0).max(1);
                let bars: Vec<ui::DBar> = t.week.iter().enumerate().map(|(i, d)| ui::DBar { label: s(&d.label), frac: d.seconds as f32 / max as f32, today: i == 6 }).collect();
                r.bars = keep!(bars, bars);
                let most = t.apps.first().map_or(1, |a| a.seconds).max(1);
                let apps: Vec<feed::AppTime> = t.apps.iter().take(if size == "s" { 2 } else { 3 }).cloned().collect();
                let rows: Vec<ui::DApp> = apps
                    .iter()
                    .map(|a| {
                        let icon = self.app_icon(st, &a.icon);
                        ui::DApp { name: s(if a.name.is_empty() { &a.id } else { &a.name }), time: view::duration(a.seconds).into(), frac: a.seconds as f32 / most as f32, has_icon: icon.is_some(), icon: icon.unwrap_or_default() }
                    })
                    .collect();
                r.apps = keep!(apps, rows);
                r.t3 = if t.enabled { "Nothing yet today" } else { "Screen time is off" }.into();
            }
            "batteryHistory" => {
                let p = &f.power;
                let level = p.level;
                r.alert = level < 0.2 && !p.charging;
                r.g1 = glyphs::glyph(if p.charging { "battery-charging" } else { "battery-high" }).into();
                r.t1 = format!("{}%", (level * 100.0).round()).into();
                r.t2 = if size == "s" { "24h" } else { "24 hours ago" }.into();
                r.on = self.battery.len() >= 2;
                let gw = cw;
                let gh = (ch - 38.0 - 18.0).max(1.0);
                r.n1 = gw;
                r.n2 = gh;
                let on = if material { self.role("primary") } else { self.accent(st, "green") };
                let off = if material { self.role("outline") } else { hexc(if dark { "#A1A1AA" } else { "#71717A" }).unwrap_or_default() };
                let runs: Vec<ui::DRun> = view::battery_runs(&self.battery, now / 1000, gw, gh).into_iter().map(|(a, l, chg)| ui::DRun { area: a.into(), line: l.into(), tint: if chg { on } else { off } }).collect();
                r.runs = keep!(runs, runs);
            }
            "stocks" => {
                let rows = match size {
                    "l" => 6,
                    "m" => 3,
                    _ => 2,
                };
                r.flag = self.stocks_failed;
                r.t1 = "Couldn't load prices. Check your connection.".into();
                let green = self.accent(st, "green");
                let red = self.accent(st, "red");
                let up_tone = if material { tint(hexc(if dark { "#4ADE80" } else { "#15803D" }).unwrap_or_default(), self.role("primary"), 0.2) } else { green };
                let stocks: Vec<ui::DStock> = c
                    .stocks
                    .iter()
                    .take(rows)
                    .map(|sym| {
                        let q = self.quotes.get(sym);
                        let ch = q.map_or(0.0, view::change);
                        let up = ch >= 0.0;
                        let tone = if up { up_tone } else if material { self.role("error") } else { red };
                        let tone_text = if material {
                            if up { up_tone } else { self.role("onErrorContainer") }
                        } else {
                            hexc(match (up, dark) {
                                (true, true) => "#4ADE80",
                                (true, false) => "#15803D",
                                (false, true) => "#F87171",
                                (false, false) => "#B91C1C",
                            })
                            .unwrap_or_default()
                        };
                        let chip = if material && !up { self.role("errorContainer") } else { tone.with_alpha(if dark { 0.22 } else { 0.16 }) };
                        ui::DStock {
                            sym: sym.trim_start_matches('^').into(),
                            name: s(q.map_or("", |q| q.n.as_str())),
                            price: q.map_or("—".to_string(), |q| view::price(q.p)).into(),
                            change: q.map_or("…".to_string(), |_| view::change_text(ch)).into(),
                            has: q.is_some(),
                            tone,
                            tone_text,
                            chip,
                            spark: q.map(|q| view::spark(q, 100.0, 24.0)).unwrap_or_default().into(),
                        }
                    })
                    .collect();
                r.stocks = keep!(stocks, stocks);
            }
            _ => {}
        }
    }

    /// An app's icon for Screen Time (Apps.iconFor: a file, or a theme name)
    fn app_icon(&mut self, st: &State, src: &str) -> Option<slint::Image> {
        let path = if let Some(p) = src.strip_prefix("file://") {
            tessera_core::away::file(std::path::Path::new(p))
        } else if src.starts_with('/') {
            tessera_core::away::file(std::path::Path::new(src))
        } else {
            let name = src.trim_start_matches("image://icon/");
            st.shell.get::<Icons>().and_then(|i| i.path(&[name], &["application-x-executable"]))
        }?;
        let px = (18.0 * self.scale()).ceil() as u32 * 2;
        let w = self.win.as_ref()?;
        let t = w.ui.global::<ui::Theme>();
        let style = Style::from_settings(&st.shell.cfg, st.shell.look.material, st.shell.look.dark, rgb(t.get_accent()), (rgb(t.get_m3_primary_container()), rgb(t.get_m3_on_primary_container())));
        let key = format!("app:{}@{px}", path.display());
        match self.image(st, key.clone(), move || appicon::render(&path, px, &style, None)) {
            Some(i) => {
                self.last_icon.insert(key, i.clone());
                Some(i)
            }
            // (drawn again for a new look: the last one until it's there)
            None => self.last_icon.get(&key).cloned(),
        }
    }

    // ── What's read here, now and then ───────────────────────────────────

    fn kinds_shown(&self) -> HashSet<String> {
        let mut k = HashSet::new();
        for w in &self.list {
            if w.kind == "stack" {
                k.extend(self.stack_kinds(w));
            } else {
                k.insert(w.kind.clone());
            }
        }
        k
    }

    fn refresh_zones(&self, st: &State) {
        let c = Self::cfg(st);
        let zones: Vec<String> = c.cities.iter().take(4).map(|e| view::city(e).1).collect();
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || {
            let mut script = String::from("date '+here %H %M %z %j'; for z in \"$@\"; do echo \"$z $(TZ=$z date '+%H %M %z %j')\"; done");
            script.push('\n');
            let out = std::process::Command::new("sh").arg("-c").arg(script).arg("sh").args(&zones).output();
            if let Ok(o) = out {
                to(Box::new(M::Zones(view::zone_times(&String::from_utf8_lossy(&o.stdout)))));
            }
        });
    }

    fn refresh_stocks(&mut self, st: &State) {
        let c = Self::cfg(st);
        self.stocks_for = c.stocks.clone();
        let Some(script) = crate::util::asset("shell/assets/scripts/stocks.sh") else { return };
        let syms: Vec<String> = c.stocks.into_iter().take(6).collect();
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || {
            let out = std::process::Command::new("bash").arg(script).args(&syms).stderr(std::process::Stdio::null()).output();
            let quotes: Vec<view::Quote> = out.map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(view::quote).collect()).unwrap_or_default();
            let failed = quotes.is_empty();
            to(Box::new(M::Quotes(quotes, failed)));
        });
    }

    fn refresh_battery(&self, st: &State) {
        let Some(script) = crate::util::asset("shell/assets/scripts/battery-history.sh") else { return };
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || {
            let out = std::process::Command::new("bash").arg(script).stderr(std::process::Stdio::null()).output();
            to(Box::new(M::Battery(out.map(|o| view::battery_samples(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default())));
        });
    }

    fn refresh_folder(&self, st: &State) {
        // (one listing at a time: a folder on a drive that doesn't answer got
        // another waiting thread every 3 s)
        static LISTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if LISTING.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || {
            let list = files::list(&files::desktop_dir());
            LISTING.store(false, std::sync::atomic::Ordering::SeqCst);
            to(Box::new(M::Folder(list)));
        });
    }

    /// Every 5 minutes / 15 minutes: the slow readings, Smart Rotate, photos
    fn slow(&mut self, st: &mut State, first: bool) {
        let k = self.kinds_shown();
        if k.contains("batteryHistory") {
            self.refresh_battery(st);
        }
        let quarter = first || (crate::util::now_ms() / 300_000) % 3 == 0;
        if k.contains("stocks") && quarter {
            self.refresh_stocks(st);
        }
        if quarter && !first {
            let keys: Vec<String> = self.photos.keys().cloned().collect();
            for key in keys {
                // (one that wouldn't decode may have been replaced since)
                if let Some(p) = self.photos.get_mut(&key) {
                    p.bad.clear();
                }
                self.next_photo(&key);
            }
        }
        self.rotate(st);
    }

    fn next_photo(&mut self, key: &str) {
        let Some(p) = self.photos.get_mut(key) else { return };
        if p.list.len() < 2 {
            return;
        }
        let n = pick(&format!("{key}{}", crate::util::now_ms()), p.list.len());
        let next = p.list[n].clone();
        let front = format!("photo:{}@", p.front());
        let there = self.images.keys().any(|k| k.starts_with(&front));
        p.turn(next, there);
    }

    // ── Smart Stacks ─────────────────────────────────────────────────────

    /// What matters now (StackWidget.relevant)
    fn relevant(&self, kinds: &[String]) -> Option<String> {
        let has = |k: &str| kinds.iter().any(|x| x == k);
        if self.feed.media.playing && has("nowPlaying") {
            return Some("nowPlaying".into());
        }
        let now = crate::util::now_ms();
        if let Some(e) = self.feed.upcoming.first() {
            if !e.all_day && e.start - now < 30 * 60_000 && has("calendar") {
                return Some("calendar".into());
            }
        }
        if self.feed.power.on_battery && self.feed.power.level < 0.2 && has("batteries") {
            return Some("batteries".into());
        }
        None
    }

    fn rotate(&mut self, st: &State) {
        if !Self::cfg(st).smart_rotate || crate::util::now_ms() - self.manual_at < 15 * 60_000 {
            return;
        }
        let keys = self.keys();
        for (i, w) in self.list.clone().iter().enumerate() {
            if w.kind != "stack" {
                continue;
            }
            let kinds = self.stack_kinds(w);
            if let Some(r) = self.relevant(&kinds) {
                if let Some(n) = kinds.iter().position(|k| *k == r) {
                    self.go(&keys[i], n, kinds.len());
                }
            }
        }
    }

    fn go(&mut self, key: &str, n: usize, len: usize) {
        if len == 0 {
            return;
        }
        let cur = self.stack_at.get(key).copied().unwrap_or(0);
        if n == cur {
            return;
        }
        self.stack_dir.insert(key.into(), if n > cur { 1 } else { -1 });
        self.stack_at.insert(key.into(), n % len);
    }

    // ── What a widget's control did ──────────────────────────────────────

    fn act(&mut self, st: &mut State, i: usize, what: &str, arg: &str) {
        let Some(w) = self.placed.get(i).cloned() else { return };
        let key = self.keys().get(i).cloned().unwrap_or_default();
        match what {
            "day" => {
                let now = crate::util::now_ms();
                let (today, _, _) = view::local(now);
                let d: i64 = arg.parse().unwrap_or(today.2);
                let cur = self.cal_day.get(&key).copied().unwrap_or(today);
                let pick = (today.0, today.1, d);
                // a second click on the chosen date goes back to today
                self.cal_day.insert(key, if cur == pick && pick != today { today } else { pick });
            }
            "calendar" => ask("calendar", vec![]),
            "screentimeOn" => shell::ask("panels.openSettings", json!(["screentime"])),
            "today" => ask("today", vec![json!(false)]),
            "tick" => {
                // (ticked at once here; the shell's list follows)
                if let Some(t) = self.feed.todos.iter_mut().find(|t| t.key == arg) {
                    t.done = !t.done;
                    self.ticked.insert(arg.to_string(), (t.done, crate::util::now_ms()));
                }
                ask("todo", vec![json!(arg)]);
            }
            "add" => ask("todoAdd", vec![json!(arg)]),
            "media" => ask("media", vec![json!(arg)]),
            "shortcut" => {
                // (logged: the tester's check that the tile's click arrived)
                eprintln!("tessera-ui: desktop shortcut {arg:?}");
                ask("shortcut", vec![json!(arg)]);
            }
            "photo" => self.next_photo(&key),
            "clip" => {
                let id = self.clip_id(&w, &key);
                self.clip_tap(st, &id, &w.size, arg);
                return;
            }
            "note" => {
                let id = w.id.clone();
                self.feed.notes.insert(id.clone(), arg.to_string());
                self.note_pending.insert(id, arg.to_string());
                let to = st.shell.sender(NAME);
                self.note_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(500), move || to(Box::new(M::SaveNote)));
                return; // (no redraw: the field has it)
            }
            "stack" | "scroll" => {
                let kinds = self.stack_kinds(&w);
                let cur = self.stack_at.get(&key).copied().unwrap_or(0);
                let n = if what == "stack" { arg.parse().unwrap_or(0) } else { (cur as i64 + arg.parse::<i64>().unwrap_or(1)).rem_euclid(kinds.len().max(1) as i64) as usize };
                self.go(&key, n, kinds.len());
                self.manual_at = crate::util::now_ms();
            }
            "remove" => self.save(grid::remove(&self.list, i)),
            _ => {}
        }
        self.after_layout(st);
    }

    // ── Web clips (clip.rs) ──────────────────────────────────────────────

    /// The id a web clip's options and pictures go by: its own, or in a
    /// stack the stack's with "-webClip"
    fn clip_id(&self, w: &W, _key: &str) -> String {
        if w.kind == "stack" { format!("{}-webClip", w.id) } else { w.id.clone() }
    }

    /// The clips showing now: each one's renderer running, the rest
    /// stopped (none while battery saver is on or the desktop isn't up)
    fn clips_sync(&mut self, st: &State) {
        let mut want: HashMap<String, Vec<String>> = HashMap::new();
        let up = self.win.as_ref().is_some_and(|w| w.surface.mapped.get());
        let keys = self.keys();
        let mut on_desktop: Vec<String> = Vec::new();
        for (i, w) in self.placed.clone().iter().enumerate() {
            let shows = if w.kind == "webClip" {
                true
            } else if w.kind == "stack" {
                let kinds = self.stack_kinds(w);
                let at = keys.get(i).and_then(|k| self.stack_at.get(k)).copied().unwrap_or(0).min(kinds.len().saturating_sub(1));
                // (turned away for now: its picture stays for when it's back)
                if kinds.iter().any(|k| k == "webClip") {
                    on_desktop.push(self.clip_id(w, ""));
                }
                kinds.get(at).is_some_and(|k| k == "webClip")
            } else {
                false
            };
            if !shows {
                continue;
            }
            let id = self.clip_id(w, "");
            on_desktop.push(id.clone());
            let Some(c) = clip::ClipCfg::read(&clip::cfg_value(&st.shell.cfg, &id)) else { continue };
            let (pw, ph) = grid::pixel_size(&w.size);
            want.insert(id.clone(), clip::render_args(&c, &clip::dir(&id), pw, ph));
        }
        if !up || tessera_core::saver::on() {
            want.clear();
        }
        let to = st.shell.sender(NAME);
        let send = move |id: String, gen: u64, ev: clip::Event| to(Box::new(M::Clip(id, gen, ev)));
        self.clips.sync(&want, &send);
        self.clips.keep_only(&on_desktop);
    }

    /// A click on a clip at "fx,fy" (fractions of the widget): the link
    /// under it, else the page (and with no page yet, its options)
    fn clip_tap(&mut self, _st: &State, id: &str, size: &str, at: &str) {
        let Some(c) = clip::ClipCfg::read(&clip::cfg_value(&_st.shell.cfg, id)) else {
            ask("options", vec![json!(format!("webClip:{id}"))]);
            return;
        };
        let mut f = at.split(',').map(|v| v.trim().parse::<f32>().unwrap_or(0.0));
        let (fx, fy) = (f.next().unwrap_or(0.0), f.next().unwrap_or(0.0));
        let (bw, bh) = grid::pixel_size(size);
        let target = self.clips.shots.get(id).filter(|_| self.clips.failed.get(id) != Some(&true)).and_then(|s| {
            let (x, y) = clip::tap_on_picture(fx, fy, bw, bh, s.size.0, s.size.1);
            clip::link_at(&s.links, x, y).map(|l| l.href.clone())
        });
        tessera_core::weblink::open(&target.unwrap_or(c.url));
    }

    fn after_layout(&mut self, st: &mut State) {
        self.place_icons(st);
        self.update(st);
    }

    /// The notes typed in, sent to the host now
    fn flush_notes(&mut self) {
        for (id, text) in std::mem::take(&mut self.note_pending) {
            ask("note", vec![json!(id), json!(text)]);
        }
    }

    fn drag(&mut self, st: &mut State, i: usize, x: f32, y: f32, on: bool) {
        let Some(g) = self.grid else { return };
        if on {
            // (a widget removed meanwhile: the drag's index is gone)
            let Some(size) = self.placed.get(i).map(|w| w.size.clone()) else { return };
            self.live = Some((i, x, y));
            let (c, r) = Grid::cell_at(x, y);
            self.ghost = g.nearest_free(&self.placed, c, r, &size, Some(i)).map(|(c, r)| (c, r, size.clone()));
        } else {
            self.live = None;
            self.ghost = None;
            // (the placed layout is what you see: moving saves that)
            let base = self.placed.clone();
            match g.move_to(&base, i, x, y) {
                Some(l) => self.save(l),
                None => {}
            }
            self.after_layout(st);
            return;
        }
        self.update(st);
    }

    fn add(&mut self, st: &mut State, kind: &str, size: &str) {
        let Some(g) = self.grid else { return };
        let Some(def) = grid::kind(kind) else { return };
        let size = if def.sizes.contains(&size) { size } else { def.sizes[0] };
        let id = if def.own_id { grid::new_id(crate::util::now_ms() as u64 ^ self.list.len() as u64) } else { String::new() };
        match g.add(&self.placed, kind, size, &id) {
            Some(l) => self.save(l),
            None => ask("noRoom", vec![]),
        }
        self.after_layout(st);
    }

    // ── Files ────────────────────────────────────────────────────────────

    fn icon(&mut self, st: &mut State, i: usize, what: &str, x: f32, y: f32) {
        let Some(it) = self.items.get(i).cloned() else { return };
        match what {
            "click" => {
                if it.is_stack() {
                    self.open_stack = if self.open_stack == it.key { String::new() } else { it.key.clone() };
                } else {
                    self.selected = it.key.clone();
                }
            }
            "grab" => self.selected = it.key.clone(),
            "open" => {
                if !it.is_stack() {
                    ask("open", vec![json!(it.path)]);
                }
            }
            "menu" => {
                self.selected = it.key.clone();
                let rows = self.file_menu(st, &it);
                self.open_menu(st, rows, x, y);
            }
            "drop" => {
                let g = self.grid.unwrap_or(Grid { cols: 1, rows: 1 });
                let c = Self::cfg(st);
                if let Some(lines) = grid::move_icon(&it.key, x, y, &self.spots, &grid::blocked(&self.placed), g.cols * 2, g.rows * 2, &c.positions, &self.items) {
                    // (shown at once; the config change confirms it)
                    if let Some((cc, rr)) = lines.last().and_then(|l| {
                        let f: Vec<&str> = l.split('\t').collect();
                        Some((f.get(1)?.parse().ok()?, f.get(2)?.parse().ok()?))
                    }) {
                        self.spots.insert(it.key.clone(), (cc, rr));
                    }
                    write_cfg("desktop", "iconPositions", json!(lines));
                }
            }
            _ => {}
        }
        self.update(st);
    }

    fn file_menu(&self, st: &State, it: &IconItem) -> Vec<Row> {
        if it.is_stack() {
            let n = it.stack.len();
            return vec![
                row(format!("Open {}", it.name), Act::OpenStack(it.key.clone())),
                row(format!("Share {n} {}", if n == 1 { "file…" } else { "files…" }), Act::Share(it.stack.iter().map(|e| e.path.clone()).collect())),
                sep(),
                check(true, "Use stacks", Act::UseStacks(false)),
            ];
        }
        let _ = st;
        let p = it.path.clone();
        vec![
            row("Open", Act::Open(p.clone())),
            row("Quick Preview", Act::QuickLook(p.clone())),
            row("Share…", Act::Share(vec![p.clone()])),
            row("Show in Files", Act::Reveal(p.clone())),
            row("Copy path", Act::CopyPath(p.clone())),
            sep(),
            Row { danger: true, ..row("Move to Trash", Act::Trash(p)) },
        ]
    }

    // ── The right-click menus ────────────────────────────────────────────

    fn widget_menu(&self, st: &State, i: usize) -> Vec<Row> {
        let c = Self::cfg(st);
        let mut rows = Vec::new();
        let Some(w) = self.placed.get(i) else { return rows };
        let def = grid::kind(&w.kind);
        for s in def.map_or(&[][..], |d| d.sizes) {
            rows.push(Row { enabled: *s != w.size, ..check(*s == w.size, grid::size_name(s), Act::Resize(i, s)) });
        }
        // its own items
        let inner = if w.kind == "stack" {
            let keys = self.keys();
            let kinds = self.stack_kinds(w);
            kinds.get(self.stack_at.get(&keys[i]).copied().unwrap_or(0)).cloned().unwrap_or_default()
        } else {
            w.kind.clone()
        };
        let id = if w.kind == "stack" { format!("{}-{inner}", w.id) } else { w.id.clone() };
        match inner.as_str() {
            "today" => {
                rows.push(sep());
                rows.push(row("Today options…", Act::TodayOptions));
            }
            "shortcuts" => {
                let chosen: Vec<String> = self.feed.shortcut_buttons.get(&id).cloned().unwrap_or_else(|| feed::SHORTCUT_DEFAULTS.iter().map(|s| s.to_string()).collect());
                rows.push(sep());
                for a in &self.feed.actions {
                    rows.push(check(chosen.contains(&a.title), tessera_core::rank::shown(a.title.trim_end_matches('…')), Act::Button(id.clone(), a.title.clone())));
                }
            }
            _ => {}
        }
        if w.kind == "stack" {
            let on: Vec<String> = self.feed.stacks.get(&w.id).cloned().unwrap_or_else(|| feed::STACK_DEFAULTS.iter().map(|s| s.to_string()).collect());
            rows.push(sep());
            for k in grid::KINDS.iter().filter(|k| k.id != "stack" && k.id != "notes" && k.sizes.contains(&w.size.as_str())) {
                rows.push(check(on.iter().any(|x| x == k.id), k.label, Act::StackKind(w.id.clone(), k.id.to_string())));
            }
            rows.push(sep());
            rows.push(check(c.smart_rotate, "Smart rotate", Act::SmartRotate));
        }
        if inner == "webClip" {
            rows.push(sep());
            rows.push(row("Web clip options…", Act::WidgetOptions(format!("webClip:{id}"), i)));
            if clip::ClipCfg::read(&clip::cfg_value(&st.shell.cfg, &id)).is_some() {
                rows.push(row("Refresh now", Act::ClipRefresh(id.clone())));
                rows.push(row("Open page", Act::ClipOpen(id.clone())));
            }
        }
        if ["photos", "worldClock", "stocks", "stack", "system"].contains(&w.kind.as_str()) {
            rows.push(sep());
            rows.push(row("Widget options…", Act::WidgetOptions(w.kind.clone(), i)));
        }
        rows.push(sep());
        rows.push(row("Edit widgets…", Act::EditWidgets));
        rows.push(Row { danger: true, ..row("Remove widget", Act::Remove(i)) });
        rows
    }

    fn desktop_menu(st: &State) -> Vec<Row> {
        let c = Self::cfg(st);
        vec![
            row("Edit widgets…", Act::EditWidgets),
            row("Change wallpaper…", Act::Wallpaper),
            sep(),
            check(c.use_stacks, "Use stacks", Act::UseStacks(!c.use_stacks)),
            check(c.icons, "Show files on desktop", Act::ShowFiles),
            sep(),
            row("Desktop settings…", Act::Settings),
        ]
    }

    fn open_menu(&mut self, st: &mut State, rows: Vec<Row>, x: f32, y: f32) {
        let Some(win) = &self.win else { return };
        let output = win.output.clone();
        if self.menu.is_none() {
            let Some(wl) = st.output_named(&output) else { return };
            let surface = st.prepare_surface(Spec {
                layer: Layer::Overlay,
                namespace: MENU_NS,
                output: Some((&wl, &output)),
                anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                size: (0, 0),
                exclusive: -1,
                keyboard: KeyboardInteractivity::Exclusive,
                margin_left: 0,
            });
            let ui = ui::DeskMenu::new().expect("DeskMenu");
            st.shell.apply_theme(&ui.global::<ui::Theme>());
            ui.global::<ui::Symbols>().on_of(|g| crate::icons::symbol(&g).into());
            let to = st.shell.sender(NAME);
            let (t2, t3) = (to.clone(), to.clone());
            ui.on_chosen(move |i| to(Box::new(M::MenuChosen(i))));
            ui.on_dismissed(move || t2(Box::new(M::MenuDismissed)));
            ui.on_closed(move || t3(Box::new(M::MenuClosed)));
            ui.show().expect("show desktop menu");
            let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
            let ui_rows = Rows::new();
            ui.set_rows(ui_rows.model());
            self.menu = Some(MenuWin { surface, ui, a11y, open: false, rows: Vec::new(), ui_rows, glass_sent: String::new() });
        }
        let mw = self.menu.as_mut().unwrap();
        // (still going back to where it last was: out of the pointer anew)
        if !mw.open && (mw.ui.get_point_x(), mw.ui.get_point_y()) != (x, y) {
            mw.ui.set_cut(true);
            mw.ui.get_t();
            mw.ui.set_cut(false);
        }
        let ui_rows: Vec<ui::DeskMenuRow> = rows.iter().map(|r| ui::DeskMenuRow { text: r.text.as_str().into(), enabled: r.enabled, danger: r.danger, separator: r.act.is_none(), checked: r.tick == Some(true) }).collect();
        mw.ui_rows.set(ui_rows);
        let ticks = rows.iter().any(|r| r.tick.is_some());
        mw.ui.set_ticks(ticks);
        // (ContextMenu.qml: about 7.5 px a character, at least 200)
        let widest = rows.iter().map(|r| r.text.chars().count()).max().unwrap_or(0);
        mw.ui.set_menu_width((widest as f32 * 7.5 + if ticks { 54.0 } else { 40.0 }).max(200.0));
        mw.ui.set_point_x(x);
        mw.ui.set_point_y(y);
        mw.ui.set_glass_plugin(st.shell.plugin && !st.shell.look.material);
        mw.rows = rows;
        // (takes the whole screen's clicks and the keyboard while open)
        st.set_input_region(&mw.surface, None);
        mw.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        mw.surface.show(0, 0);
        mw.open = true;
        mw.ui.set_shown(true);
        mw.ui.invoke_open();
    }

    /// Close the menu: click-through on the loop's next turn (M::MenuClosed:
    /// the overlay must never stay up over the desktop, taking clicks), while
    /// it goes back to the pointer (Material's is gone at once)
    fn close_menu(&mut self, st: &State) {
        if let Some(mw) = &mut self.menu {
            if mw.open {
                mw.open = false;
                mw.ui.set_shown(false);
                let to = st.shell.sender(NAME);
                self.menu_timer.start(slint::TimerMode::SingleShot, Duration::ZERO, move || to(Box::new(M::MenuClosed)));
            }
        }
    }

    fn menu_chosen(&mut self, st: &mut State, i: i32) {
        let Some(act) = self.menu.as_ref().filter(|m| m.open).and_then(|m| m.rows.get(i as usize)).and_then(|r| r.act.clone()) else { return };
        self.close_menu(st);
        let c = Self::cfg(st);
        match act {
            Act::Resize(i, s) => {
                if let Some(g) = self.grid {
                    if let Some(l) = g.resize(&self.placed, i, s) {
                        self.save(l);
                    }
                }
            }
            Act::StackKind(id, kind) => {
                let mut on: Vec<String> = self.feed.stacks.get(&id).cloned().unwrap_or_else(|| feed::STACK_DEFAULTS.iter().map(|s| s.to_string()).collect());
                if on.contains(&kind) {
                    on.retain(|k| *k != kind);
                } else {
                    on.push(kind);
                }
                self.feed.stacks.insert(id.clone(), on.clone());
                ask("stacks", vec![json!(id), json!(on)]);
            }
            Act::SmartRotate => write_cfg("desktop", "smartRotate", json!(!c.smart_rotate)),
            Act::Button(id, title) => {
                let mut l: Vec<String> = self.feed.shortcut_buttons.get(&id).cloned().unwrap_or_else(|| feed::SHORTCUT_DEFAULTS.iter().map(|s| s.to_string()).collect());
                if l.contains(&title) {
                    l.retain(|t| *t != title);
                } else {
                    l.push(title);
                }
                self.feed.shortcut_buttons.insert(id.clone(), l.clone());
                ask("buttons", vec![json!(id), json!(l)]);
            }
            Act::TodayOptions => ask("today", vec![json!(true)]),
            Act::WidgetOptions(k, i) => {
                // (the dialog grows out of the widget)
                if let (Some(p), Some(w)) = (self.placed.get(i), &self.win) {
                    let ((x, y), (pw, ph)) = (Grid::home(p.col, p.row), grid::pixel_size(&p.size));
                    st.shell.sender(options::OPT_NAME)(Box::new(options::From { output: w.output.clone(), rect: [x, y, pw, ph, 36.0] }));
                }
                ask("options", vec![json!(k)]);
            }
            Act::EditWidgets => ask("edit", vec![]),
            Act::Remove(i) => self.save(grid::remove(&self.list, i)),
            Act::Wallpaper => ask("show", vec![json!("wallpaper")]),
            Act::UseStacks(on) => write_cfg("desktop", "useStacks", json!(on)),
            Act::ShowFiles => write_cfg("desktop", "icons", json!(!c.icons)),
            Act::Settings => shell::ask("panels.openSettings", json!(["desktop"])),
            Act::Open(p) => ask("open", vec![json!(p)]),
            Act::QuickLook(p) => {
                // (it grows out of the file's icon)
                if let (Some([x, y, w, h]), Some(win)) = (self.file_box(&p), &self.win) {
                    st.shell.sender("quicklook")(Box::new(json!({"quickLookFrom": [x, y, w, h, 10.0], "path": p, "output": win.output})));
                }
                ask("quickLook", vec![json!(p)]);
            }
            Act::Share(ps) => ask("share", vec![json!(ps)]),
            Act::Reveal(p) => ask("reveal", vec![json!(p)]),
            Act::CopyPath(p) => crate::util::pipe_to(&["wl-copy"], p.into_bytes()),
            Act::Trash(p) => {
                files::trash(&p);
                ask("sound", vec![json!("trash")]);
            }
            Act::OpenStack(k) => self.open_stack = k,
            Act::ClipRefresh(id) => self.clips.refresh(&id),
            Act::ClipOpen(id) => {
                if let Some(c) = clip::ClipCfg::read(&clip::cfg_value(&st.shell.cfg, &id)) {
                    tessera_core::weblink::open(&c.url);
                }
            }
        }
        self.after_layout(st);
    }

    fn apply_theme(&mut self, st: &State) {
        if let Some(w) = &mut self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.glass_sent.clear();
        }
        if let Some(m) = &mut self.menu {
            st.shell.apply_theme(&m.ui.global::<ui::Theme>());
            m.glass_sent.clear();
        }
        self.colors(st);
        // (icons drawn in the old look's style)
        self.images.retain(|k, _| !k.starts_with("app:"));
    }

    fn start_timers(&mut self, st: &State) {
        let to = st.shell.sender(NAME);
        let t = to.clone();
        // (one second for the clocks, the folder and the system widget's
        // sample: two timers of a second each woke the loop twice, 17 Nov)
        self.tick.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || t(Box::new(M::Tick)));
        self.slow_timer.start(slint::TimerMode::Repeated, Duration::from_secs(300), move || to(Box::new(M::Slow)));
    }

    fn ensure(&mut self, st: &mut State) {
        let Some((o, n)) = self.primary(st) else {
            self.unmake(st);
            return;
        };
        if self.win.as_ref().is_some_and(|w| w.output != n) {
            self.unmake(st);
        }
        if self.win.is_none() {
            self.make(st, &o, &n);
            self.read_layout(st);
            self.place_icons(st);
            self.update(st);
        }
    }
}

/// A random-ish pick (no rand crate): from a key and the time
fn pick(key: &str, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let mut h: u64 = 1469598103934665603 ^ crate::util::now_ms() as u64;
    for b in key.bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    (h % n as u64) as usize
}

/// A Material shape's outline: cookie12 (the clock's twelve scallops) here,
/// the rest from surfaces::shapes
fn view_shape(name: &str) -> String {
    if name != "cookie12" {
        return crate::surfaces::shapes::outline(name);
    }
    let mut d = String::new();
    for i in 0..=240 {
        let t = i as f64 / 240.0 * std::f64::consts::TAU;
        let rr = 47.0 * (1.0 + 0.045 * (12.0 * t).cos());
        let (x, y) = (50.0 + rr * (t - std::f64::consts::FRAC_PI_2).cos(), 50.0 + rr * (t - std::f64::consts::FRAC_PI_2).sin());
        d += &format!("{}{x:.2} {y:.2} ", if i == 0 { "M " } else { "L " });
    }
    d + "Z"
}

/// A clock face's hands (angles that only ever grow, so a hand never runs
/// backward over 12)
/// The hands' angles (hour, minute) for h:m at `now`: they only go forward,
/// past the zone's own midnight and past UTC's. (Counted by UTC's day with
/// the local time, they spun back a whole day at midnight and forward again
/// at UTC's, 5:30 in India.) Counted from `day0`, a day (since 1970) near
/// now: from 1970 the angles are so large that an f32 moves the minute hand
/// 16° at a time
fn clock_angles(h: i64, m: i64, now: i64, day0: i64) -> (f32, f32) {
    let utc = now.div_euclid(60_000);
    // the zone's distance from UTC, the same all day long (a time read a
    // few minutes ago, the world clocks', still counts as the same day)
    let zone = (h * 60 + m - utc.rem_euclid(1440) + 727).rem_euclid(1440) - 727;
    let mins = (utc + zone - day0 * 1440) as f32;
    (mins * 0.5, mins * 6.0)
}

fn clock(h: i64, m: i64, name: String, sub: String, now: i64) -> ui::DClock {
    static DAY0: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let (angle_h, angle_m) = clock_angles(h, m, now, *DAY0.get_or_init(|| now.div_euclid(86_400_000)));
    ui::DClock { angle_h, angle_m, night: !(6..18).contains(&h), name: name.into(), sub: sub.into() }
}

/// Album art: a file, or fetched (http)
fn art(url: &str, px: u32) -> Option<Pixels> {
    if let Some(p) = url.strip_prefix("file://") {
        return files::thumbnail(&percent_decode(p), px);
    }
    if url.starts_with("http") {
        // (any app on the session bus can publish an artUrl: web only, at
        // most 10 MB, and decoded within limits)
        let out = std::process::Command::new("curl")
            .args(["-sfL", "--max-time", "8", "--max-filesize", "10M", "--proto", "=http,https", "--proto-redir", "=http,https", url])
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if out.stdout.len() > 10 << 20 {
            return None;
        }
        let mut reader = image::ImageReader::new(std::io::Cursor::new(&out.stdout)).with_guessed_format().ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 << 20);
        reader.limits(limits);
        let img = reader.decode().ok()?.thumbnail(px, px).to_rgba8();
        let (w, h) = img.dimensions();
        return Some(slint::SharedPixelBuffer::clone_from_slice(img.as_raw(), w, h));
    }
    None
}

/// A name cut in its middle to `max` characters (Text.ElideMiddle: Slint
/// only cuts the end, so the cut is made here)
pub fn elide_middle(name: &str, max: usize) -> String {
    let n = name.chars().count();
    if n <= max || max < 3 {
        return name.to_string();
    }
    let head = (max - 1) / 2;
    let tail = max - 1 - head;
    let start: String = name.chars().take(head).collect();
    let end: String = name.chars().skip(n - tail).collect();
    format!("{start}…{end}")
}

/// The middle `side` × `side` of a picture
fn square(p: &Pixels, side: u32) -> Pixels {
    let (w, h) = (p.width(), p.height());
    let (x0, y0) = ((w - side) / 2, (h - side) / 2);
    let src = p.as_slice();
    let mut out = Pixels::new(side, side);
    for (i, px) in out.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (x0 + i as u32 % side, y0 + i as u32 / side);
        *px = src[(y * w + x) as usize];
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // (bytes, not str: "%4é" cut inside the é and panicked)
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A model's rows made these, changing only what changed
fn sync<T: Clone + PartialEq + 'static>(m: &VecModel<T>, rows: Vec<T>) {
    for (i, r) in rows.iter().enumerate() {
        if i < m.row_count() {
            if m.row_data(i).as_ref() != Some(r) {
                m.set_row_data(i, r.clone());
            }
        } else {
            m.push(r.clone());
        }
    }
    while m.row_count() > rows.len() {
        m.remove(m.row_count() - 1);
    }
}

/// The weather's day in a line: where the medium widget's hours go when
/// none came (#263)
fn weather_day_line(rain_chance: i64) -> String {
    if rain_chance > 0 {
        format!("{}% chance of rain today", rain_chance.min(100))
    } else {
        "No rain expected today".to_string()
    }
}

/// Overview is open on this screen (or on the focused one, no screen
/// named): its strip lies over the top of the desktop, so the widgets and
/// files step back rather than show a slice under its edge (#170)
fn steps_back(open: &str, screen: &str, output: &str) -> bool {
    open == "overview" && (screen.is_empty() || screen == output)
}

/// Which display gets the widgets and files (desktop.screen, #501), from
/// the connected outputs (name, layout position):
/// - a connector name: that display while it's connected;
/// - "primary" (and a chosen one unplugged): the display at the layout's
///   0,0 (the top-left one, where the compositor puts the first), not
///   whichever the compositor happened to announce first; one already
///   showing them keeps them when several claim 0,0 or none does; else
///   the first listed
fn desktop_screen(choice: &str, outputs: &[(String, (i32, i32))], current: Option<&str>) -> Option<String> {
    if choice != "primary" && !choice.is_empty() && outputs.iter().any(|(n, _)| n == choice) {
        return Some(choice.to_string());
    }
    let at_origin: Vec<&String> = outputs.iter().filter(|(_, p)| *p == (0, 0)).map(|(n, _)| n).collect();
    let still = |c: &str| outputs.iter().any(|(n, _)| n == c);
    if let Some(c) = current.filter(|c| at_origin.iter().any(|n| n == c) || (at_origin.is_empty() && still(*c))) {
        return Some(c.to_string());
    }
    at_origin.first().map(|n| n.to_string()).or_else(|| outputs.first().map(|(n, _)| n.clone()))
}

#[cfg(test)]
mod screen_tests {
    use super::desktop_screen;

    fn outs(list: &[(&str, (i32, i32))]) -> Vec<(String, (i32, i32))> {
        list.iter().map(|(n, p)| (n.to_string(), *p)).collect()
    }

    #[test]
    fn primary_is_the_display_at_the_origin_not_the_first_listed() {
        // the external screen announced first, the laptop at 0,0
        let o = outs(&[("DP-1", (1920, 0)), ("eDP-1", (0, 0))]);
        assert_eq!(desktop_screen("primary", &o, None).as_deref(), Some("eDP-1"));
        assert_eq!(desktop_screen("", &o, None).as_deref(), Some("eDP-1"));
        // (and stays there whatever was showing them before)
        assert_eq!(desktop_screen("primary", &o, Some("DP-1")).as_deref(), Some("eDP-1"));
    }

    #[test]
    fn a_chosen_display_while_connected_else_primary() {
        let o = outs(&[("eDP-1", (0, 0)), ("HDMI-A-1", (1920, 0))]);
        assert_eq!(desktop_screen("HDMI-A-1", &o, Some("eDP-1")).as_deref(), Some("HDMI-A-1"));
        // unplugged: back to primary
        let only = outs(&[("eDP-1", (0, 0))]);
        assert_eq!(desktop_screen("HDMI-A-1", &only, Some("HDMI-A-1")).as_deref(), Some("eDP-1"));
    }

    #[test]
    fn no_clear_origin_keeps_the_current_one() {
        // nobody at 0,0 (a layout moved off it): the one showing them stays
        let o = outs(&[("DP-1", (0, 100)), ("DP-2", (2560, 100))]);
        assert_eq!(desktop_screen("primary", &o, Some("DP-2")).as_deref(), Some("DP-2"));
        assert_eq!(desktop_screen("primary", &o, None).as_deref(), Some("DP-1"));
        // the current one gone: the first listed
        assert_eq!(desktop_screen("primary", &o, Some("HDMI-A-1")).as_deref(), Some("DP-1"));
        // several at 0,0 (mirrored): the current one if it's one of them
        let m = outs(&[("DP-1", (0, 0)), ("DP-2", (0, 0))]);
        assert_eq!(desktop_screen("primary", &m, Some("DP-2")).as_deref(), Some("DP-2"));
        assert_eq!(desktop_screen("primary", &m, None).as_deref(), Some("DP-1"));
        // nothing connected: nowhere
        assert_eq!(desktop_screen("primary", &[], Some("DP-1")), None);
    }
}

#[cfg(test)]
mod step_back_tests {
    #[test]
    fn only_overview_on_this_screen() {
        assert!(super::steps_back("overview", "eDP-1", "eDP-1"));
        assert!(super::steps_back("overview", "", "eDP-1"));
        assert!(!super::steps_back("overview", "HDMI-A-1", "eDP-1"));
        assert!(!super::steps_back("spotlight", "eDP-1", "eDP-1"));
        assert!(!super::steps_back("", "", "eDP-1"));
    }

    #[test]
    fn the_weathers_day_line() {
        assert_eq!(super::weather_day_line(40), "40% chance of rain today");
        assert_eq!(super::weather_day_line(0), "No rain expected today");
        assert_eq!(super::weather_day_line(250), "100% chance of rain today");
    }
}

impl Part for Desktop {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        st.shell.want("icons");
        self.start_timers(st);
        self.minute = -1;
        self.wall_ink.check(&st.shell.cfg, st.shell.look.material, &st.tx, true);
    }

    fn output_added(&mut self, st: &mut State, _output: &WlOutput, _name: &str) {
        let had = self.win.is_some();
        self.ensure(st);
        if !had && self.win.is_some() {
            self.refresh_folder(st);
            self.refresh_zones(st);
            self.slow(st, true);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        self.gallery_output_gone(st, name);
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            self.unmake(st);
        }
        self.ensure(st);
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        if look {
            self.apply_theme(st);
            self.gallery_theme(st);
        }
        let before = (self.stocks_for.clone(), Self::cfg(st).cities);
        self.read_layout(st);
        self.photos.retain(|_, p| !p.list.is_empty() || !p.bad.is_empty());
        let c = Self::cfg(st);
        if c.stocks != before.0 && self.kinds_shown().contains("stocks") {
            self.refresh_stocks(st);
        }
        self.refresh_zones(st);
        self.wall_ink.check(&st.shell.cfg, st.shell.look.material, &st.tx, true);
        self.after_layout(st);
        // (desktop.screen changed: the widgets and files move to that display)
        let had = self.win.as_ref().map(|w| w.output.clone());
        self.ensure(st);
        if self.win.as_ref().map(|w| w.output.clone()) != had && self.win.is_some() {
            self.refresh_folder(st);
            self.refresh_zones(st);
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        self.apply_theme(st);
        self.gallery_theme(st);
        self.update(st);
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        if what == TypeId::of::<Icons>() {
            // (the drawn icons stay: their keys are their files, so an icon the
            // new index finds elsewhere is simply drawn anew. Dropping them all
            // left the desktop's files as bare labels until every one was
            // drawn again, which takes seconds when the index is rebuilt while
            // a panel opens and keeps the renderers busy)
            self.update(st);
        } else if what == TypeId::of::<tessera_core::services::wallpaper::WallTop>() {
            // (the wallpaper measured: the icons' names take their ink)
            if self.win.is_some() && Self::cfg(st).icons {
                self.update(st);
            }
        } else if what == TypeId::of::<tessera_core::services::bridge::ShellState>() {
            // Overview open here: the widgets and files step back (#170)
            let Some(s) = st.shell.get::<tessera_core::services::bridge::ShellState>() else { return };
            if let Some(w) = &self.win {
                w.ui.set_stepped_back(steps_back(s.str("open"), s.str("screen"), &w.output));
            }
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // From the shell (stdin): the feed, and widgets the gallery added
        let msg = match msg.downcast::<Value>() {
            Ok(v) => {
                if let Some(mut f) = Feed::from(&v["feed"]) {
                    let editing_was = self.feed.editing;
                    // (a note being typed keeps its text: the feed's is older)
                    for (id, text) in &self.note_pending {
                        f.notes.insert(id.clone(), text.clone());
                    }
                    hold_ticks(&mut self.ticked, &mut f.todos, crate::util::now_ms());
                    self.feed = f;
                    if !self.feed.editing && editing_was {
                        self.ghost = None;
                    }
                    self.rotate(st);
                    self.update(st);
                }
                // Lock and unlock (LockFx, from the host's lock bridge): set
                // back, settled over ms, or at rest
                if let Some(step) = v["settle"].as_str() {
                    if let Some(w) = &self.win {
                        let ms = v["ms"].as_i64().unwrap_or(0).max(0);
                        w.ui.set_fx_zoom(v["zoom"].as_bool().unwrap_or(true));
                        match step {
                            "prepare" => {
                                w.ui.set_fx_ms(0);
                                w.ui.set_fx_to(0.0);
                            }
                            "reveal" => {
                                // (the time it took to get here is already gone)
                                let late = v["at"].as_i64().map_or(0, |at| (crate::util::now_ms() - at).clamp(0, ms));
                                w.ui.set_fx_ms(ms - late);
                                w.ui.set_fx_to(1.0);
                            }
                            _ => {
                                w.ui.set_fx_ms(0);
                                w.ui.set_fx_to(1.0);
                            }
                        }
                        w.ui.window().request_redraw();
                    }
                }
                if let Some(a) = v["add"].as_array() {
                    let (k, s) = (a.first().and_then(|x| x.as_str()).unwrap_or(""), a.get(1).and_then(|x| x.as_str()).unwrap_or("s"));
                    self.add(st, k, s);
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Act(i, a, b) => self.act(st, i.max(0) as usize, &a, &b),
            M::Drag(i, x, y, on) => self.drag(st, i.max(0) as usize, x, y, on),
            M::Menu(i, x, y) => {
                let rows = if i >= 0 { self.widget_menu(st, i as usize) } else { Self::desktop_menu(st) };
                self.open_menu(st, rows, x, y);
            }
            M::Bare => {
                self.selected.clear();
                self.open_stack.clear();
                let editing = self.feed.editing;
                if editing {
                    self.feed.editing = false;
                    ask("endEdit", vec![]);
                }
                self.update(st);
            }
            M::Icon(i, a, x, y) => self.icon(st, i.max(0) as usize, &a, x, y),
            M::StackFile(i) => {
                if let Some(e) = self.items.iter().find(|it| it.key == self.open_stack).and_then(|it| it.stack.get(i as usize)).cloned() {
                    self.open_stack.clear();
                    ask("open", vec![json!(e.path)]);
                    self.update(st);
                }
            }
            M::StackMore => {
                // (a stack is the Desktop folder's files of one kind: the
                // rest are there, in the file manager)
                self.open_stack.clear();
                ask("open", vec![json!(files::desktop_dir().to_string_lossy())]);
                self.update(st);
            }
            M::StackFileMenu(i, x, y) => {
                if let Some(e) = self.items.iter().find(|it| it.key == self.open_stack).and_then(|it| it.stack.get(i as usize)).cloned() {
                    let it = IconItem { key: e.path.clone(), name: e.name.clone(), path: e.path.clone(), dir: e.dir, stack: Vec::new() };
                    let rows = self.file_menu(st, &it);
                    self.open_menu(st, rows, x, y);
                }
            }
            M::Tick => {
                // (a time-of-day wallpaper steps on: the names' ink follows; at most every 20 s)
                self.wall_ink.check(&st.shell.cfg, st.shell.look.material, &st.tx, false);
                let now = crate::util::now_ms();
                let minute = now / 60_000;
                if minute != self.minute {
                    let first = self.minute < 0;
                    self.minute = minute;
                    if !first {
                        self.refresh_zones(st);
                    }
                    self.update(st);
                }
                // the Desktop folder, every few seconds (cheap: one listing)
                if (now / 1000) % 3 == 0 && Self::cfg(st).icons && self.win.is_some() {
                    self.refresh_folder(st);
                }
                if self.kinds_shown().contains("system") {
                    self.sampler.sample(crate::util::now_ms() as f64 / 1000.0);
                    self.stats = self.sampler.stats();
                    self.update_system(st);
                }
            }
            M::Slow => self.slow(st, false),
            M::SaveNote => {
                self.flush_notes();
            }
            M::Image(k, px) => {
                self.pending.remove(&k);
                if let Some(px) = px {
                    // (once for a burst of them: 40 files at login updated
                    // the icons 40 times)
                    let file_icon = k.starts_with("icon:") || k.starts_with("thumb:");
                    self.failed.remove(&k);
                    self.images.insert(k, slint::Image::from_rgba8(px));
                    if file_icon {
                        if !self.icons_timer.running() {
                            let to = st.shell.sender(NAME);
                            self.icons_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(50), move || to(Box::new(M::IconsArrived)));
                        }
                    } else {
                        self.update(st);
                    }
                } else {
                    // (a Photos widget's: another picture, not an empty widget
                    // until the next one's turn, 24 Dec)
                    let photo = k.strip_prefix("photo:").and_then(|r| r.rsplit_once('@')).map(|r| r.0.to_string());
                    // (remembered: not decoded again on every update)
                    self.failed.insert(k, crate::util::now_ms());
                    if let Some(path) = photo {
                        let mut shown = false;
                        for (key, p) in &mut self.photos {
                            shown |= p.failed(&path, key);
                        }
                        if shown {
                            self.update(st);
                        }
                    }
                }
            }
            M::IconsArrived => {
                // Only the rows whose picture arrived change (update's
                // set_keyed), and only their cells are drawn again. (The
                // icon list used to be emptied and the whole surface drawn
                // anew for each burst, so at login the icons flashed several
                // times (#509): a late icon once kept a bare label because
                // a culled frame left the window's redraw tracker blind to
                // every item outside its damage, which damage.rs's track_all
                // has fixed since, 18 Nov)
                self.update(st);
            }
            M::Zones(z) => {
                self.zones = z.into_iter().collect();
                self.update(st);
            }
            M::Quotes(q, failed) => {
                for x in q {
                    self.quotes.insert(x.s.clone(), x);
                }
                self.stocks_failed = failed && self.quotes.is_empty();
                self.update(st);
            }
            M::Battery(b) => {
                self.battery = b;
                self.update(st);
            }
            M::Folder(e) => {
                if e != self.entries {
                    self.entries = e;
                    // (a picture that wouldn't decode may have been replaced)
                    self.failed.clear();
                    self.after_layout(st);
                }
            }
            M::MenuChosen(i) => self.menu_chosen(st, i),
            M::GalPick(i) => self.gallery_pick(st, i),
            M::GalAdd(i) => self.gallery_add(st, i),
            M::GalDone => self.gallery_done(st),
            M::GalClosed => self.gallery_closed(st),
            M::Clip(id, gen, ev) => {
                if self.clips.event(&id, gen, ev) && self.win.is_some() {
                    self.update(st);
                }
            }
            M::MenuDismissed => {
                self.close_menu(st);
                self.update(st);
            }
            M::MenuClosed => {
                // Click-through, not hidden: Hyprland answers a null buffer
                // with a configure, and the surface drawn again after that
                // would sit over the whole screen taking every click. So it
                // stays (clear, nothing drawn) with no input region and no
                // keyboard until the next right-click.
                if let Some(mw) = self.menu.as_mut().filter(|m| !m.open) {
                    st.set_input_region(&mw.surface, Some(&[]));
                    mw.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                    mw.surface.layer.commit();
                    // (its glass goes with it, after_frame; told again once it's gone)
                    if mw.ui.get_at_o() <= 0.002 {
                        if let Some(w) = &self.win {
                            st.shell.glass.set(&w.output, MENU_NS, &[]);
                        }
                        mw.glass_sent.clear();
                    }
                }
            }
        }
    }

    fn keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.menu.as_ref().is_some_and(|m| m.open && Rc::ptr_eq(&m.surface, s)) {
            self.close_menu(st);
            self.update(st);
        }
    }

    /// Only the desktop's own surfaces: another part's window or panel
    /// closing must not make the desktop (and every widget) again
    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.unmake(st);
            self.ensure(st);
        } else if self.menu.as_ref().is_some_and(|m| Rc::ptr_eq(&m.surface, s)) {
            if let Some(m) = self.menu.take() {
                st.drop_surface(&m.surface);
            }
        }
    }

    /// The grid once the window has its size; glass under each widget (and
    /// the open stack, the menu) for the plugin; accessibility
    fn after_frame(&mut self, st: &mut State) {
        self.gallery_frame(st);
        if let Some(w) = &self.win {
            let g = self.grid_now(st);
            if w.surface.mapped.get() && self.grid != Some(g) {
                self.read_layout(st);
                self.after_layout(st);
            }
        }
        let kbd = st.keyboard_surface();
        if let Some(w) = self.win.as_mut() {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
            if let Some(a) = w.a11y.as_mut() {
                a.update(false, f);
            }
        }
        if let Some(mw) = self.menu.as_mut() {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &mw.surface));
            if let Some(a) = mw.a11y.as_mut() {
                a.update(false, f);
            }
        }
        if !st.shell.plugin || st.shell.look.material {
            return;
        }
        let look = st.shell.look.clone();
        let Some(w) = self.win.as_mut() else { return };
        if !w.surface.mapped.get() {
            return;
        }
        let mut shapes: Vec<tessera_core::theme::GlassShape> = Vec::new();
        // (while LockFx runs, each widget's glass zooms and fades with it)
        let fx = w.ui.get_fx_now();
        let zoom = w.ui.get_fx_zoom();
        // (stepped back under Overview: the glass goes with what's on it)
        let present = w.ui.get_present_now().clamp(0.0, 1.0);
        let (sw, sh) = w.surface.logical_size();
        let (sw, sh) = (sw as f32, sh as f32);
        for (i, p) in self.placed.iter().enumerate() {
            let (mut x, mut y) = Grid::home(p.col, p.row);
            if let Some((j, lx, ly)) = self.live {
                if j == i {
                    (x, y) = (lx, ly);
                }
            }
            let (pw, ph) = grid::pixel_size(&p.size);
            let (mut s, mut a) = (1.0, 1.0);
            if fx < 1.0 && sw > 0.0 && sh > 0.0 {
                let (cx, cy) = (x + pw / 2.0, y + ph / 2.0);
                let d = (((cx - sw / 2.0) / (sw / 2.0)).hypot((cy - sh / 2.0) / (sh / 2.0)) / std::f32::consts::SQRT_2).min(1.0);
                let t = ((fx - 0.3 * d) / 0.7).clamp(0.0, 1.0);
                a = 1.0 - (1.0 - t).powi(3);
                s = if zoom { 1.0 + 0.22 * (1.0 - a) } else { 1.0 };
                let (ncx, ncy) = (sw / 2.0 + s * (cx - sw / 2.0), sh / 2.0 + s * (cy - sh / 2.0));
                x = ncx - pw * s / 2.0;
                y = ncy - ph * s / 2.0;
            }
            // (on the wallpaper: the QML's WidgetFrame glass, mode 0, bevel 20, margin 20)
            shapes.push(theme::wallpaper_glass_shape(&look, x, y, pw * s, ph * s, 36.0 * s, a * present, 20.0 * s, 20.0 * s));
        }
        // (the open stack's panel, out of its icon and back into it, as drawn)
        let (ui, o) = (&w.ui, w.ui.get_stack_at_o());
        if o > 0.002 && ui.get_stack_at_w() >= 1.0 {
            let r = ui.get_stack_at_r();
            shapes.push(theme::wallpaper_glass_shape(&look, ui.get_stack_at_x(), ui.get_stack_at_y(), ui.get_stack_at_w(), ui.get_stack_at_h(), r, o, r, 20.0));
        }
        let key = format!("{shapes:?}");
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, &shapes);
            w.glass_sent = key;
        }
        let output = w.output.clone();
        if let Some(mw) = &mut self.menu {
            if !mw.surface.mapped.get() {
                return;
            }
            let ui = &mw.ui;
            let shape = theme::morph_glass(&look, [ui.get_at_x(), ui.get_at_y(), ui.get_at_w(), ui.get_at_h(), ui.get_at_r()], ui.get_at_o(), 1.0);
            let key = format!("{shape:?}");
            if key != mw.glass_sent {
                st.shell.glass.set(&output, MENU_NS, shape.as_slice());
                mw.glass_sent = key;
            }
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        let mut v: Vec<&mut crate::a11y::A11y> = self.win.iter_mut().filter_map(|w| w.a11y.as_mut()).collect();
        if let Some(m) = self.menu.as_mut().and_then(|m| m.a11y.as_mut()) {
            v.push(m);
        }
        v
    }

    fn stats(&self) {
        if let Some(w) = &self.win {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report(&format!("desktop:{}", w.output)));
        }
    }

    fn quit(&mut self, _: &mut State) {
        self.flush_notes();
        self.clips.stop_all();
        if let Some(g) = &self.gal {
            crate::services::hypr::Glass::clear_now(&g.output, gallery::NS);
        }
        if let Some(w) = &self.win {
            crate::services::hypr::Glass::clear_now(&w.output, NS);
            crate::services::hypr::Glass::clear_now(&w.output, MENU_NS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_names_take_the_ink_of_the_wallpaper_under_them() {
        use tessera_core::services::wallpaper::{WallTop, GRID};
        let screen = (1920.0, 1080.0);
        // the left half light, the right half dark
        let g: Vec<f32> = (0..GRID * GRID).map(|i| if i % GRID < GRID / 2 { 0.95 } else { 0.05 }).collect();
        let w = WallTop::from_grid("/w.jpg", 16.0 / 9.0, g);
        let (lx, ly) = (grid::ORIGIN.0, grid::ORIGIN.1);
        assert_eq!(w.dark_ink_under(screen, label_region(lx, ly)), Some(true), "on the light side");
        let rx = screen.0 - grid::SPOT - 32.0;
        assert_eq!(w.dark_ink_under(screen, label_region(rx, ly)), Some(false), "on the dark side");
        // the name sits under the icon
        let (_, y, wdt, h) = label_region(lx, ly);
        assert!(y > ly + 48.0 && wdt > 0.0 && h > 0.0);
    }

    #[test]
    fn settings_default_as_config_qml() {
        let c = Cfg::read(&json!({}));
        assert_eq!(c.widgets, default_widgets());
        assert!(c.icons && !c.use_stacks && c.smart_rotate && !c.h24);
        assert_eq!(c.graph, "area");
        // the same lists Config.qml has
        let qml = std::fs::read_to_string(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../shell/common/Config.qml")).unwrap();
        // (in desktop's own section: lock has a widgets list too)
        let desktop = qml.lines().skip_while(|l| !l.contains("property JsonObject desktop:")).collect::<Vec<_>>();
        let line = |name: &str| desktop.iter().find(|l| l.contains(&format!("property list<string> {name}:"))).unwrap().split_once(':').unwrap().1.split("//").next().unwrap().trim().to_string();
        assert_eq!(serde_json::from_str::<Vec<String>>(&line("widgets")).unwrap(), c.widgets);
        assert_eq!(serde_json::from_str::<Vec<String>>(&line("worldClocks")).unwrap(), c.cities);
        assert_eq!(serde_json::from_str::<Vec<String>>(&line("stocks")).unwrap(), c.stocks);
        let c = Cfg::read(&json!({"desktop": {"widgets": [], "useStacks": true, "photosFolder": "/p"}, "appearance": {"clock24": true}}));
        assert!(c.widgets.is_empty() && c.use_stacks && c.h24);
        assert_eq!(c.photos, "/p");
    }

    #[test]
    fn hands_only_move_forward() {
        let a = clock(11, 59, String::new(), String::new(), 0);
        let b = clock(0, 0, String::new(), String::new(), 86_400_000);
        assert!(b.angle_m > a.angle_m && b.angle_h > a.angle_h);
        assert!(clock(20, 0, String::new(), String::new(), 0).night && !clock(9, 0, String::new(), String::new(), 0).night);
        assert!(view_shape("cookie12").ends_with('Z'));
        assert_eq!(percent_decode("/a%20b.png"), "/a b.png");
        // (a '%' and one byte before a multi-byte character: no panic)
        assert_eq!(percent_decode("/tmp/cover%4é.jpg"), "/tmp/cover%4é.jpg");
        assert!(pick("x", 5) < 5);
        assert_eq!(elide_middle("short.txt", 14), "short.txt");
        assert_eq!(elide_middle("a-very-long-file-name.pdf", 14), "a-very…ame.pdf");
        assert_eq!(elide_middle("a-very-long-file-name.pdf", 14).chars().count(), 14);
    }

    #[test]
    fn hands_go_on_past_every_midnight() {
        const DAY: i64 = 86_400_000;
        let day0 = 20_811;
        // (each zone's offset in minutes, a minute at a time over two days)
        for zone in [0, 330, -480, 720, -720, 765, 840] {
            let at = |min: i64| {
                let local = (min + zone).rem_euclid(1440);
                clock_angles(local / 60, local % 60, day0 * DAY + min * 60_000, day0)
            };
            for min in 1..2880 {
                let (was, now) = (at(min - 1), at(min));
                assert_eq!((now.0 - was.0, now.1 - was.1), (0.5, 6.0), "zone {zone}, minute {min}");
            }
            // and they point at the time
            let local = (77 + zone).rem_euclid(1440) as f32;
            assert_eq!(at(77).1.rem_euclid(360.0), (local * 6.0).rem_euclid(360.0));
            assert_eq!(at(77).0.rem_euclid(360.0), (local * 0.5).rem_euclid(360.0));
        }
    }

    #[test]
    fn a_photo_shows_once_its_picture_is_there() {
        // front a, b still decoding: a stays; b there: b
        assert!(photo_front(false, true, false));
        assert!(!photo_front(false, true, true));
        assert!(!photo_front(true, false, true));
        assert!(photo_front(true, false, false), "nothing there yet: as asked");
        let mut p = Photo { list: vec!["/a".into(), "/b".into(), "/c".into()], a: "/a".into(), front_a: true, ..Default::default() };
        p.turn("/b".into(), true);
        assert_eq!((p.a.as_str(), p.b.as_str(), p.front_a), ("/a", "/b", false));
        // tapped again before b is there: b gives way, a (on screen) stays
        p.turn("/c".into(), false);
        assert_eq!((p.a.as_str(), p.b.as_str(), p.front_a), ("/a", "/c", false));
    }

    #[test]
    fn a_folder_read_again_keeps_the_photo_shown() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let new = || Photo { list: l(&["/a", "/b"]), a: "/a".into(), b: "/b".into(), front_a: false, folder: "/p".into(), ..Default::default() };
        // the hidden one deleted: the one shown stays
        let mut p = new();
        p.relist(Some(l(&["/b", "/c"])), "/p", 5, "k");
        assert_eq!((p.b.as_str(), p.front_a, p.list.len(), p.listed_at), ("/b", false, 2, 5));
        // the one shown deleted: another
        let mut p = new();
        p.relist(Some(l(&["/a"])), "/p", 5, "k");
        assert_eq!((p.a.as_str(), p.b.as_str(), p.front_a), ("/a", "", true));
        // a drive that doesn't answer: as it was
        let mut p = new();
        p.relist(None, "/p", 5, "k");
        assert_eq!((p.b.as_str(), p.front_a, p.list.len()), ("/b", false, 2));
        // but another folder's pictures aren't these
        p.relist(None, "/q", 6, "k");
        assert!(p.list.is_empty() && p.a.is_empty() && p.b.is_empty());
    }

    #[test]
    fn a_tick_stays_until_the_list_has_it() {
        let list = |done: bool| vec![feed::Todo { key: "a".into(), done, ..Default::default() }];
        let mut held: HashMap<String, (bool, i64)> = HashMap::from([("a".into(), (true, 1_000))]);
        // a list from before the tick
        let mut t = list(false);
        hold_ticks(&mut held, &mut t, 2_000);
        assert!(t[0].done && held.len() == 1);
        // it has the tick: from here on the list is right
        hold_ticks(&mut held, &mut list(true), 3_000);
        assert!(held.is_empty());
        let mut t = list(false);
        hold_ticks(&mut held, &mut t, 4_000);
        assert!(!t[0].done);
        // never taken: given up after a while
        held.insert("a".into(), (true, 1_000));
        let mut t = list(false);
        hold_ticks(&mut held, &mut t, 1_000 + HOLD_TICK_MS);
        assert!(!t[0].done && held.is_empty());
    }

    #[test]
    fn a_photo_that_wont_decode_gives_way() {
        let mut p = Photo { list: vec!["/a".into(), "/b".into()], a: "/a".into(), front_a: true, ..Default::default() };
        assert!(!p.failed("/b", "k"), "not shown");
        assert!(p.failed("/a", "k"));
        assert_eq!((p.a.as_str(), p.b.as_str(), p.list.len()), ("/b", "", 1));
        assert!(p.failed("/b", "k"));
        assert!(p.a.is_empty() && p.list.is_empty() && p.bad.len() == 2);
    }

    #[test]
    fn failed_pictures_wait_before_another_try() {
        assert!(retry_ok(None, 0));
        assert!(!retry_ok(Some(1_000), 1_000 + RETRY_FAILED_MS - 1));
        assert!(retry_ok(Some(1_000), 1_000 + RETRY_FAILED_MS));
    }

    #[test]
    fn image_cache_keeps_only_recently_used_keys() {
        let now = 100 * KEEP_IMAGE_MS;
        let mut m: HashMap<String, i32> = HashMap::new();
        m.insert("photo:/a.jpg@100x100".into(), 1);
        m.insert("photo:/b.jpg@100x100".into(), 2);
        m.insert("thumb:/gone.png@104".into(), 3);
        let mut used: HashMap<String, i64> = HashMap::new();
        used.insert("photo:/a.jpg@100x100".into(), now - KEEP_IMAGE_MS);
        used.insert("photo:/b.jpg@100x100".into(), now - 1);
        prune_images(&mut m, &mut used, now);
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("photo:/b.jpg@100x100"), Some(&2));
        assert_eq!(used.len(), 1);
    }

    #[test]
    fn colours() {
        assert_eq!(hexc("#FF0000"), Some(Color::from_rgb_u8(255, 0, 0)));
        assert_eq!(hexc("nope"), None);
        let t = tint(Color::from_rgb_u8(0, 0, 0), Color::from_rgb_u8(255, 255, 255), 0.5);
        assert_eq!(t.red(), 128);
    }
}
