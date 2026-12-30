//! The dock (rust.surfaces: dock): one window per output along the bottom
//! edge, its right-click menu, and the data behind it (Hyprland's windows,
//! the installed apps, the icon theme, the recent apps the shell remembers).
//! Compare shell/modules/dock/: Dock.qml, DockLogic.qml, DockSlot.qml, and
//! each look's own drawing (DockGlass + DockItem, MaterialDock +
//! MaterialDockItem), DockMenu.qml with glass/ContextMenu.qml.
//!
//! Minimized windows show their last frame (core's window pictures, as the
//! QML's ScreencopyView) with their app's badge; unread counts and the
//! attention dot come from the host's `badges` state (Badges.qml); clicking
//! the app in front opens App Exposé. The slots are one `Rows` per window,
//! keyed by item: a window opening or closing inserts or removes just its
//! icon (the rest keep theirs, and their hops). The Downloads stack is its
//! own part (stack.rs: Glass and Material). Not here: the phone item and the
//! touchscreen swipe. App icons are styled on the CPU (core's appicon.rs:
//! Slint has no custom shaders), once per icon and size.

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod layout;
pub mod model;
pub mod settings;
pub mod stack;
pub mod touch;

pub use stack::DownloadsStack;

use tessera_core::appicon::{self, Style};
use tessera_core::services::apps::{self, Apps};
use tessera_core::services::clients::{self, Windows};
use tessera_core::services::icons::Icons;
use tessera_core::shell::Part;
use tessera_core::rows::Rows;
use tessera_core::services::bridge::ShellState;
use tessera_core::theme;
use tessera_core::wm::Thumbs;
use tessera_core::wayland::{Spec, State, Surface};
use layout::{Metrics, Reveal, Timers};
use model::{Action, Item, Kind};
use settings::Settings;
use slint::ComponentHandle;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::any::{Any, TypeId};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

pub const NS: &str = "tessera:dock";
pub const MENU_NS: &str = "tessera:contextmenu";
const NAME: &str = "dock";

/// Its own messages (Msg::Part("dock", …)), from callbacks and timers
enum M {
    Pointer(String, f32, f32, bool),
    Press(String, f32, f32, i32),
    Release(String, f32, f32, i32),
    Activate(String, usize),
    Reveal(String),
    Hide(String),
    TipsWarm(String),
    Icons(Vec<(IconKey, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>)>),
    Trash(usize),
    MenuChosen(i32),
    MenuDismissed,
    MenuClosed,
    /// the Downloads stack closed (stack.rs)
    StackClosed,
    /// a swipe's 4 s are over (touchHold)
    TouchHold(String),
    /// a dragged app was let go a moment ago: the row is at rest
    Sorted(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct IconKey {
    path: PathBuf,
    px: u32,
    style: Style,
    /// a symbolic icon's colour
    ink: Option<[u8; 3]>,
}

/// An app dragged along the dock: one of its own, or one from the App Drawer
struct Carry {
    id: String,
    /// from the App Drawer (the compositor's drag, not a press here)
    from_drawer: bool,
    /// from the window's bottom centre
    at: (f32, f32),
}

/// A press moved this far drags the icon
const DRAG_AT: f32 = 8.0;

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Dock,
    slots: Rows<ui::DockSlot>,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    region_sent: Option<Vec<(i32, i32, i32, i32)>>,
    /// window coordinates, while the pointer is on it
    pointer: Option<(f32, f32)>,
    hot: Option<usize>,
    pressed: Option<(usize, i32)>,
    /// the pressed item's key: a release activates it only if the item
    /// under the pointer is still that one (the list can change between)
    pressed_key: String,
    /// where the left button went down (window coordinates), until it drags
    press_at: Option<(f32, f32)>,
    carry: Option<Carry>,
    /// files are dragged over it
    files: bool,
    /// the row moves on a spring while an app is dragged, and just after
    sorted: slint::Timer,
    hovered: bool,
    reveal: Reveal,
    reveal_timer: slint::Timer,
    hide_timer: slint::Timer,
    tip_timer: slint::Timer,
    tips_warm: bool,
    /// Glass: where the pointer last was as it magnified, from the dock's
    /// middle (the row settles from there once it goes)
    mag_x: Option<f32>,
    /// it auto-hides now (as last worked out)
    auto: bool,
    /// a finger on it: where it went down, where it is, whether it swiped up
    finger: Option<((f32, f32), (f32, f32), bool)>,
    /// touchHold: a swipe keeps it up 4 s
    touch_hold: slint::Timer,
    /// the on-screen keyboard is up here: hidden, out of its way (#151)
    under_keyboard: bool,
}

impl Win {
    /// An icon's centre on the screen, where the row comes to: magnified
    /// under the pointer, else at rest (not half way, as it's drawn now)
    fn centre(&self, slot: &ui::DockSlot, m: &Metrics) -> f32 {
        let (x, size, pill) = if self.ui.get_magnified() { (slot.x, slot.size, self.ui.get_pill_width()) } else { (slot.rest_x, m.base, self.ui.get_rest_pill_width()) };
        (self.surface.logical_size().0 as f32 - pill) / 2.0 + x + size / 2.0
    }

    /// The icon's box, for what grows out of it and goes back into it: its
    /// left edge, how far its bottom is above the screen's, its size; at rest
    /// (a menu open, the row settles), else as `centre` has it
    fn icon_box(&self, slot: &ui::DockSlot, m: &Metrics, rest: bool) -> [f32; 3] {
        let big = !rest && self.ui.get_magnified();
        let (x, size, pill) = if big { (slot.x, slot.size, self.ui.get_pill_width()) } else { (slot.rest_x, m.base, self.ui.get_rest_pill_width()) };
        [(self.surface.logical_size().0 as f32 - pill) / 2.0 + x, m.bottom_gap + m.pad, size]
    }
}

struct MenuWin {
    output: String,
    surface: Rc<Surface>,
    ui: ui::DockMenu,
    a11y: Option<crate::a11y::A11y>,
    open: bool,
    item: Item,
    rows: Vec<model::Row>,
    ui_rows: Rows<ui::DockMenuRow>,
    glass_sent: String,
    /// the panel open when it came up: another one opening closes it (DockLogic)
    open_was: String,
}

impl MenuWin {
    /// The icon it grows out of and goes back into (Win::icon_box; size 0: none)
    fn set_from(&self, [x, bottom, size]: [f32; 3]) {
        self.ui.set_from_x(x);
        self.ui.set_from_bottom(bottom);
        self.ui.set_from_size(size);
    }
}

#[derive(Default)]
pub struct Dock {
    wins: Vec<Win>,
    menu: Option<MenuWin>,
    items: Vec<Item>,
    recent: Vec<String>,
    recent_read: bool,
    active_app: String,
    urgent: BTreeSet<String>,
    bounces: HashMap<String, i32>,
    icons: HashMap<IconKey, slint::Image>,
    /// each icon file's last render, shown while it's made again for another
    /// size or look (every icon blinked out meanwhile, 24 Dec)
    last_icons: HashMap<PathBuf, slint::Image>,
    /// the reserved space and height the windows were last given
    shaped: Option<(i32, u32)>,
    pending: HashSet<IconKey>,
    /// per item key: the icon file and whether it's the theme's own app grid
    paths: HashMap<String, (Option<PathBuf>, bool)>,
    scale: f32,
    /// the text colour (symbolic icons)
    ink: [u8; 3],
    trash: usize,
    /// the Downloads stack is up (the dock stays out meanwhile, as with its menu)
    stack_open: bool,
    /// unread counts by entry id (the host's `badges` state)
    badges: HashMap<String, i64>,
    /// minimized windows' last frames
    thumbs: Thumbs,
    /// the pinned apps as just changed here, until config.json says so too
    /// (the old order showed for a moment)
    ahead: Option<Vec<String>>,
    /// the app the App Drawer is dragging out
    from_drawer: Option<String>,
}

fn rgb(c: slint::Color) -> [u8; 3] {
    [c.red(), c.green(), c.blue()]
}

/// The Downloads folder (Transfers.qml's downloadsDir)
fn downloads_dir() -> PathBuf {
    // (your Downloads folder, in your language: user-dirs.dirs)
    tessera_core::util::user_dir("DOWNLOAD", "Downloads")
}

fn trash_dir() -> PathBuf {
    let data = std::env::var("XDG_DATA_HOME").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    data.join("Trash/files")
}

use tessera_core::util::on_path;

/// Settings' file manager as a command line (defaultApps.files, else the
/// older desktop.fileManager; "nautilus --new-window" and "kitty -e yazi"
/// are both commands, as open-app.sh runs them): its words, when the
/// program is installed
fn chosen_file_manager(cfg: &serde_json::Value) -> Option<Vec<String>> {
    [&cfg["defaultApps"]["files"], &cfg["desktop"]["fileManager"]].into_iter().filter_map(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).find_map(|s| {
        let words: Vec<String> = s.split_whitespace().map(String::from).collect();
        words.first().is_some_and(|w| on_path(w)).then_some(words)
    })
}

/// The file manager that opens folders and the Trash (Files.qml): Settings'
/// choice when it's installed, else the first installed (its command's words)
fn file_manager(cfg: &serde_json::Value) -> Option<Vec<String>> {
    chosen_file_manager(cfg).or_else(|| ["nautilus", "dolphin", "thunar", "nemo", "caja", "pcmanfm-qt", "pcmanfm"].iter().find(|b| on_path(b)).map(|b| vec![b.to_string()]))
}

fn open_folder(cfg: &serde_json::Value, path: &std::path::Path) {
    let p = path.to_string_lossy().into_owned();
    match file_manager(cfg) {
        Some(mut m) => {
            let name = m[0].clone();
            m.push(p);
            apps::run(m, &name, None)
        }
        // (the plain path: xdg-open takes it, and a file:// URL needed
        // encoding for a '%', '#' or '?' in it)
        None => apps::run(vec!["xdg-open".into(), p], "open", None),
    }
}

fn open_trash(cfg: &serde_json::Value) {
    match file_manager(cfg) {
        Some(mut m) => {
            let name = m[0].clone();
            let uri = if name == "dolphin" { "trash:/" } else { "trash:///" };
            m.push(uri.into());
            apps::run(m, &name, None)
        }
        None => apps::run(vec!["xdg-open".into(), "trash:///".into()], "open", None),
    }
}

/// Ask the QML shell to do something it still does itself (open the App
/// Drawer…), on a thread
fn shell_ipc(args: Vec<String>) {
    std::thread::spawn(move || {
        let Some(script) = apps::shell_file("shell/assets/scripts/shell-ipc.sh") else { return };
        let _ = std::process::Command::new("bash").arg(script).arg("call").args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    });
}

/// A panel shown or toggled (Launchpad): standalone, in this process (the
/// script, python3 and a new tessera-ui only to reach this one cost 100+ ms
/// a click); beside the QML shell, through it as before
fn panels(func: &str, panel: &str, output: String) {
    match panels_call(func, crate::host::standalone()) {
        Some(call) => crate::shell::ask(&call, serde_json::json!([panel, output])),
        None => shell_ipc(vec!["panels".into(), func.into(), panel.into(), output]),
    }
}

/// The host's call for a panels function (None: the QML shell's IPC)
fn panels_call(func: &str, standalone: bool) -> Option<String> {
    standalone.then(|| format!("panels.{func}"))
}

/// The settings as AppIcon.qml reads them: `iconStyle` "default" is each
/// app's own logo (mode 0) once Config.qml's defaults are at version 3 or
/// later (before that it renames "default" to "look" as it loads). Core's
/// Style::from_settings takes "default" as "look" always (Clear in Glass,
/// Themed in Material: the dock's Colloid folder and trash drawn white or
/// blank where the QML shows them as they are), so here it's handed a
/// style name that means the plain logo.
fn style_cfg(cfg: &serde_json::Value) -> std::borrow::Cow<'_, serde_json::Value> {
    let v3 = cfg["defaultsVersion"].as_i64().unwrap_or(0) >= 3;
    if v3 && cfg["appearance"]["iconStyle"].as_str() == Some("default") {
        let mut c = cfg.clone();
        c["appearance"]["iconStyle"] = serde_json::json!("original");
        std::borrow::Cow::Owned(c)
    } else {
        std::borrow::Cow::Borrowed(cfg)
    }
}

/// DockItem.launcherThemed: a real app-grid icon, not the generic one or a symbolic glyph
/// (nor AdwaitaLegacy's grey GNOME foot, `start-here`: Adwaita inherits
/// it, so on a plain install the Apps button was a dim foot on a dark tile
/// instead of the dot grid; 20 Nov, system1)
fn launcher_themed(path: &str) -> bool {
    !path.contains("application-x-executable") && !path.contains("default-icon") && !path.contains("-symbolic") && !path.contains("/AdwaitaLegacy/")
}

fn count_trash() -> usize {
    std::fs::read_dir(trash_dir()).map(|d| d.count()).unwrap_or(0)
}

/// Files can be dropped on it: an app opens them, the Trash takes them
fn takes_files(it: &Item) -> bool {
    it.kind == Kind::Trash || (it.kind.is_app() && it.entry.is_some())
}

/// Where a dragged app would go, from the row at rest
fn carry_to(items: &[Item], m: &Metrics, c: &Carry) -> layout::To {
    let dividers: Vec<bool> = items.iter().map(|i| i.divider).collect();
    let (placed, w) = layout::place(m, &dividers, None);
    let own = items.iter().position(|i| i.kind.is_app() && i.id == c.id);
    let pinned = own.is_some_and(|i| items[i].pinned);
    let others: Vec<f32> = items.iter().zip(&placed).filter(|(i, _)| i.pinned && i.id != c.id).map(|(_, p)| p.x + p.size / 2.0 - w / 2.0).collect();
    // (one from the App Drawer goes anywhere on the dock)
    let edge = own.filter(|_| !pinned && !c.from_drawer).map(|i| placed[i].x - w / 2.0);
    layout::drag_to(m, &others, pinned && !c.from_drawer, edge, c.at)
}

/// Files to the Trash (the desktop's own, never deleted), said when it can't
fn to_trash(files: Vec<String>) {
    std::thread::spawn(move || {
        let n = files.len();
        let ok = std::process::Command::new("gio").args(["trash", "--"]).args(&files).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if !ok {
            let what = if n == 1 { "The file" } else { "Some of the files" };
            tessera_core::util::notify("Files", "user-trash", "normal", "Couldn't move to the Trash", &format!("{what} couldn't be moved to the Trash. Nothing was deleted."));
        }
    });
}

impl Dock {
    fn settings(st: &State) -> Settings {
        Settings::read(&st.shell.cfg)
    }

    /// The settings with the pinned apps as last changed here
    fn settings_now(&self, st: &State) -> Settings {
        let mut s = Self::settings(st);
        if let Some(p) = &self.ahead {
            s.pinned = p.clone();
        }
        s
    }

    /// The dock's sizes, made smaller when its items wouldn't fit the
    /// narrowest screen it's on (audit #47)
    fn metrics(&self, st: &State) -> Metrics {
        let m = Metrics::new(&Self::settings(st), st.shell.look.material);
        let dividers: Vec<bool> = self.items.iter().map(|i| i.divider).collect();
        let width = self.wins.iter().map(|w| w.surface.logical_size().0).filter(|w| *w > 0).min().unwrap_or(0);
        m.fit(&dividers, width as f32)
    }

    /// How icons are drawn in this look
    fn style(st: &State, t: &ui::Theme) -> Style {
        let themed = (rgb(t.get_m3_primary_container()), rgb(t.get_m3_on_primary_container()));
        Style::from_settings(&style_cfg(&st.shell.cfg), st.shell.look.material, st.shell.look.dark, rgb(t.get_accent()), themed)
    }

    fn spec<'a>(output: &'a WlOutput, name: &'a str, m: &Metrics, s: &Settings) -> Spec<'a> {
        Spec {
            layer: Layer::Top,
            namespace: NS,
            output: Some((output, name)),
            anchor: Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, m.window_height()),
            exclusive: m.exclusive(s.auto_hide),
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        }
    }

    /// Names given to windows, by address (host wm/names.rs)
    fn window_names(st: &State) -> &serde_json::Value {
        st.shell.get::<ShellState>().map_or(&serde_json::Value::Null, |s| s.get("spaces.windows"))
    }

    /// The items again, from the data (and their icons, rendered as needed)
    fn rebuild(&mut self, st: &mut State) {
        let s = self.settings_now(st);
        let empty_apps = Apps::default();
        let apps = st.shell.get::<Apps>().unwrap_or(&empty_apps);
        let empty_windows = Windows::default();
        let w = st.shell.get::<Windows>().unwrap_or(&empty_windows);
        if !self.recent_read {
            self.recent = model::read_recent();
            self.recent_read = true;
        }
        let mut items = model::build(&s, apps, w, &self.recent);
        model::named(&mut items, Self::window_names(st));
        // the app that asked for attention hops (once per request)
        let urgent: BTreeSet<String> = w.urgent.clone();
        for it in items.iter_mut().filter(|i| i.kind.is_app()) {
            if it.windows.iter().any(|a| urgent.contains(a) && !self.urgent.contains(a)) {
                *self.bounces.entry(it.id.clone()).or_insert(0) += 1;
            }
        }
        self.urgent = urgent;
        self.items = items;
        self.want_thumbs(st);
        self.find_icons(st);
        self.update(st);
    }

    /// Minimized windows' last frames (DockItem's ScreencopyView, live:
    /// false): taken once while minimized; taken again when minimized again
    fn want_thumbs(&mut self, st: &State) {
        let minimized: HashSet<String> = self.items.iter().filter(|i| i.kind == Kind::Minimized).filter_map(|i| i.windows.first().cloned()).collect();
        self.thumbs.images.retain(|a, _| minimized.contains(a));
        self.thumbs.failed.retain(|a| minimized.contains(a));
        let px = (self.metrics(st).base * 2.0 * self.scale.max(1.0)).ceil() as u32;
        for a in &minimized {
            self.thumbs.ask(st, NAME, a, (px, px));
        }
    }

    /// Each item's icon file (looked up once per item and theme), and the
    /// renders still missing
    fn find_icons(&mut self, st: &mut State) {
        let Some(icons) = st.shell.get::<Icons>().cloned() else { return };
        let full = self.trash > 0;
        let mut keep = HashMap::new();
        for it in &self.items {
            let key = format!("{}{}", it.key(), if it.kind == Kind::Trash && full { "+full" } else { "" });
            let found = self.paths.get(&key).cloned().unwrap_or_else(|| {
                let (names, fallbacks) = it.icon_names(full);
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                if it.kind == Kind::Launcher {
                    // the theme's app grid, when it has a full-colour one
                    // (DockItem.launcherThemed); else the dot grid (Adwaita
                    // has only a symbolic one)
                    let p = icons.path(&names, &[]);
                    let themed = p.as_ref().is_some_and(|p| launcher_themed(&p.to_string_lossy()));
                    (p.filter(|_| themed), themed)
                } else {
                    (icons.path(&names, &fallbacks), false)
                }
            });
            keep.insert(key, found);
        }
        self.paths = keep;
        self.request_icons(st);
    }

    /// The size icons are drawn at (device pixels): Glass at their largest
    /// (magnified), Material its glyph
    fn icon_px(&self, st: &State) -> u32 {
        let m = self.metrics(st);
        let logical = if m.material { m.glyph } else { m.base * m.max_scale };
        (logical * self.scale.max(1.0)).ceil() as u32
    }

    fn key_for(&self, st: &State, it: &Item, style: &Style) -> Option<IconKey> {
        let full = self.trash > 0;
        let k = format!("{}{}", it.key(), if it.kind == Kind::Trash && full { "+full" } else { "" });
        let path = self.paths.get(&k)?.0.clone()?;
        let px = if it.kind == Kind::Minimized { self.icon_px(st) / 2 } else { self.icon_px(st) };
        // (symbolic icons in the text colour, as the theme means them)
        let ink = path.to_string_lossy().contains("-symbolic").then_some(self.ink);
        Some(IconKey { path, px, style: style.clone(), ink })
    }

    fn request_icons(&mut self, st: &mut State) {
        let Some(w) = self.wins.first() else { return };
        let style = Self::style(st, &w.ui.global::<ui::Theme>());
        self.ink = rgb(w.ui.global::<ui::Theme>().get_label());
        let wanted: Vec<IconKey> = self.items.iter().filter_map(|it| self.key_for(st, it, &style)).collect();
        // (forget renders nothing shows any more)
        let used: HashSet<&IconKey> = wanted.iter().collect();
        self.icons.retain(|k, _| used.contains(k));
        let paths: HashSet<&PathBuf> = wanted.iter().map(|k| &k.path).collect();
        self.last_icons.retain(|p, _| paths.contains(p));
        let missing: Vec<IconKey> = wanted.iter().filter(|k| !self.icons.contains_key(*k) && !self.pending.contains(*k)).cloned().collect::<HashSet<_>>().into_iter().collect();
        if missing.is_empty() {
            return;
        }
        self.pending.extend(missing.iter().cloned());
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || {
            let out = missing.into_iter().map(|k| {
                let img = appicon::render(&k.path, k.px, &k.style, k.ink);
                (k, img)
            });
            to(Box::new(M::Icons(out.collect())));
        });
    }

    fn slot_for(&self, st: &State, it: &Item, style: &Style) -> (slint::Image, bool, bool) {
        let themed = self.paths.get(&it.key()).is_some_and(|p| p.1);
        match self.key_for(st, it, style).and_then(|k| self.icons.get(&k).or_else(|| self.last_icons.get(&k.path)).cloned()) {
            Some(img) => (img, true, themed),
            None => (slint::Image::default(), false, themed),
        }
    }

    /// Every window's slots, sizes, hover and auto-hide, from the items and the pointer
    fn update(&mut self, st: &mut State) {
        let s = Self::settings(st);
        let m = self.metrics(st);
        // (shrunk to fit its items, or grown back: the space windows keep
        // clear of follows)
        let shape = (m.exclusive(s.auto_hide), m.window_height());
        if self.shaped.replace(shape).is_some_and(|was| was != shape) {
            self.reshape(st);
        }
        let dividers: Vec<bool> = self.items.iter().map(|i| i.divider).collect();
        let popup = self.menu.as_ref().is_some_and(|mw| mw.open) || self.stack_open;
        // (still going back into its icon: the dock stays until it has)
        let held = popup || self.menu.is_some();
        let windows = st.shell.get::<Windows>().cloned().unwrap_or_default();
        let plugin = st.shell.plugin;
        // (the on-screen keyboard's panel and its screen)
        let (kb_open, kb_screen) = st.shell.get::<ShellState>().map(|s| s.keyboard()).unwrap_or_default();
        let Some(first) = self.wins.first() else { return };
        let style = Self::style(st, &first.ui.global::<ui::Theme>());
        let mut base_slots = Vec::with_capacity(self.items.len());
        let urgent = windows.urgent.clone();
        for it in &self.items {
            let (icon, has_icon, themed) = self.slot_for(st, it, &style);
            // Badges.countFor / urgentFor: apps with an entry only
            let has_entry = it.kind.is_app() && it.entry.is_some();
            let badge = if has_entry { self.badges.get(&it.id).copied().unwrap_or(0) } else { 0 };
            let dot = has_entry && badge == 0 && it.windows.iter().any(|a| urgent.contains(a));
            let thumb = if it.kind == Kind::Minimized { it.windows.first().and_then(|a| self.thumbs.images.get(a).cloned()) } else { None };
            base_slots.push(ui::DockSlot {
                key: it.key().into(),
                badge: badge as i32,
                dot,
                has_thumb: thumb.is_some(),
                thumb: thumb.unwrap_or_default(),
                kind: it.kind.name().into(),
                name: it.name.as_str().into(),
                icon,
                has_icon,
                themed,
                running: it.running,
                focused: it.focused,
                divider: it.divider,
                bounce: self.bounces.get(&it.id).copied().unwrap_or(0),
                ..Default::default()
            });
        }
        let to = st.shell.sender(NAME);
        let mut slots: Vec<ui::DockSlot> = Vec::with_capacity(base_slots.len());
        let items = &self.items;
        let takes: Vec<bool> = items.iter().map(takes_files).collect();
        for w in &mut self.wins {
            let ui = &w.ui;
            let (ww, wh) = w.surface.logical_size();
            let (ww, wh) = (ww as f32, wh as f32);
            let settled = ui.get_slide() < 0.001;
            let rel = w.pointer.map(|(x, y)| (x - ww / 2.0, y - wh));
            let going = w.carry.as_ref().map(|c| carry_to(items, &m, c));
            let mut hit = layout::hit(&m, &dividers, rel.filter(|_| going.is_none()), settled, popup);
            if w.files {
                hit.hot = hit.hot.filter(|i| takes[*i]);
            }
            // Material's tooltips wait a moment the first time, then follow the pointer
            if hit.hovered != w.hovered {
                w.hovered = hit.hovered;
                if hit.hovered {
                    let (to, o) = (to.clone(), w.output.clone());
                    w.tip_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(500), move || to(Box::new(M::TipsWarm(o.clone()))));
                } else {
                    w.tip_timer.stop();
                    w.tips_warm = false;
                }
            }
            w.hot = hit.hot;
            slots.clear();
            // (the magnified row stays as the pointer left it: dock.slint's `mag`
            // settles from it to the row at rest, and back)
            let magnified = hit.hovered && !m.material && m.max_scale > 1.0;
            if magnified {
                w.mag_x = rel.map(|(x, _)| x);
            }
            // (an app dragged along it: the others make room)
            let row: Vec<(Option<usize>, bool)> = match (&w.carry, going) {
                (Some(c), Some(to)) => model::arrange(items, &c.id, to),
                _ => dividers.iter().enumerate().map(|(i, d)| (Some(i), *d)).collect(),
            };
            let row_dividers: Vec<bool> = row.iter().map(|r| r.1).collect();
            let (rest, rest_w) = layout::place(&m, &row_dividers, None);
            let (big, big_w) = if magnified { (hit.placed, hit.pill_w) } else { layout::place(&m, &row_dividers, w.mag_x.filter(|_| !m.material)) };
            let mut ghost = None;
            for (i, slot) in base_slots.iter().enumerate() {
                let mut slot = slot.clone();
                if w.carry.as_ref().is_some_and(|c| items[i].kind.is_app() && items[i].id == c.id) {
                    slot.carried = true;
                    ghost = Some(slot.icon.clone());
                }
                // (dragged off the dock: it has no place, and isn't drawn)
                let Some(at) = row.iter().position(|r| r.0 == Some(i)) else {
                    slots.push(slot);
                    continue;
                };
                let (p, r) = (big[at], rest[at]);
                slot.divider = row[at].1;
                slot.x = p.x;
                slot.size = p.size;
                slot.rest_x = r.x;
                slot.lead = p.lead;
                slot.hot = hit.hot == Some(i);
                slot.pressed = w.pressed.is_some_and(|(j, _)| j == i);
                slots.push(slot);
            }
            // (by item: an app opening or closing adds or removes only its
            // icon; the others keep theirs, mid-hop included)
            w.slots.set_keyed(std::mem::take(&mut slots), |s| s.key.clone());
            if let Some(c) = &w.carry {
                ui.set_sorting(true);
                ui.set_ghost_x(c.at.0 + ww / 2.0);
                ui.set_ghost_y(c.at.1 + wh);
            }
            ui.set_ghost_shown(ghost.is_some() && w.carry.as_ref().is_some_and(|c| !c.from_drawer));
            ui.set_ghost(ghost.unwrap_or_default());
            ui.set_ghost_says(match (going, &w.carry) {
                (Some(layout::To::Away), _) => "Remove from Dock".into(),
                (Some(layout::To::Row(_)), Some(c)) if !items.iter().any(|i| i.pinned && i.id == c.id) => "Keep in Dock".into(),
                _ => slint::SharedString::new(),
            });
            ui.set_pill_width(big_w);
            ui.set_rest_pill_width(rest_w);
            ui.set_magnified(magnified);
            ui.set_base(m.base);
            ui.set_pad(m.pad);
            ui.set_gap(m.gap);
            ui.set_corner(m.corner);
            ui.set_bar_height(m.bar_h);
            ui.set_bottom_gap(m.bottom_gap);
            ui.set_max_scale(m.max_scale);
            ui.set_glass_plugin(plugin && !st.shell.look.material);
            ui.set_tips_warm(w.tips_warm);
            ui.set_popup_open(popup);
            // auto-hide: always, or while a window overlaps where it rests
            let overlapped = s.auto_hide == settings::AutoHide::Windows
                && windows.monitor(&w.output).is_some_and(|mon| {
                    let (sw, sh) = mon.logical();
                    windows.covered(&w.output, layout::cover_rect(&m, &dividers, sw, sh))
                });
            let auto = layout::auto_hiding(s.auto_hide, overlapped);
            w.auto = auto;
            // the on-screen keyboard up here: hidden, untouchable, and no
            // room kept (it was lifted above the keyboard, mid-screen: #151)
            let kb = layout::under_keyboard(&kb_open, &kb_screen, &w.output);
            if kb != w.under_keyboard {
                w.under_keyboard = kb;
                w.surface.layer.set_exclusive_zone(layout::zone_with_keyboard(m.exclusive(s.auto_hide), kb));
                w.surface.wl.commit();
            }
            let hidden = layout::hidden(auto, w.reveal.revealed, held || w.carry.is_some()) || kb;
            ui.set_hidden(hidden);
            if ww > 0.0 && w.surface.mapped.get() {
                let rects = if kb { Vec::new() } else { layout::input(&m, &dividers, ww, wh, auto, hidden) };
                if w.region_sent.as_ref() != Some(&rects) {
                    st.set_input_region(&w.surface, Some(&rects));
                    w.region_sent = Some(rects);
                }
            }
        }
    }

    fn win(&mut self, output: &str) -> Option<&mut Win> {
        self.wins.iter_mut().find(|w| w.output == output)
    }

    fn timers(&mut self, st: &State, output: &str, t: Timers) {
        let to = st.shell.sender(NAME);
        let Some(w) = self.win(output) else { return };
        let o = output.to_string();
        if t.stop_reveal {
            w.reveal_timer.stop();
        }
        if t.stop_hide {
            w.hide_timer.stop();
        }
        if t.start_reveal {
            let (to, o) = (to.clone(), o.clone());
            w.reveal_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(layout::REVEAL_DELAY_MS), move || to(Box::new(M::Reveal(o.clone()))));
        }
        if t.start_hide {
            w.hide_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(layout::HIDE_DELAY_MS), move || to(Box::new(M::Hide(o.clone()))));
        }
    }

    /// The left button is down and the pointer moved: past a few pixels the
    /// icon under the press comes along (24 Dec). True while one does
    fn drag_icon(&mut self, output: &str, x: f32, y: f32) -> bool {
        let Some(w) = self.wins.iter_mut().find(|w| w.output == output) else { return false };
        let (ww, wh) = w.surface.logical_size();
        let at = (x - ww as f32 / 2.0, y - wh as f32);
        if let Some(c) = w.carry.as_mut() {
            if !c.from_drawer {
                c.at = at;
            }
            return true;
        }
        let Some(from) = w.press_at else { return false };
        let (dx, dy) = (x - from.0, y - from.1);
        if dx.hypot(dy) < DRAG_AT {
            return false;
        }
        w.press_at = None;
        // (a finger going up is the swipe that shows the dock: never an app
        // taken off it)
        if w.finger.is_some() && dx.abs() <= dy.abs() {
            return false;
        }
        let Some(it) = self.items.iter().find(|i| i.key() == w.pressed_key && i.kind.is_app() && i.entry.is_some()) else { return false };
        w.carry = Some(Carry { id: it.id.clone(), from_drawer: false, at });
        w.pressed = None;
        w.pressed_key.clear();
        true
    }

    /// The dragged app is let go: kept where it was dropped (`keep`), or back
    fn drop_icon(&mut self, st: &mut State, output: &str, keep: bool) {
        let m = self.metrics(st);
        let to = st.shell.sender(NAME);
        let Some(w) = self.wins.iter_mut().find(|w| w.output == output) else { return };
        let Some(c) = w.carry.take() else { return };
        let o = output.to_string();
        w.sorted.start(slint::TimerMode::SingleShot, Duration::from_millis(450), move || to(Box::new(M::Sorted(o.clone()))));
        let was = self.settings_now(st).pinned;
        let now = match carry_to(&self.items, &m, &c) {
            _ if !keep => was.clone(),
            layout::To::Back => was.clone(),
            layout::To::Away => was.iter().filter(|x| !x.eq_ignore_ascii_case(&c.id)).cloned().collect(),
            layout::To::Row(at) => {
                let shown: Vec<String> = self.items.iter().filter(|i| i.pinned && i.id != c.id).map(|i| i.id.clone()).collect();
                settings::pinned_at(&was, &shown, &c.id, at)
            }
        };
        if now == was {
            self.update(st);
            return;
        }
        settings::write("pinned", serde_json::json!(now));
        self.ahead = Some(now);
        self.rebuild(st);
    }

    /// Something dropped on an item: files to the Trash, or opened with an app
    fn drop_files(&mut self, st: &mut State, i: usize, uris: &[String]) {
        let files: Vec<String> = uris.iter().filter_map(|u| apps::uri_path(u)).collect();
        let Some(it) = self.items.get(i).filter(|_| !files.is_empty()) else { return };
        if it.kind == Kind::Trash {
            to_trash(files);
        } else if let Some(e) = it.entry.as_ref().filter(|_| it.kind.is_app()) {
            apps::open_with(e, &files);
            if !it.running {
                *self.bounces.entry(it.id.clone()).or_insert(0) += 1;
            }
        }
    }

    fn pointer(&mut self, st: &mut State, output: &str, x: f32, y: f32, on: bool) {
        let carried = self.drag_icon(output, x, y);
        let m = self.metrics(st);
        let dividers: Vec<bool> = self.items.iter().map(|i| i.divider).collect();
        let Some(w) = self.win(output) else { return };
        // (the tracker says a diagonal move twice, x then y, with the same
        // place: the second changes nothing, so the dock isn't worked out again)
        if !carried && w.pointer == on.then_some((x, y)) {
            return;
        }
        w.pointer = on.then_some((x, y));
        let (ww, wh) = w.surface.logical_size();
        let (edge, zone) = layout::edge_and_zone(&m, &dividers, ww as f32, wh as f32, w.pointer);
        let t = w.reveal.pointer(edge, zone);
        self.timers(st, output, t);
        self.update(st);
    }

    fn press(&mut self, st: &mut State, output: &str, x: f32, y: f32, button: i32) {
        // (another button while an app is dragged puts it back)
        if self.win(output).is_some_and(|w| w.carry.is_some()) {
            self.drop_icon(st, output, false);
            return;
        }
        self.pointer(st, output, x, y, true);
        let Some(hot) = self.win(output).map(|w| w.hot) else { return };
        let key = hot.and_then(|i| self.items.get(i)).map(|it| it.key()).unwrap_or_default();
        let Some(w) = self.win(output) else { return };
        w.pressed = hot.map(|i| (i, button));
        w.pressed_key = key;
        w.press_at = (button == 0 && hot.is_some()).then_some((x, y));
        self.update(st);
    }

    fn release(&mut self, st: &mut State, output: &str, x: f32, y: f32, button: i32) {
        if button <= 2 {
            self.pointer(st, output, x, y, true);
        }
        let Some(w) = self.win(output) else { return };
        w.press_at = None;
        if w.carry.is_some() {
            self.drop_icon(st, output, button == 0);
            return;
        }
        let pressed = w.pressed.take();
        let pressed_key = std::mem::take(&mut w.pressed_key);
        let hot = w.hot;
        self.update(st);
        if let Some((i, b)) = pressed {
            if b == button && hot == Some(i) && self.items.get(i).is_some_and(|it| it.key() == pressed_key) {
                self.activate(st, output, i, button);
            }
        }
    }

    /// A click on an item (DockSlot.activate): right opens its menu
    fn activate(&mut self, st: &mut State, output: &str, i: usize, button: i32) {
        let Some(it) = self.items.get(i).cloned() else { return };
        if button == 1 {
            self.open_menu(st, output, i);
            return;
        }
        if button != 0 {
            return;
        }
        let cfg = st.shell.cfg.clone();
        let windows = st.shell.get::<Windows>().cloned().unwrap_or_default();
        match it.kind {
            Kind::Launcher => panels("toggle", "launchpad", output.into()),
            Kind::Minimized => {
                if let Some(a) = it.windows.first() {
                    clients::restore(a, windows.focused_monitor().map_or(1, |m| m.active.id));
                }
            }
            Kind::Downloads => self.open_stack(st, output, i),
            Kind::Trash => open_trash(&cfg),
            Kind::App | Kind::Recent => {
                if !it.running {
                    *self.bounces.entry(it.id.clone()).or_insert(0) += 1;
                    if let Some(e) = &it.entry {
                        apps::launch(e);
                    }
                    self.update(st);
                    return;
                }
                let mine: Vec<&clients::Client> = windows.clients.iter().filter(|c| it.windows.contains(&c.address)).collect();
                // Clicking the app that's already in front: App Exposé (only
                // when some of its windows are in sight; else they come back)
                if it.focused && mine.iter().any(|c| !c.aside()) {
                    crate::shell::ask("panels.appExpose", serde_json::json!([it.id, output]));
                    return;
                }
                if crate::host::standalone() {
                    // (Apps.activateOrLaunch: Show Desktop's windows bring the desktop back)
                    tessera_core::wm::ask("apps.activateOrLaunch", serde_json::json!([it.id]));
                    return;
                }
                // the window you can see that was used last, else bring back the
                // last used of the minimized ones
                if let Some(c) = clients::latest(mine.iter().copied().filter(|c| !c.aside())) {
                    clients::focus(&c.address);
                } else if let Some(c) = clients::latest(mine.iter().copied()) {
                    clients::restore(&c.address, windows.focused_monitor().map_or(1, |m| m.active.id));
                }
            }
        }
    }

    /// A finger on the dock window (touch.rs): a swipe up reveals it while
    /// it auto-hides (DockLogic's DragHandler → touchReveal, 4 s touchHold).
    /// Taps, drags and long presses reach the dock through core's touch
    /// (core/src/touch.rs: pointer press / move / release, as Qt's mouse
    /// made from touches), so nothing here clicks: one touch acts once.
    fn touch(&mut self, st: &mut State, t: touch::Touch) {
        let to = st.shell.sender(NAME);
        match t {
            touch::Touch::Down(o, x, y) => {
                if let Some(w) = self.win(&o) {
                    w.finger = Some(((x, y), (x, y), false));
                }
            }
            touch::Touch::Move(o, x, y) => {
                let Some(w) = self.win(&o) else { return };
                let Some((from, _, swiped)) = w.finger else { return };
                let swipe = !swiped && touch::swiped_up(from, (x, y));
                w.finger = Some((from, (x, y), swiped || swipe));
                if swipe && w.auto {
                    w.reveal.touch();
                    w.hide_timer.stop();
                    let o2 = o.clone();
                    w.touch_hold.start(slint::TimerMode::SingleShot, Duration::from_millis(touch::HOLD_MS), move || to(Box::new(M::TouchHold(o2.clone()))));
                    self.update(st);
                }
            }
            touch::Touch::Up(o) | touch::Touch::Cancel(o) => {
                if let Some(w) = self.win(&o) {
                    w.finger = None;
                }
            }
        }
    }

    /// The Downloads stack, pointing at an item (DockSlot: stackX; stack.rs)
    fn open_stack(&mut self, st: &mut State, output: &str, i: usize) {
        let m = self.metrics(st);
        let Some(w) = self.wins.iter().find(|w| w.output == output) else { return };
        let slot = w.slots.get(i).unwrap_or_default();
        let at = w.centre(&slot, &m);
        // (out of the icon, and back into it at rest)
        let (from, back) = (w.icon_box(&slot, &m, false), w.icon_box(&slot, &m, true));
        st.shell.sender("downloadsstack")(Box::new(serde_json::json!({"open": true, "screen": output, "x": at, "barH": m.bar_h, "gap": m.bottom_gap, "from": from, "back": back})));
        self.stack_open = true;
        self.update(st);
    }

    // ── The right-click menu ─────────────────────────────────────────────

    fn open_menu(&mut self, st: &mut State, output: &str, i: usize) {
        let Some(it) = self.items.get(i).cloned() else { return };
        let m = self.metrics(st);
        let Some(w) = self.wins.iter().find(|w| w.output == output) else { return };
        // the screen x the menu points at: the icon's centre
        let slot = w.slots.get(i).unwrap_or_default();
        let at = w.centre(&slot, &m);
        let from = w.icon_box(&slot, &m, false);
        // (the Trash's count is the watcher's, counted on its thread: a
        // read_dir of a big Trash here held up the menu)
        let mut rows = model::menu(&it, self.trash);
        let wins = st.shell.get::<Windows>().cloned().unwrap_or_default();
        let pids: Vec<i64> = wins.clients.iter().filter(|c| it.windows.contains(&c.address)).map(|c| c.pid).collect();
        if it.kind != model::Kind::Launcher && tessera_core::services::quit::waiting(&pids) {
            rows.push(model::force_quit());
        }
        // (the recently closed windows: the host's list, in the shell's state)
        let closed = st.shell.get::<ShellState>().map(|s| model::closed_of(s.get("recentlyClosed"))).unwrap_or_default();
        model::with_closed(&mut rows, &it, &closed);
        // (another icon's, still going back there: this one starts at its own;
        // the same icon's comes out again from where it is)
        if self.menu.as_ref().is_some_and(|mw| mw.output != output || (!mw.open && mw.item.key() != it.key())) {
            let mw = self.menu.take().unwrap();
            st.shell.glass.set(&mw.output, MENU_NS, &[]);
            st.drop_surface(&mw.surface);
        }
        if self.menu.is_none() {
            let Some(wl_output) = st.output_named(output) else { return };
            let surface = st.prepare_surface(Spec {
                layer: Layer::Overlay,
                namespace: MENU_NS,
                output: Some((&wl_output, output)),
                anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                size: (0, 0),
                exclusive: -1,
                keyboard: KeyboardInteractivity::Exclusive,
                margin_left: 0,
            });
            let ui = ui::DockMenu::new().expect("DockMenu");
            st.shell.apply_theme(&ui.global::<ui::Theme>());
            let to = st.shell.sender(NAME);
            let (to2, to3) = (to.clone(), to.clone());
            ui.on_chosen(move |i| to(Box::new(M::MenuChosen(i))));
            ui.on_dismissed(move || to2(Box::new(M::MenuDismissed)));
            ui.on_closed(move || to3(Box::new(M::MenuClosed)));
            ui.show().expect("show dock menu");
            let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
            let ui_rows = Rows::new();
            ui.set_rows(ui_rows.model());
            self.menu = Some(MenuWin { output: output.to_string(), surface, ui, a11y, open: false, item: it.clone(), rows: Vec::new(), ui_rows, glass_sent: String::new(), open_was: String::new() });
        }
        let open_was = st.shell.get::<ShellState>().map(|s| s.str("open").to_string()).unwrap_or_default();
        let mw = self.menu.as_mut().unwrap();
        mw.open_was = open_was;
        let ui_rows: Vec<ui::DockMenuRow> = rows
            .iter()
            .map(|r| ui::DockMenuRow { text: r.text.as_str().into(), confirm: r.confirm.as_str().into(), enabled: r.enabled, danger: r.danger, separator: r.action.is_none() })
            .collect();
        // (ContextMenu.qml: about 7.5 px a character, at least 200)
        let widest = rows.iter().map(|r| r.text.chars().count().max(r.confirm.chars().count())).max().unwrap_or(0);
        mw.ui.set_menu_width((widest as f32 * 7.5 + 40.0).max(200.0));
        mw.ui_rows.set(ui_rows);
        mw.ui.set_point_x(at);
        mw.ui.set_point_bottom(m.bar_h + m.bottom_gap + 8.0);
        mw.set_from(from);
        mw.ui.set_glass_plugin(st.shell.plugin && !st.shell.look.material);
        mw.item = it;
        mw.rows = rows;
        // (takes the whole screen's clicks and the keyboard while open)
        st.set_input_region(&mw.surface, None);
        mw.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        mw.surface.show(0, 0);
        mw.open = true;
        mw.ui.set_shown(true);
        mw.ui.invoke_open();
        self.update(st);
    }

    /// Close the menu: clicks and keys are the screen's again at once, while
    /// it goes back into its icon (M::MenuClosed then drops it). Material's
    /// is gone at once, as the QML's
    fn close_menu(&mut self, st: &mut State) {
        let m = self.metrics(st);
        if let Some(mw) = self.menu.as_mut().filter(|mw| mw.open) {
            // (where the icon is now; none if it's gone: it just fades)
            let key = mw.item.key();
            let back = self.wins.iter().find(|w| w.output == mw.output).and_then(|w| (0..w.slots.len()).filter_map(|i| w.slots.get(i)).find(|s| s.key == key.as_str()).map(|s| w.icon_box(&s, &m, true)));
            mw.set_from(back.unwrap_or_default());
            mw.open = false;
            mw.ui.set_shown(false);
            st.set_input_region(&mw.surface, Some(&[]));
            mw.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            mw.surface.wl.commit();
        }
        // (nor does one closed before its first frame go back: it never moved,
        // so nothing would say closed, and the dock stayed out for it)
        if m.material || self.menu.as_ref().is_some_and(|mw| mw.ui.get_at_o() <= 0.001) {
            self.menu_closed(st);
        }
        self.update(st);
    }

    fn menu_closed(&mut self, st: &mut State) {
        // (closed, it goes: a hidden layer stays in Hyprland's list; a menu
        // is made again in a moment when it's next opened)
        if self.menu.as_ref().is_some_and(|m| !m.open) {
            let m = self.menu.take().unwrap();
            st.shell.glass.set(&m.output, MENU_NS, &[]);
            st.drop_surface(&m.surface);
        }
    }

    fn menu_chosen(&mut self, st: &mut State, row: i32) {
        let Some(mw) = self.menu.as_ref().filter(|m| m.open) else { return };
        let Some(action) = mw.rows.get(row as usize).and_then(|r| r.action) else { return };
        let (it, output) = (mw.item.clone(), mw.output.clone());
        self.close_menu(st);
        let cfg = st.shell.cfg.clone();
        let windows = st.shell.get::<Windows>().cloned().unwrap_or_default();
        let s = self.settings_now(st);
        match action {
            Action::OpenDrawer => panels("open", "launchpad", output),
            Action::RemoveLauncher => settings::write("appsButton", serde_json::json!(false)),
            Action::Restore => {
                if let Some(a) = it.windows.first() {
                    clients::restore(a, windows.focused_monitor().map_or(1, |m| m.active.id));
                }
            }
            // (an app's last window, minimized: closing it closes the app. Webex
            // only minimizes itself again, so it never went away)
            Action::CloseWindow => match model::only_window(&windows.clients, &it) {
                true => quit(st, &it, &windows, false),
                false => it.windows.iter().for_each(|a| clients::close(a)),
            },
            Action::OpenDownloads => open_folder(&cfg, &downloads_dir()),
            Action::ShowDownloads => {
                if let Some(i) = self.items.iter().position(|x| x.id == it.id) {
                    self.open_stack(st, &output, i);
                }
            }
            Action::RemoveDownloads => settings::write("downloads", serde_json::json!(false)),
            Action::OpenTrash => open_trash(&cfg),
            Action::EmptyTrash => {
                apps::run(vec!["gio".into(), "trash".into(), "--empty".into()], "gio", None);
                crate::shell::ask("sound.play", serde_json::json!(["trash"]));
            }
            Action::Launch => {
                if let Some(e) = &it.entry {
                    apps::launch(e);
                }
            }
            Action::Heading => {}
            Action::Reopen(id) => tessera_core::wm::ask("reopen.open", serde_json::json!([id])),
            Action::Pin => settings::write("pinned", serde_json::json!(settings::pinned_with(&s.pinned, &it.id, true))),
            Action::Unpin => settings::write("pinned", serde_json::json!(settings::pinned_with(&s.pinned, &it.id, false))),
            Action::Quit => quit(st, &it, &windows, false),
            Action::ForceQuit => quit(st, &it, &windows, true),
        }
    }

    fn apply_theme(&mut self, st: &State) {
        for w in &mut self.wins {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.glass_sent.clear();
        }
        if let Some(mw) = &mut self.menu {
            st.shell.apply_theme(&mw.ui.global::<ui::Theme>());
            mw.glass_sent.clear();
        }
    }

    /// Size and exclusive zone after a settings change
    fn reshape(&mut self, st: &mut State) {
        let s = Self::settings(st);
        let m = self.metrics(st);
        for w in &mut self.wins {
            w.surface.layer.set_exclusive_zone(layout::zone_with_keyboard(m.exclusive(s.auto_hide), w.under_keyboard));
            w.surface.show(0, m.window_height());
            w.region_sent = None;
        }
    }

    fn watch_trash(&mut self, st: &State) {
        let to = st.shell.sender(NAME);
        // (counted when the folder changes: inotify on its own thread; a
        // count every 2 s, each on a new thread, before 17 Nov. Until the
        // first file is trashed there's no folder: looked for every 5 s)
        tessera_core::util::watch_dir(trash_dir(), Duration::from_secs(5), move || to(Box::new(M::Trash(count_trash()))));
    }
}

/// Quit an item's app (a minimized window's: the app it belongs to)
fn quit(st: &State, it: &model::Item, windows: &Windows, force: bool) {
    let wins: Vec<&clients::Client> = windows.clients.iter().filter(|c| it.windows.contains(&c.address)).collect();
    let all = st.shell.get::<Apps>();
    let entry = wins.first().and_then(|c| all.and_then(|a| a.entry_for(&c.class)));
    let (id, name) = entry.map_or((it.id.as_str(), it.name.as_str()), |e| (e.id.as_str(), e.name.as_str()));
    tessera_core::services::quit::app(id, name, &wins, &windows.clients, all, force);
}

impl Part for Dock {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        if crate::env::is_set("DEBUG") {
            eprintln!("debug: dock in {} from {:?}: {:?}", if st.shell.look.material { "Material" } else { "Glass" }, theme::config_path(), Self::settings(st));
        }
        st.shell.want("clients");
        st.shell.want("apps");
        st.shell.want("icons");
        self.scale = 1.0;
        // (the first count off the UI thread too)
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || to(Box::new(M::Trash(count_trash()))));
        self.watch_trash(st);
    }

    fn output_added(&mut self, st: &mut State, output: &WlOutput, name: &str) {
        let s = Self::settings(st);
        if !s.enabled || self.wins.iter().any(|w| w.output == name) {
            return;
        }
        let m = self.metrics(st);
        let surface = st.prepare_surface(Self::spec(output, name, &m, &s));
        let ui = ui::Dock::new().expect("Dock");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let slots = Rows::new();
        ui.set_slots(slots.model());
        let to = st.shell.sender(NAME);
        let (o1, o2, o3, o4) = (name.to_string(), name.to_string(), name.to_string(), name.to_string());
        let (t1, t2, t3, t4) = (to.clone(), to.clone(), to.clone(), to);
        ui.on_pointer(move |x, y, on| t1(Box::new(M::Pointer(o1.clone(), x, y, on))));
        ui.on_press(move |x, y, b| t2(Box::new(M::Press(o2.clone(), x, y, b))));
        ui.on_release(move |x, y, b| t3(Box::new(M::Release(o3.clone(), x, y, b))));
        ui.on_activate(move |i| t4(Box::new(M::Activate(o4.clone(), i.max(0) as usize))));
        ui.show().expect("show dock");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        touch::bind(st, &surface.wl);
        st.accept_drops(&surface, true);
        self.wins.push(Win {
            output: name.to_string(),
            surface,
            ui,
            slots,
            a11y,
            glass_sent: String::new(),
            region_sent: None,
            pointer: None,
            hot: None,
            pressed: None,
            pressed_key: String::new(),
            press_at: None,
            carry: None,
            files: false,
            sorted: slint::Timer::default(),
            hovered: false,
            reveal: Reveal::default(),
            reveal_timer: slint::Timer::default(),
            hide_timer: slint::Timer::default(),
            tip_timer: slint::Timer::default(),
            tips_warm: false,
            mag_x: None,
            auto: false,
            finger: None,
            touch_hold: slint::Timer::default(),
            under_keyboard: false,
        });
        self.rebuild(st);
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if let Some(i) = self.wins.iter().position(|w| w.output == name) {
            let w = self.wins.remove(i);
            st.shell.glass.set(&w.output, NS, &[]);
            st.drop_surface(&w.surface);
        }
        if self.menu.as_ref().is_some_and(|m| m.output == name) {
            let m = self.menu.take().unwrap();
            st.drop_surface(&m.surface);
        }
        // (every dock is as large as the narrowest screen allows: with that
        // one gone, the others are back to their size)
        if !self.wins.is_empty() {
            self.update(st);
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        self.ahead = None;
        let s = Self::settings(st);
        // Settings → Dock → Show the dock off: no dock windows at all
        if !s.enabled {
            let names: Vec<String> = self.wins.iter().map(|w| w.output.clone()).collect();
            for n in names {
                self.output_removed(st, &n);
            }
            return;
        }
        if self.wins.is_empty() {
            for (o, n) in st.outputs_now() {
                self.output_added(st, &o, &n);
            }
        }
        if look {
            self.apply_theme(st);
        }
        self.reshape(st);
        self.rebuild(st);
    }

    fn plugin_changed(&mut self, st: &mut State) {
        self.apply_theme(st);
        self.update(st);
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        if what == TypeId::of::<Windows>() {
            // the app in front goes first among the recent ones
            let w = st.shell.get::<Windows>().cloned().unwrap_or_default();
            let apps = st.shell.get::<Apps>();
            if let (Some(c), Some(apps)) = (w.active_client(), apps) {
                if let Some(e) = apps.entry_for(&c.class) {
                    if e.id != self.active_app {
                        self.active_app = e.id.clone();
                        model::note_recent(&mut self.recent, &e.id);
                    }
                }
            }
            // (only if what the dock shows changed: a window's title changing
            // — a terminal's spinner, many times a second — rebuilt the
            // model and redrew the dock each time)
            if self.recent_read && st.shell.get::<Apps>().is_some() {
                let mut items = model::build(&self.settings_now(st), st.shell.get::<Apps>().unwrap(), &w, &self.recent);
                model::named(&mut items, Self::window_names(st));
                if items == self.items && w.urgent == self.urgent {
                    return;
                }
            }
            self.rebuild(st);
        } else if what == TypeId::of::<Apps>() || what == TypeId::of::<Icons>() {
            if let Some(i) = st.shell.get::<Icons>().filter(|_| what == TypeId::of::<Icons>()) {
                eprintln!("tessera-ui: dock icons from the {} theme ({} names)", i.theme, i.index.len());
            }
            self.paths.clear();
            self.rebuild(st);
        } else if what == TypeId::of::<ShellState>() {
            let Some(s) = st.shell.get::<ShellState>() else { return };
            // Opening any panel closes the menu (DockLogic's Panels.onOpenChanged)
            let open = s.str("open").to_string();
            let badges: HashMap<String, i64> = s.get("badges.counts").as_object().map(|o| o.iter().filter_map(|(k, v)| v.as_i64().map(|n| (k.clone(), n))).collect()).unwrap_or_default();
            // (the on-screen keyboard came or went: the dock steps aside or back)
            let (kb_open, kb_screen) = s.keyboard();
            if self.menu.as_ref().is_some_and(|m| m.open && m.open_was != open) {
                self.close_menu(st);
            }
            let kb_changed = self.wins.iter().any(|w| w.under_keyboard != layout::under_keyboard(&kb_open, &kb_screen, &w.output));
            if badges != self.badges {
                self.badges = badges;
                self.update(st);
            } else if kb_changed {
                self.update(st);
            }
        }
    }

    /// Files dragged over the dock, or an app from the App Drawer (24 Dec)
    fn drag(&mut self, st: &mut State, surface: &Rc<Surface>, ev: &dnd::Drag) {
        use dnd::Drag;
        let Some(o) = self.wins.iter().find(|w| Rc::ptr_eq(&w.surface, surface)).map(|w| w.output.clone()) else { return };
        let (x, y) = match ev {
            Drag::Enter { x, y, .. } | Drag::Motion { x, y } | Drag::Drop { x, y, .. } => (*x, *y),
            Drag::Leave => {
                if let Some(w) = self.win(&o) {
                    w.files = false;
                }
                self.from_drawer = self.from_drawer.take().filter(|_| st.dragging_out());
                self.drop_icon(st, &o, false);
                self.pointer(st, &o, -1.0, -1.0, false);
                return;
            }
        };
        if let Drag::Enter { mimes, ours, .. } = ev {
            // (an app's own .desktop file is never one to open or put in the Trash)
            let app = mimes.iter().any(|m| m == apps::DRAG_MIME);
            if !(*ours && app) {
                self.from_drawer = None;
            }
            let files = !app && mimes.iter().any(|m| m == dnd::URIS);
            if let Some(w) = self.win(&o) {
                w.files = files;
            }
        }
        if let Some(id) = self.from_drawer.clone() {
            if let Some(w) = self.win(&o) {
                let (ww, wh) = w.surface.logical_size();
                w.carry = Some(Carry { id, from_drawer: true, at: (x - ww as f32 / 2.0, y - wh as f32) });
            }
            self.pointer(st, &o, x, y, true);
            if matches!(ev, Drag::Drop { .. }) {
                self.from_drawer = None;
                self.drop_icon(st, &o, true);
                self.pointer(st, &o, -1.0, -1.0, false);
            }
            return;
        }
        self.pointer(st, &o, x, y, true);
        let hot = self.win(&o).and_then(|w| w.hot.filter(|_| w.files));
        match ev {
            Drag::Drop { uris, .. } => {
                if let Some(i) = hot {
                    self.drop_files(st, i, uris);
                }
                if let Some(w) = self.win(&o) {
                    w.files = false;
                }
                self.pointer(st, &o, -1.0, -1.0, false);
            }
            _ if hot.is_none() => st.refuse_drop(),
            _ => {}
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // (a press on another screen: the open menu closes, as one outside it here)
        if msg.is::<tessera_core::outside::Elsewhere>() {
            if self.menu.as_ref().is_some_and(|m| m.open) {
                self.close_menu(st);
            }
            return;
        }
        let msg = match msg.downcast::<tessera_core::services::capture::Shot>() {
            Ok(shot) => {
                if self.thumbs.got(*shot) {
                    self.update(st);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<touch::Touch>() {
            Ok(t) => return self.touch(st, *t),
            Err(m) => m,
        };
        let msg = match msg.downcast::<serde_json::Value>() {
            Ok(v) => {
                if let Some(id) = v["appDrag"].as_str() {
                    self.from_drawer = Some(id.to_string());
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Pointer(o, x, y, on) => self.pointer(st, &o, x, y, on),
            M::Press(o, x, y, b) => self.press(st, &o, x, y, b),
            M::Release(o, x, y, b) => self.release(st, &o, x, y, b),
            M::Activate(o, i) => self.activate(st, &o, i, 0),
            M::Reveal(o) => {
                let Some(w) = self.win(&o) else { return };
                let t = w.reveal.reveal();
                self.timers(st, &o, t);
                self.update(st);
            }
            M::Hide(o) => {
                // (not while a swipe's hold runs: hideDelay checks touchHold)
                if let Some(w) = self.win(&o).filter(|w| !w.touch_hold.running()) {
                    w.reveal.hide();
                }
                self.update(st);
            }
            M::TouchHold(o) => {
                if let Some(w) = self.win(&o) {
                    w.reveal.hold_over();
                }
                self.update(st);
            }
            M::Sorted(o) => {
                if let Some(w) = self.win(&o).filter(|w| w.carry.is_none()) {
                    w.ui.set_sorting(false);
                }
            }
            M::TipsWarm(o) => {
                if let Some(w) = self.win(&o) {
                    w.tips_warm = w.hovered;
                }
                self.update(st);
            }
            M::Icons(list) => {
                for (k, buf) in list {
                    self.pending.remove(&k);
                    if let Some(buf) = buf {
                        let img = slint::Image::from_rgba8(buf);
                        self.last_icons.insert(k.path.clone(), img.clone());
                        self.icons.insert(k, img);
                    }
                }
                self.update(st);
            }
            M::StackClosed => {
                if self.stack_open {
                    self.stack_open = false;
                    self.update(st);
                }
            }
            M::Trash(n) => {
                let was = self.trash > 0;
                self.trash = n;
                if was != (n > 0) {
                    self.find_icons(st);
                    self.update(st);
                }
            }
            M::MenuChosen(i) => self.menu_chosen(st, i),
            M::MenuDismissed => self.close_menu(st),
            M::MenuClosed => {
                self.menu_closed(st);
                self.update(st);
            }
        }
    }

    fn keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.menu.as_ref().is_some_and(|m| m.open && Rc::ptr_eq(&m.surface, s)) {
            self.close_menu(st);
        }
    }

    /// Only its own windows: any other part's surface closing is none of the
    /// dock's business (it used to drop the dock and make it again)
    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if let Some(name) = self.wins.iter().find(|w| Rc::ptr_eq(&w.surface, s)).map(|w| w.output.clone()) {
            self.output_removed(st, &name);
            // (made again on the same screen, as the QML's Variants would)
            if let Some((o, n)) = st.outputs_now().into_iter().find(|(_, n)| *n == name) {
                self.output_added(st, &o, &n);
            }
        } else if self.menu.as_ref().is_some_and(|m| Rc::ptr_eq(&m.surface, s)) {
            if let Some(m) = self.menu.as_mut() {
                m.open = false;
            }
            self.menu_closed(st);
            self.update(st);
        }
    }

    /// Icons drawn for the output's scale; the glass shapes for the plugin
    /// (the slab as it slides; the menu as it springs open), sent when they
    /// change; then the accessibility trees
    fn after_frame(&mut self, st: &mut State) {
        // (an open menu closes on a press on another screen too: outside.rs)
        match self.menu.as_ref().filter(|m| m.open) {
            Some(m) => tessera_core::outside::open(&st.tx, NAME, &m.output),
            None => tessera_core::outside::close(&st.tx, NAME),
        }
        let scale = self.wins.iter().map(|w| w.ui.window().scale_factor()).fold(1.0f32, f32::max);
        if (scale - self.scale).abs() > 0.01 {
            self.scale = scale;
            self.request_icons(st);
        }
        // the input shape once the window has its size
        if self.wins.iter().any(|w| w.region_sent.is_none() && w.surface.mapped.get()) {
            self.update(st);
        }
        let kbd = st.keyboard_surface();
        for w in &mut self.wins {
            if let Some(a) = w.a11y.as_mut() {
                a.update(false, false);
            }
        }
        if let Some(mw) = self.menu.as_mut() {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &mw.surface));
            if let Some(a) = mw.a11y.as_mut() {
                a.update(false, f);
            }
        }
        if st.shell.plugin && st.shell.look.material {
            // Material draws no glass, but the plugin keeps a namespace's
            // shapes until told otherwise, whoever sent them (the QML shell
            // before this one, an earlier run): told once per surface, or a
            // stale glass rectangle stays behind the Material dock
            for w in &mut self.wins {
                if w.surface.mapped.get() && w.glass_sent != "material" {
                    st.shell.glass.set(&w.output, NS, &[]);
                    w.glass_sent = "material".into();
                }
            }
        }
        if !st.shell.plugin || st.shell.look.material {
            return;
        }
        let look = st.shell.look.clone();
        let m = self.metrics(st);
        for w in &mut self.wins {
            if !w.surface.mapped.get() {
                continue;
            }
            let ui = &w.ui;
            let shown = ui.get_slide() < 0.999 && !self.items.is_empty();
            let shapes: Vec<tessera_core::theme::GlassShape> = if shown { vec![theme::glass_shape(&look, ui.get_pill_x(), ui.get_pill_y(), ui.get_pill_w(), m.bar_h, m.corner, 1.0, 1.0)] } else { Vec::new() };
            let key = format!("{shapes:?}");
            if key != w.glass_sent {
                st.shell.glass.set(&w.output, NS, &shapes);
                w.glass_sent = key;
            }
        }
        if let Some(mw) = &mut self.menu {
            if !mw.surface.mapped.get() {
                return;
            }
            let ui = &mw.ui;
            let shape = theme::morph_glass(&look, [ui.get_at_x(), ui.get_at_y(), ui.get_at_w(), ui.get_at_h(), ui.get_at_r()], ui.get_at_o(), 1.0);
            let key = format!("{shape:?}");
            if key != mw.glass_sent {
                st.shell.glass.set(&mw.output, MENU_NS, shape.as_slice());
                mw.glass_sent = key;
            }
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        let mut v: Vec<&mut crate::a11y::A11y> = self.wins.iter_mut().filter_map(|w| w.a11y.as_mut()).collect();
        if let Some(m) = self.menu.as_mut().and_then(|m| m.a11y.as_mut()) {
            v.push(m);
        }
        v
    }

    fn stats(&self) {
        for w in &self.wins {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report(&format!("dock:{}", w.output)));
        }
    }

    /// On the way out: no glass left behind
    fn quit(&mut self, _: &mut State) {
        for w in &self.wins {
            crate::services::hypr::Glass::clear_now(&w.output, NS);
        }
        if let Some(m) = &self.menu {
            crate::services::hypr::Glass::clear_now(&m.output, MENU_NS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launchpad_is_asked_in_process_when_standalone() {
        assert_eq!(panels_call("toggle", true).as_deref(), Some("panels.toggle"));
        assert_eq!(panels_call("open", true).as_deref(), Some("panels.open"));
        assert_eq!(panels_call("toggle", false), None);
    }
    use tessera_core::services::icons;

    #[test]
    fn default_icon_style_is_the_plain_logo_once_migrated() {
        let theme = ([0x30, 0x40, 0x60], [0xd0, 0xe0, 0xff]);
        let style = |cfg: serde_json::Value, material: bool| Style::from_settings(&style_cfg(&cfg), material, true, [0, 0, 0], theme);
        // (the user's: defaults v3, "default", squircles): the logos as they are, on the shape
        for material in [false, true] {
            let s = style(serde_json::json!({"defaultsVersion": 3, "appearance": {"iconStyle": "default", "iconShape": "squircle"}}), material);
            assert_eq!(s.mode, 0);
            assert!(s.tiled);
        }
        // an old file: the shell renames its "default" to "look" as it loads
        // (host/shell common.rs, as Config.qml), so the dock sees "look":
        // each look's own
        assert_eq!(style(serde_json::json!({"appearance": {"iconStyle": "look"}}), false).mode, 2);
        assert_eq!(style(serde_json::json!({"defaultsVersion": 3, "appearance": {"iconStyle": "look"}}), true).mode, 4);
    }

    #[test]
    fn the_apps_button_is_themed_only_by_a_full_colour_grid() {
        assert!(launcher_themed("/i/Colloid/apps/scalable/view-app-grid.svg"));
        assert!(!launcher_themed("/i/Adwaita/symbolic/actions/view-app-grid-symbolic.svg"));
        assert!(!launcher_themed("/i/hicolor/48x48/apps/application-x-executable.png"));
        assert!(!launcher_themed("/usr/share/icons/AdwaitaLegacy/32x32/places/start-here.png"));
    }

    fn test_item(kind: Kind, id: &str) -> Item {
        Item { kind, id: id.into(), name: id.into(), entry: None, pinned: false, divider: false, running: false, focused: false, windows: Vec::new() }
    }

    /// Every icon the dock and its stack ask for, in the themes the user
    /// picks between (Colloid, Adwaita): found, and drawn (not empty) in
    /// each look's style. Reads this machine's icon folders:
    /// `cargo test -p tessera-dock -- --ignored icons_resolve`
    #[test]
    #[ignore]
    fn icons_resolve_in_colloid_and_adwaita() {
        let roots = icons::roots();
        let accent = [0x0a, 0x84, 0xff];
        let styles = [
            Style::from_settings(&serde_json::json!({}), false, true, accent, ([0x30, 0x40, 0x60], [0xd0, 0xe0, 0xff])),
            Style::from_settings(&serde_json::json!({}), true, true, accent, ([0x30, 0x40, 0x60], [0xd0, 0xe0, 0xff])),
        ];
        let entry = |id: &str| apps::Entry { id: id.into(), icon: id.into(), ..Default::default() };
        for theme in ["Colloid", "Adwaita"] {
            if !roots.iter().any(|r| r.join(theme).join("index.theme").is_file()) {
                eprintln!("{theme}: not installed, skipped");
                continue;
            }
            let i = Icons { theme: theme.into(), index: std::sync::Arc::new(icons::build(&roots, theme)) };
            let mut items = vec![test_item(Kind::Downloads, "Downloads"), test_item(Kind::Trash, "Trash")];
            for app in ["firefox", "foot", "org.gnome.Nautilus", "kitty", "code"] {
                items.push(Item { entry: Some(entry(app)), ..test_item(Kind::App, app) });
            }
            for full in [false, true] {
                for it in &items {
                    let (names, fallbacks) = it.icon_names(full);
                    let names: Vec<&str> = names.iter().map(String::as_str).collect();
                    let p = i.path(&names, &fallbacks).unwrap_or_else(|| panic!("{theme}: no icon for {names:?}"));
                    for s in &styles {
                        let px = appicon::render(&p, 64, s, None).unwrap_or_else(|| panic!("{theme}: {} doesn't draw", p.display()));
                        assert!(px.as_slice().iter().any(|c| c.a > 0), "{theme}: {} draws nothing", p.display());
                    }
                    eprintln!("{theme}: {:?} -> {}", names.first(), p.display());
                }
            }
            let (names, _) = test_item(Kind::Launcher, "Apps").icon_names(false);
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let grid = i.path(&names, &[]);
            eprintln!("{theme}: Apps button {grid:?} themed={}", grid.as_ref().is_some_and(|p| launcher_themed(&p.to_string_lossy())));
            for f in ["a.pdf", "b.zip", "c.png", "d.mp4", "e.txt", "f.unknownext"] {
                let p = i.path(&[tessera_core::rank::icon_for_file(f)], &["text-x-generic"]).unwrap_or_else(|| panic!("{theme}: no icon for {f}"));
                assert!(slint::Image::load_from_path(&p).is_ok(), "{theme}: {} doesn't load", p.display());
                eprintln!("{theme}: {f} -> {}", p.display());
            }
        }
    }
}
