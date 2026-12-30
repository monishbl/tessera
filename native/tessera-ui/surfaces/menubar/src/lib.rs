//! The menu bar (rust.surfaces: menubar): one Bar per output (with the
//! island, which opens below it), one menu window, and the data flowing into
//! them. Compare shell/modules/menubar/MenuBar.qml and its module.
//!
//! What it reads: Hyprland (spaces, the focused window, fullscreen), battery
//! and Wi-Fi, Bluetooth, media players, the tray, the wallpaper's top (text
//! colour), and what the QML shell still owns (services::bridge: the open
//! panel, Focus, Caffeine, notifications, the island's alerts…). Its own
//! menus (system, app, Window, tray, a space's) are drawn here; the status
//! items open the QML shell's popovers under them (`rustui act toggleAt`).
//! (Not yet: the Wayland idle inhibitor for Caffeine (logind's still holds),
//! touch swipes down from the bar, the drop shelf as a drop target, sliding
//! from a QML popover onto a Rust item, the island's Recent list, its alerts
//! card below an open island, Esc on an alert, the open music player's art
//! as the island itself, a scrolling song title; the HUD's outputs list
//! inline (its button opens the shell's Sound menu, or the Control Center
//! for displays).)
//! Where Slint differs: no font features, so the clock's digits aren't
//! tabular (a few px narrower); no font axes, so Material Symbols draw with
//! the font's default fill (outlined where Icon.qml fills them); Material's
//! see-through menus (materialTransparency) stay opaque, without the veil's
//! blur. Qt draws Google Sans Flex at one weight whatever the QML asks
//! (Material's app name and card titles look regular there); this bar draws
//! the weights MenuBarItem.qml asks for.

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod assistant;
pub mod dictation;
pub mod island;
pub mod items;
pub mod more;
pub mod alert_fit;
pub mod tour;
pub mod menus;
pub mod settings;
pub mod spaces;
pub mod spring;

use tessera_core::icons::glyph;
use tessera_core::services::bluez::Bluetooth;
use tessera_core::services::bridge::{self, IslandCall, LiveActivities, ShellState};
use tessera_core::services::hypr::{self, Glass, Snapshot};
use tessera_core::services::mpris::{self, Players};
use tessera_core::services::status::{Battery, Wifi};
use tessera_core::services::tray::{self, Tray, TrayMenu};
use tessera_core::services::wallpaper::{self, WallTop};
use tessera_core::shell::Part;
use tessera_core::theme;
use tessera_core::util::{desktop_entry, desktop_name, now};
use tessera_core::wayland::{Spec, State, Surface};
use island::{Activity, Island, Mode};
use menus::{Action, Row};
use slint::{ComponentHandle, ModelRc, SharedString};
use tessera_core::rows::Rows;
use tessera_core::surfaces::anchors;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

pub const BAR_NS: &str = "tessera:bar";
pub const MENU_NS: &str = "tessera:barmenu";
const NAME: &str = "menubar";
/// The HUD's level bar, px (IslandEvent's hudBar in the open island: the
/// spring's epsilon, 0.5 px, is in these)
const HUD_BAR_PX: f64 = 280.0;
/// The island's size spring stops within half a pixel (and as slow)
const ISLAND_EPSILON: f64 = 0.5;
const BAR_H: u32 = 30;
/// with the island: room for it to open below the bar (MenuBar.qml's 420)
const ISLAND_H: u32 = 420;
/// the music card's Apps row: at most this many apps at once (the rest: in
/// the Control Center's Sound page)
const MIX_APPS: usize = 3;
/// without: room for the hover tips
const TIP_H: u32 = 100; // (a hover tip of up to three lines under the bar)
/// MenuPopover's autoClose: the pointer away from the menu for 5 s
const MENU_AUTO_CLOSE_MS: u64 = 5000;
/// a wheel notch, as Island.scroll counts it (Qt's angleDelta)
const NOTCH_PX: f64 = 120.0;

/// The menu a bar item opens under itself (the status menus, Wi-Fi's):
/// the panel whose place the bar remembers (anchors.rs)
pub fn item_panel(id: &str) -> Option<&'static str> {
    Some(match id {
        "nowPlaying" => "nowPlaying",
        "resources" => "resourcesMenu",
        "weather" => "weatherMenu",
        "battery" => "batteryMenu",
        "bluetooth" => "bluetoothMenu",
        "wifi" => "wifiMenu",
        "sound" => "soundMenu",
        "privacy" => "privacyMenu",
        _ => return None,
    })
}

/// Everything an item (or the system, app or Window item) opens, by the name
/// its place is remembered under (anchors.rs): what opens there can grow out
/// of the item. A tray item's menu: by the item's own id
fn opens(id: &str) -> Option<&str> {
    match id {
        "system" => Some("systemMenu"),
        "app" => Some("appMenu"),
        "window" => Some("windowMenu"),
        "controlCenter" => Some("controlCenter"),
        "clock" => Some("notificationCenter"),
        _ if id.starts_with("tray:") => Some(id),
        _ => item_panel(id),
    }
}

/// Its own messages (Msg::Part("menubar", …))
/// Alerts the open island lists (user, 25 Dec)
const RECENT_SHOWN: usize = 5;

enum M {
    Tick,
    /// a play/pause's shown state ran out: show what the player says
    PlaySettle,
    Sweep,
    MusicLinger,
    TrayCollapse,
    /// the bar's right side changed its squeeze: look again (#383)
    Squeeze,
    Menu(String, String, f32),
    /// the window's name was typed (None: left as it was)
    NameDone(Option<String>),
    /// the front window's name on this display: clicked twice, or with the right button at (x, y)
    NameEdit,
    NameMenu(String, f32, f32),
    Clicked(String, String, bool, f32),
    MenuActivated(i32),
    MenuTile(i32, i32),
    MenuStep(i32),
    MenuDismissed,
    MenuClosed,
    MenuHovered(bool),
    MenuAutoClose,
    EmptyClick,
    Go(i32),
    SpaceMenu(String, i32, f32),
    Arrow(String, i32),
    SpaceWheel(i32),
    Scrolled(bool, f32),
    IslandHover(String, bool),
    IslandPill(String),
    IslandCycle(f32, f32),
    IslandControl(String, i32, bool),
    IslandAct(i32, String),
    IslandDismiss(i32),
    IslandLevel(f32),
    IslandPin,
    IslandHold(bool),
    RecentRun(i32),
    LevelPick(String),
    LevelSet(String, f32),
    /// the shelf item is under a drag of files (or not)
    ShelfHot(bool),
    /// a click on the bar's strip, caught by a menu over it: (output, x, y)
    BarClick(String, f32, f32),
    RecentForget(i32),
    RecentClear,
    RecentMore,
    Seek(f32),
    Volume(f32),
    Mute,
    OpenPlayer,
    IslandEscape,
    /// the assistant's light has faded (its window goes)
    AsstLightEnd,
    /// the island's glow now (the hold's ripple reaching it, island only)
    AsstGlow,
    AsstLogoTick,
    /// the tour guide's buttons (Stop for now, Continue, Later, Finish, Open Appearance)
    TourAct(String),
    /// a press in the assistant's panel (assistant::call_for), "Ask"
    AsstAct(String, String),
    /// a key in its bar (assistant::nav), a row clicked, the words typed
    AsstKey(String),
    AsstPick(i32),
    AsstDraft(String),
    Ask,
    IslandFocusAt(i32),
    /// the ⋯ sheet (more.rs): (output, "toggle" | "escape" | "outside" | "close")
    IslandMore(String, String),
    /// the HUD list: an app's icon (mutes it)
    LevelMute(String),
    /// the music card's Cast: the Control Center's Cast page, on this screen
    OpenCast,
    /// the recording microphone's level (0..1), read while its card shows
    MicLevel(f32),
    PosTick,
    /// the player's position (s) and volume (None: it has none)
    Position(String, Option<f64>, Option<f64>),
    /// ResourceHover: (output, key, open, x, y)
    ResPopover(String, String, bool, f32, f32),
    /// the art's file and its pixels, decoded and shrunk off the loop (#369)
    Art(String, Option<std::path::PathBuf>, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>),
    /// an island picture fetched and decoded off the loop (Self::picture)
    Picture(String, Option<std::path::PathBuf>, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>),
}

struct BarEntry {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Bar,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    region_sent: String,
    layer: Layer,
    exclusive: i32,
    height: u32,
    hovered: bool,
    hover_open: bool,
    /// IslandAlertStack: the alerts came while it was hovered or pinned open:
    /// they're in a card under it (decided when they start)
    alerts_below: bool,
    had_event: bool,
    fs_open: bool,
    /// the window over its own spaces (Workspaces.start)
    start: i32,
    /// the current space when the strip was last made (pulled into view
    /// only when it changes: the arrows can page away from it)
    last_active: i32,
    /// it can be seen and pressed (not under a full-screen app)
    seen: bool,
    /// it was put over this full-screen app: it hides its items itself
    raised: bool,
    /// its lists, changed in place (a new model rebuilt every element: a
    /// press on a button lost when the row was made again under it)
    chips: Rows<ui::Chip>,
    entries: Rows<ui::Entry>,
    // what its models show last (so an unchanged refresh doesn't redraw)
    chips_key: String,
    live_key: String,
    alerts_key: String,
    /// the right side over its room (items::squeeze_step), what each step
    /// freed, and the width before the last one (measured on the next look)
    squeeze: u8,
    freed: [f32; items::SQUEEZE_MAX as usize],
    squeeze_from: Option<f32>,
    /// the island has the keyboard (an alert clicked: Esc dismisses the newest)
    keys: bool,
    /// the assistant's field is open in this island: the keyboard, Exclusive
    typing: bool,
    /// the island's width and height on Qt's spring (spring.rs), stepped
    /// once a frame by `size_tick` while they move
    size: Option<Rc<std::cell::RefCell<(spring::Spring, spring::Spring)>>>,
    size_tick: tessera_core::pacing::FrameTimer,
    /// the island's art picture was made for: art, size, scale (island_art)
    art_key: String,
    /// Material's pills over the wallpaper: the dark or light its Theme was
    /// last filled for, following the wallpaper under it (None: the system's)
    theme_dark: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
enum MenuKind {
    System,
    App,
    Window,
    /// a tray item's (key, its menu's path)
    Tray(String, String),
    Space(i32),
}

struct MenuEntry {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Menu,
    a11y: Option<crate::a11y::A11y>,
    open: bool,
    glass_sent: String,
    kind: MenuKind,
    rows: Vec<Row>,
    ui_rows: Rows<ui::MenuRow>,
    region_sent: String,
    /// the pointer is over the panel (autoClose waits)
    hovered: bool,
    /// a tray menu's open submenus: (dbusmenu id, its label), deepest last
    trail: Vec<(i32, String)>,
    /// a submenu asked for: how far down the panel its rows come from (its
    /// own row; 0 on the way back)
    drill: Option<f32>,
    /// a tray menu still showing what it had last time: nothing in it can be chosen yet
    waiting: bool,
}

impl MenuEntry {
    /// What this menu's item is remembered under
    fn anchor(&self) -> String {
        match &self.kind {
            MenuKind::System => "systemMenu".into(),
            MenuKind::App => "appMenu".into(),
            MenuKind::Window => "windowMenu".into(),
            MenuKind::Tray(key, _) => format!("tray:{key}"),
            MenuKind::Space(_) => String::new(),
        }
    }

    /// The box it grows out of, or goes back into (Anchored)
    fn set_from(&self, i: Option<anchors::Item>) {
        let i = i.unwrap_or_default();
        self.ui.set_from_x(i.x);
        self.ui.set_from_y(i.y);
        self.ui.set_from_w(i.w);
        self.ui.set_from_h(i.h);
        self.ui.set_from_r(i.r);
    }

    /// Other rows in the open menu: their stagger again
    fn restage(&self, from: f32) {
        self.ui.set_drill_y(from);
        self.ui.set_swapped(true);
        self.ui.set_rising(false);
        // (read, or it never was at 0)
        let _ = self.ui.get_clock();
        self.ui.set_rising(true);
    }

    /// The way back, into its item where that is now
    fn go_back(&mut self) {
        self.open = false;
        if !matches!(self.kind, MenuKind::Space(_)) && self.ui.get_from_w() > 0.0 && self.ui.get_openness() > 0.98 {
            self.set_from(anchors::item(&self.output, &self.anchor()));
        }
        self.ui.set_shown(false); // the close animation, then MenuClosed hides it
    }
}

#[derive(Default)]
pub struct Menubar {
    /// what of Hyprland's snapshot the bar shows, as it last drew it (a
    /// title-only change — a terminal's spinner — needn't redraw it)
    snap_key: String,
    /// the resources sampler asked for while an island is expanded (its last
    /// line shows CPU and memory: IslandStatus.qml's Resources.desktopUsers)
    island_res: bool,
    bars: Vec<BarEntry>,
    menu: Option<MenuEntry>,
    /// the shell's open panel, as last heard (a QML popover under an item)
    shell_open: String,
    names: HashMap<String, String>,
    clock: slint::Timer,
    sweep: slint::Timer,
    linger: slint::Timer,
    tray_timer: slint::Timer,
    island: Island,
    tray_open: bool,
    /// the tray item whose menu is open (its highlight)
    tray_menu: String,
    tray_images: HashMap<String, (tray::Icon, slint::Image)>,
    /// each tray item's menu as it last was: shown at once, before its app
    /// answers (it opened as "Loading…" and jumped to its size, 24 Dec)
    tray_rows: HashMap<String, Vec<Row>>,
    app_icons: HashMap<String, Option<slint::Image>>,
    pictures: HashMap<String, Option<slint::Image>>,
    /// how many pictures have come in from the decoder: part of the rows'
    /// keys, so a row drawn while its picture was on its way is drawn again
    /// once it's here (an earbuds alert first shown kept its plain glyph)
    pictures_in: u64,
    /// the shown player's art: (its address, the picture once loaded)
    art: (String, Option<slint::Image>),
    /// music paused: it stays in the island until then (Island.musicLingers)
    linger_until: f64,
    was_playing: bool,
    /// play/pause pressed: (player, the state shown, since) until the player
    /// says so too or 1.5 s pass (a browser takes a few hundred ms to; the
    /// button waited on it)
    play_shown: Option<(String, bool, std::time::Instant)>,
    /// the QML shell's activities (without music)
    live: Vec<Activity>,
    /// the wallpaper showing now, measured for the ink over it
    wall: wallpaper::Follow,
    /// the shown activity's controls and the island's alerts (with each
    /// alert's own lists, by uid), shared by every bar and changed in place
    ctl_rows: HashMap<String, Rows<ui::Ctl>>,
    /// the open card's captions lines (one kept model per place)
    lines_rows: HashMap<String, Rows<SharedString>>,
    /// the recording microphone's level meter: its source and parec
    meter: Option<(String, std::process::Child)>,
    /// when parec was last started (one that ended is started again, not
    /// more often than meter_may_restart allows)
    meter_at: Option<std::time::Instant>,
    act_rows_model: Rows<ui::ActRow>,
    alert_rows: Rows<ui::AlertRow>,
    alert_kids: HashMap<u64, (Rows<ui::Ring>, Rows<SharedString>, Rows<SharedString>, Rows<ui::AlertAct>)>,
    /// the open island's width for its alerts (alert_fit: each title whole, its actions in one row)
    alerts_w: f32,
    /// a menu closes 5 s after the pointer left it (Popover.autoClose)
    menu_timer: slint::Timer,
    /// the HUD's level, on Qt's spring (spring.rs: a new step keeps the
    /// bar's speed), in pixels of HUD_BAR_PX; stepped once a frame by `hud_tick`
    hud_spring: Option<std::rc::Rc<std::cell::RefCell<spring::Spring>>>,
    hud_tick: tessera_core::pacing::FrameTimer,
    /// the HUD's inline list (IslandLevels): open, and its lines
    levels_open: bool,
    /// its page: "" the list, "apps" App volumes
    levels_page: String,
    levels: Rows<ui::LevelRow>,
    /// the ⋯ sheet's Apps mixer (each app playing: its level, mute and
    /// output) and the output: the outputs listed under it, the app whose
    /// outputs are listed ("" none), its lines and what they were made from
    out_open: bool,
    mix_pick: String,
    /// the open island's ⋯ sheet (more.rs), and the open card's kind it's for
    more: more::Sheet,
    card_kind: String,
    mix: Rows<ui::LevelRow>,
    mix_key: String,
    /// the Recent list's lines (by hid)
    recent_rows: Rows<ui::RecentRow>,
    /// dictation's row (open by itself), its levels and its words (dictation.rs)
    dict: dictation::Card,
    dict_wave: dictation::Wave,
    dict_words: dictation::Words,
    /// the time shown (it stops counting when you stop)
    dict_secs: i64,
    /// the tile's seven bars and the pill's five, and the two lines of
    /// words (changed in place: a word keeps its element while it stays)
    dict_tile: Rows<f32>,
    dict_bars: Rows<f32>,
    dict_top: Rows<ui::DictWord>,
    dict_bottom: Rows<ui::DictWord>,
    /// the assistant's steps and its panel's rows (shared by the bars; only
    /// the focused screen's island shows them), the row chosen with the keys
    /// (-1: the field), the words in its bar, the stage they were typed in,
    /// app icons by name; its light (assistant.rs)
    asst_steps: Rows<ui::AsstStep>,
    asst_rows: Rows<ui::AsstRow>,
    /// the pinned island's chat (assistant_ui::chat_rows) and the words last sent to Read aloud
    asst_msgs: Rows<ui::AsstMsg>,
    /// Tessera's icon in the pinned island's header (core assistant_logo.rs):
    /// its frames, what they're for, their clock, the voice's level
    asst_logo: Option<tessera_core::assistant_logo::LogoAnim>,
    asst_logo_for: String,
    asst_logo_timer: slint::Timer,
    asst_logo_level: f32,
    asst_spoken: String,
    asst_panel: Vec<assistant::PanelRow>,
    asst_sel: i32,
    asst_draft: String,
    asst_stage: String,
    /// the screen it opened on ("" closed: the focused one)
    asst_output: String,
    asst_icons: HashMap<String, Option<slint::Image>>,
    asst_light: assistant::Light,
    /// folded to the island's pill, or open (assistant::Fold)
    asst_fold: assistant::Fold,
    /// the voice's levels while it listens (or the answer's while it's read
    /// aloud): the bar's waveform and the pill's
    asst_wave: dictation::Wave,
    asst_wave_rows: Rows<f32>,
    /// the island's glow as the hold's ripple reaches it (island only)
    asst_glow_timers: Vec<slint::Timer>,
    asst_pill_rows: Rows<f32>,
    /// the music card: where the song was (bus, seconds, when read) and the
    /// player's volume (None: it has none, the system's is used), read each
    /// second while an island is open with music (IslandFocusCard's positionChanged)
    position: mpris::Playhead,
    /// the player, whether it played and its song, as last seen (mpris::follow_playhead)
    head_seen: Option<(String, bool, String)>,
    player_volume: Option<f64>,
    saved_volume: f64,
    pos_timer: slint::Timer,
    /// the art made for the card's background: (its address, material?, the picture)
    bg_art: (String, u8, Option<slint::Image>),
    /// the distro's logo (menuIcon "distro"): its icon name and picture
    logo: (String, Option<slint::Image>),
    /// files dragged over a bar: its output, and whether the shelf item is under them
    drag: Option<(String, bool)>,
    /// Caffeine: the bar keeps the screen awake (MenuBar.qml's IdleInhibitor)
    inhibitor: Option<smithay_client_toolkit::reexports::protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1>,
    /// the output whose bar carries the inhibitor (remade on another bar
    /// when that one goes)
    inhibitor_on: String,
}

/// A ticking figure with every digit a 0: its width, measured, stays put
fn zeros(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect()
}

fn ms_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

#[allow(dead_code)]
fn send(st: &State, m: M) {
    let _ = st.tx.send(crate::Msg::Part(NAME, Box::new(m)));
}

/// What the alert rows are made from: a change makes them again (the
/// pictures that came in count: a picture decoded after its alert showed)
fn alerts_key(material: bool, alerts: &impl std::fmt::Debug, pictures_in: u64) -> String {
    format!("{material}{alerts:?}{pictures_in}")
}

fn load(path: &std::path::Path) -> Option<slint::Image> {
    slint::Image::load_from_path(path).ok()
}

/// An alert's height in the open island (AlertView's, a notification card's
/// at its usual two lines; a guess on the tall side)
fn alert_h(a: &ui::AlertRow) -> f32 {
    if a.hud {
        34.0
    } else if a.kind == "ringing" {
        68.0
    } else if a.card {
        88.0 + if a.headline.is_empty() { 0.0 } else { 34.0 } + if slint::Model::row_count(&a.card_buttons) > 0 { 34.0 } else { 0.0 }
    } else {
        // (the action row under the title: alert_fit)
        (if a.has_picture && !a.has_art { 60.0 } else { 52.0 }) + if a.sub2 { 8.0 } else { 0.0 } + if slint::Model::row_count(&a.acts) > 0 && !a.act_inline { 40.0 } else { 0.0 }
    }
}

/// rgb luminance of a colour (is the bar's text dark?)
fn luma(c: slint::Color) -> f32 {
    (0.2126 * c.red() as f32 + 0.7152 * c.green() as f32 + 0.0722 * c.blue() as f32) / 255.0
}

impl Menubar {
    /// The bars' input regions, glass shapes and accessibility, once a frame is drawn
    fn after_frame_drawn(&mut self, st: &mut State) {
        let cfg = Self::cfg(st);
        let mut changed = false;
        for b in &mut self.bars {
            let h = b.ui.get_hovered();
            if h != b.hovered {
                b.hovered = h;
                changed |= cfg.auto_hide;
            }
        }
        if changed {
            self.refresh(st);
        }
        self.asst_light.after_frame(st);
        let locked = st.shell.get::<ShellState>().is_some_and(|s| s.bool("locked"));
        for b in &mut self.bars {
            let keys = b.ui.get_island_keys();
            // (the assistant's field: the keyboard at once, without a click)
            // (the ⋯ sheet open: the same, so Esc reaches it)
            let typing = b.ui.get_island_typing() || b.ui.get_island_grab() || b.ui.get_name_asking();
            if keys != b.keys || typing != b.typing {
                b.keys = keys;
                b.typing = typing;
                b.surface.layer.set_keyboard_interactivity(if typing {
                    KeyboardInteractivity::Exclusive
                } else if keys {
                    KeyboardInteractivity::OnDemand
                } else {
                    KeyboardInteractivity::None
                });
                b.surface.layer.commit();
            }
            // (locked, or no frame of it is shown: its bars and title hold still)
            b.ui.set_unseen(locked || b.surface.unseen());
            if !b.surface.mapped.get() {
                continue;
            }
            let r = Self::region(b, &cfg);
            let key = format!("{r:?}");
            if key != b.region_sent {
                st.set_input_region(&b.surface, Some(&r));
                b.region_sent = key;
            }
            // (the assistant's bar and panel laid out: the window grows for them, or back)
            let height = Self::bar_height(st, b, &cfg);
            if height != b.height {
                b.height = height;
                b.surface.show(0, height);
            }
        }
        let kbd = st.keyboard_surface();
        for b in &mut self.bars {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &b.surface));
            if let Some(a) = b.a11y.as_mut() {
                a.update(false, f);
            }
        }
        if let Some(m) = self.menu.as_mut() {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &m.surface));
            if let Some(a) = m.a11y.as_mut() {
                a.update(false, f);
            }
            if m.open && m.surface.mapped.get() {
                // (seen open: from now on it moves to a new place or size)
                if m.ui.get_openness() > 0.0 {
                    m.ui.set_gliding(true);
                }
                // the whole screen takes the pointer: a click outside the panel
                // closes it; one on the bar's strip is passed on to the bar
                let (w, h) = m.surface.logical_size();
                let r = [(0, 0, w as i32, h as i32)];
                let key = format!("{r:?}");
                if key != m.region_sent {
                    st.set_input_region(&m.surface, Some(&r));
                    m.region_sent = key;
                }
            }
        }
        if !st.shell.plugin || st.shell.look.material {
            return;
        }
        let look = st.shell.look.clone();
        let strip = cfg.background || cfg.auto_hide;
        for b in &mut self.bars {
            if !b.surface.mapped.get() {
                continue;
            }
            let ui = &b.ui;
            let (w, _) = b.surface.logical_size();
            let mut shapes: Vec<tessera_core::theme::GlassShape> = Vec::new();
            // (auto-hide: it slides and fades with the bar's content; it came
            // and went whole on the first frame, 24 Dec)
            let strip_o = ui.get_strip_o();
            if strip && ui.get_chrome() && strip_o > 0.01 {
                shapes.push(theme::shadow_margin(theme::glass_shape(&look, 0.0, ui.get_strip_y(), w as f32, BAR_H as f32, 0.0, strip_o, 1.0), 0.0));
            }
            // the island: glass under its lower rim as it opens
            let fade = ui.get_isl_fade();
            if cfg.island && fade > 0.01 && ui.get_revealed() {
                shapes.push(theme::shadow_margin(theme::glass_shape(&look, ui.get_isl_x(), ui.get_isl_y(), ui.get_isl_w(), ui.get_isl_h(), ui.get_isl_r(), fade, 1.0), 16.0));
            }
            // (the assistant's results are inside the island's shape: its
            // glass is the island's, one shape, not a second panel's)
            // the hover tip
            let o = ui.get_tip_o();
            if o > 0.01 {
                shapes.push(theme::glass_shape(&look, ui.get_tip_x(), ui.get_tip_y(), ui.get_tip_w(), ui.get_tip_h(), 10.0, o, 0.35));
            }
            let key = format!("{shapes:?}");
            if key != b.glass_sent {
                st.shell.glass.set(&b.output, BAR_NS, &shapes);
                b.glass_sent = key;
            }
        }
        if let Some(m) = &mut self.menu {
            if !m.surface.mapped.get() {
                return;
            }
            let ui = &m.ui;
            // (as drawn, on its way out of its item or back into it: Anchored)
            let opacity = ui.get_panel_opacity();
            let shape = theme::glass_shape(&look, ui.get_panel_x(), ui.get_panel_y(), ui.get_panel_width(), ui.get_panel_height(), ui.get_panel_radius(), opacity, 0.35);
            let key = format!("{shape:?}");
            if key != m.glass_sent {
                st.shell.glass.set(&m.output, MENU_NS, if opacity > 0.002 { std::slice::from_ref(&shape) } else { &[] });
                m.glass_sent = key;
            }
        }
    }

    /// The bar's window height: the island's room (taller while the
    /// assistant's bar and panel need it: assistant::window_h), or the tip's
    fn bar_height(st: &State, b: &BarEntry, cfg: &settings::Bar) -> u32 {
        if !cfg.island {
            return TIP_H;
        }
        let screen_h = crate::surfaces::kit::screen_named(st, &b.output).map_or(1080.0, |s| s.1);
        // (the ⋯ sheet open: the whole screen, as the assistant's, more.rs)
        // (and the level row's list open in the card under the island: past ISLAND_H)
        let need = if b.ui.get_island_grab() || (b.alerts_below && b.ui.get_levels_open()) { 100000.0 } else { b.ui.get_asst_need_h() };
        assistant::window_h(ISLAND_H, need, screen_h, b.height)
    }

    fn spec<'a>(output: &'a WlOutput, name: &'a str, height: u32, exclusive: i32, layer: Layer) -> Spec<'a> {
        Spec {
            layer,
            namespace: BAR_NS,
            output: Some((output, name)),
            anchor: Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
            size: (0, height),
            exclusive,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        }
    }

    /// The parts of Hyprland's snapshot the bar draws from (the window's
    /// title only when the bar shows it)
    fn snap_key(st: &State) -> String {
        let Some(s) = st.shell.get::<Snapshot>() else { return String::new() };
        let title = if Self::cfg(st).window_title { s.window.title.as_str() } else { "" };
        let clients: Vec<(i32, i32, bool)> = s.clients.iter().map(|c| (c.workspace.id, c.fullscreen as i32, c.hidden)).collect();
        format!("{:?}|{:?}|{}|{}|{}|{}|{:?}", s.workspaces, s.active, s.class, s.focused, s.window.address, title, clients)
    }

    fn cfg(st: &State) -> settings::Bar {
        settings::bar(&st.shell.cfg)
    }

    fn shell_state(st: &State) -> ShellState {
        st.shell.get::<ShellState>().cloned().unwrap_or_default()
    }

    fn app_name(&mut self, class: &str) -> String {
        if class.is_empty() {
            return "Desktop".to_string();
        }
        // tessera-ui's own windows (Apps.qml's activeName names the shell's)
        match class {
            "tessera-settings" => return "System Settings".to_string(),
            "tessera-appstore" => return "Software".to_string(),
            _ => {}
        }
        self.names
            .entry(class.to_string())
            .or_insert_with(|| {
                desktop_name(class).unwrap_or_else(|| {
                    let mut c = class.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                })
            })
            .clone()
    }

    fn app_icon(&mut self, class: &str) -> Option<slint::Image> {
        self.app_icons.entry(class.to_string()).or_insert_with(|| crate::icon_theme::for_class(class).and_then(|p| load(&p))).clone()
    }

    fn picture(&mut self, src: &str) -> Option<slint::Image> {
        if src.is_empty() {
            return None;
        }
        if let Some(hit) = self.pictures.get(src) {
            return hit.clone();
        }
        // (web art is fetched on the pool, never here: it shows once it's
        // here, M::Picture. A fetch here froze the shell up to 8 s, audit #12;
        // a file on this computer is decoded there too, #369)
        let path = match mpris::art_now(src) {
            mpris::ArtNow::Ready(p) => p.or_else(|| src.starts_with('/').then(|| std::path::PathBuf::from(src))),
            mpris::ArtNow::Fetch => {
                if let Some(tx) = tessera_core::shell::loop_sender() {
                    let url = src.to_string();
                    // (a browser's file: on its own drive's thread, as below)
                    let at = std::path::PathBuf::from(src.strip_prefix("file://").unwrap_or("/"));
                    tessera_core::away::run(&at, move || {
                        let path = mpris::art_file(&url);
                        let px = path.as_deref().and_then(|p| tessera_core::picture::decode_rgba(p, tessera_core::picture::RGBA_MOST));
                        let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::Picture(url, path, px))));
                    });
                }
                return None;
            }
        };
        if self.pictures.len() > 64 {
            self.pictures.clear();
        }
        // (none until it's decoded: M::Picture puts it here)
        self.pictures.insert(src.to_string(), None);
        let path = path?;
        let tx = tessera_core::shell::loop_sender()?;
        let url = src.to_string();
        // (on its own drive's thread when that isn't this machine's: one that
        // doesn't answer mustn't hold the pool; away.rs)
        let at = path.clone();
        tessera_core::away::run(&at, move || {
            let px = tessera_core::picture::decode_rgba(&path, tessera_core::picture::RGBA_MOST);
            let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::Picture(url, Some(path), px))));
        });
        None
    }

    fn tray_image(&mut self, item: &tray::TrayItem) -> slint::Image {
        if let Some((icon, img)) = self.tray_images.get(&item.key) {
            if icon == &item.icon {
                return img.clone();
            }
        }
        let img = match &item.icon {
            tray::Icon::File(p) => load(p).unwrap_or_default(),
            tray::Icon::Pixels(w, h, rgba) => {
                // (the size checked in usize again here: a wrong one draws nothing, never panics)
                let need = (*w as usize).checked_mul(*h as usize).and_then(|n| n.checked_mul(4));
                if *w == 0 || *h == 0 || *w > tray::MAX_PIXMAP as u32 || *h > tray::MAX_PIXMAP as u32 || !need.is_some_and(|n| rgba.len() >= n) {
                    slint::Image::default()
                } else {
                    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(*w, *h);
                    buf.make_mut_bytes().copy_from_slice(&rgba[..need.unwrap_or(0)]);
                    slint::Image::from_rgba8(buf)
                }
            }
            tray::Icon::None => slint::Image::default(),
        };
        self.tray_images.insert(item.key.clone(), (item.icon.clone(), img.clone()));
        img
    }

    /// Music, as an activity: playing, or paused for less than a minute
    /// Playing, as shown: a play/pause just pressed counts before the player says so
    fn shown_playing(&self, p: &mpris::Player) -> bool {
        match &self.play_shown {
            Some((bus, want, t)) if *bus == p.bus && t.elapsed() < std::time::Duration::from_millis(1500) => *want,
            _ => p.playing,
        }
    }

    fn music(&mut self, st: &State) -> Option<Activity> {
        let players = st.shell.get::<Players>()?;
        let p = players.chosen()?;
        let now = ms_now();
        if self.shown_playing(p) || (!p.track.title.is_empty() && now < self.linger_until) {
            Some(Activity { kind: "music".into(), icon: "music-notes".into(), title: if p.track.title.is_empty() { "Playing".into() } else { p.track.title.clone() }, ..Default::default() })
        } else {
            None
        }
    }

    fn update_activities(&mut self, st: &State) {
        let m = self.music(st);
        let acts = island::with_music(self.live.clone(), m);
        self.island.set_activities(acts);
    }

    /// The shown player changed: its art (fetched off the UI thread when it's on the web)
    fn follow_art(&mut self, st: &State) {
        let url = st.shell.get::<Players>().and_then(|p| p.chosen()).map(|p| p.track.art_url.clone()).unwrap_or_default();
        if url == self.art.0 {
            return;
        }
        // (the picture before stays until this one's is here, M::Art: without
        // one the open island lost its cover and shrank, at every song)
        self.art.0 = url.clone();
        if url.is_empty() {
            self.art.1 = None;
            return;
        }
        let tx = st.tx.clone();
        std::thread::spawn(move || {
            let path = mpris::art_file(&url);
            // (decoded and shrunk here, not on the loop: #369)
            let px = path.as_deref().and_then(|p| tessera_core::picture::decode_rgba(p, tessera_core::picture::RGBA_MOST));
            let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::Art(url, path, px))));
        });
    }

    /// The wallpaper showing now (the still, the time-of-day step, a live
    /// one's poster) changed: measure it (the ink over it). `force`: look
    /// now, else at most every 20 s (the clock calls it)
    fn follow_wallpaper(&mut self, st: &State, force: bool) {
        self.wall.check(&st.shell.cfg, st.shell.look.material, &st.tx, force);
    }

    /// The controls' list for an activity in one place (the pill, the card,
    /// a row): one kept model each, changed in place
    fn ctl_model(&mut self, key: &str, v: Vec<ui::Ctl>) -> ModelRc<ui::Ctl> {
        let rows = self.ctl_rows.entry(key.to_string()).or_default();
        rows.set(v);
        rows.model()
    }

    /// An activity as the island draws it, in one of its places, each with
    /// its own controls: the open "card" (every control), or the pieces the
    /// "pill" and the assistant's "badge" show
    fn live_struct(&mut self, st: &State, a: Option<&Activity>, slot: &str, cfg: &settings::Bar, material: bool, roles: &ui::Theme) -> ui::Live {
        let all = slot == "card";
        let Some(a) = a.cloned() else {
            let controls = self.ctl_model(slot, Vec::new());
            return ui::Live { controls, ..Default::default() };
        };
        let tint_of = |c: &str| -> slint::Color {
            let c = island::color(c).unwrap_or(roles.get_accent());
            if material {
                if island::is_red(c) {
                    roles.get_m3_error()
                } else {
                    roles.get_m3_primary()
                }
            } else {
                c
            }
        };
        if a.kind == "music" {
            let players = st.shell.get::<Players>().cloned().unwrap_or_default();
            let Some(p) = players.chosen() else {
                let controls = self.ctl_model(slot, Vec::new());
                return ui::Live { controls, ..Default::default() };
            };
            let ctl = |icon: &str, on: bool, name: &str| ui::Ctl { icon: glyph(icon).into(), fill: true, on, danger: false, name: name.into() };
            let mut controls = Vec::new();
            if all || cfg.shows("music", "prev") {
                controls.push(ctl("skip-back", p.can_prev, "Previous"));
            }
            if all || cfg.shows("music", "play") {
                let playing = self.shown_playing(&p);
                controls.push(ctl(if playing { "pause" } else { "play" }, true, if playing { "Pause" } else { "Play" }));
            }
            if all || cfg.shows("music", "next") {
                controls.push(ctl("skip-forward", p.can_next, "Next"));
            }
            let art = self.art.1.clone();
            let controls = self.ctl_model(slot, controls);
            let cast = st.shell.get::<ShellState>().map(|s| s.get("cast").clone()).unwrap_or_default();
            return ui::Live {
                kind: "music".into(),
                icon: glyph("music-notes").into(),
                tint: tint_of(""),
                // (LiveInfo.title: "Playing" without a title)
                title: (if p.track.title.is_empty() { "Playing" } else { p.track.title.as_str() }).into(),
                // ("artist · album", the overlay card's second line)
                artist: [p.track.artist.as_str(), p.track.album.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ").into(),
                time: SharedString::new(),
                time_shape: SharedString::new(),
                has_art: art.is_some(),
                art: art.unwrap_or_default(),
                playing: self.shown_playing(&p),
                show_lead: cfg.shows("music", "art"),
                show_title: cfg.shows("music", "title"),
                show_time: false,
                show_bars: cfg.shows("music", "bars"),
                // (the title's glide reads the animation tick every frame:
                // none under Reduce motion, the battery saver, or the low
                // battery hold that stops the dancing bars)
                show_scroll: cfg.shows("music", "scroll") && !spring::still(&st.shell.cfg, tessera_core::saver::on()) && !st.shell.get::<Battery>().is_some_and(|b| b.present && !b.charging && b.state != 1 && b.state != 4 && b.percent / 100.0 < 0.3),
                controls,
                seekable: p.track.length > 0,
                progress: if p.track.length > 0 { (self.position_now(p) / (p.track.length as f64 / 1e6)).clamp(0.0, 1.0) as f32 } else { 0.0 },
                pos: mmss(self.position_now(p)).into(),
                rem: format!("-{}", mmss((p.track.length as f64 / 1e6 - self.position_now(p)).max(0.0))).into(),
                pos_shape: zeros(&mmss(self.position_now(p))).into(),
                rem_shape: zeros(&format!("-{}", mmss((p.track.length as f64 / 1e6 - self.position_now(p)).max(0.0)))).into(),
                volume: self.volume_now(st) as f32,
                muted: self.muted_now(st),
                app_name: desktop_name(&p.identity).unwrap_or_else(|| p.identity.clone()).into(),
                has_bg_art: self.bg_art.2.is_some(),
                bg_art: self.bg_art.2.clone().unwrap_or_default(),
                // (island.playerLayout "side": the small player; Cast when there are TVs or it casts)
                side: st.shell.cfg["island"]["playerLayout"].as_str() == Some("side"),
                faded: self.bg_art.1 == 2 && st.shell.cfg["island"]["playerLayout"].as_str() != Some("side"),
                cast_shown: cast["active"].as_bool().unwrap_or(false) || cast["devices"].as_array().is_some_and(|d| !d.is_empty()),
                casting: cast["active"].as_bool().unwrap_or(false),
                cast_name: cast["device"]["name"].as_str().unwrap_or("").into(),
                ..Default::default()
            };
        }
        let name = |names: &Vec<String>, k: usize| names.get(k).cloned().unwrap_or_default();
        let list: Vec<ui::Ctl> = if all {
            a.all.iter().enumerate().map(|(k, (_, i, f, on, d))| ui::Ctl { icon: glyph(i).into(), fill: *f, on: *on, danger: *d, name: name(&a.all_names, k).into() }).collect()
        } else {
            a.controls.iter().enumerate().map(|(k, (i, f, on, d))| ui::Ctl { icon: glyph(i).into(), fill: *f, on: *on, danger: *d, name: name(&a.names, k).into() }).collect()
        };
        let controls = self.ctl_model(slot, list);
        // (a call's app icon, by its icon name or path)
        let app_icon = Some(a.app_icon.as_str()).filter(|n| !n.is_empty()).and_then(|n| {
            let n = n.strip_prefix("file://").unwrap_or(n);
            if n.starts_with('/') { tessera_core::away::file(std::path::Path::new(n)) } else { crate::icon_theme::find(n, None).or_else(|| crate::icon_theme::find(&n.to_lowercase(), None)) }
        }).and_then(|p| load(&p));
        let lines = self.lines_rows.entry(slot.to_string()).or_default();
        lines.set(a.lines.iter().map(|l| SharedString::from(l.as_str())).collect());
        let lines = lines.model();
        ui::Live {
            kind: a.kind.as_str().into(),
            icon: crate::icons::glyph_or(&a.icon, "circle").into(),
            tint: tint_of(&a.color),
            title: a.title.as_str().into(),
            artist: SharedString::new(),
            // (the open card's second line: LiveInfo.detail, else the time)
            time: a.time.as_str().into(),
            time_shape: zeros(&a.time).into(),
            art: slint::Image::default(),
            has_art: false,
            playing: false,
            show_lead: a.show_lead,
            show_title: a.show_title,
            show_time: a.show_time,
            show_bars: false,
            controls,
            progress: a.progress,
            caption: a.caption.as_str().into(),
            detail: a.detail.as_str().into(),
            has_app_icon: app_icon.is_some(),
            app_icon: app_icon.unwrap_or_default(),
            lines,
            fine_ms: a.fine.map_or(0, |f| f.0 as i32),
            fine_running: a.fine.is_some_and(|f| f.1),
            wordy: a.wordy(),
            build: a.build,
            built: a.built,
            // (recording: grey while paused; its microphone's level under the card)
            paused: a.icon == "pause-circle",
            mic: a.kind == "recording" && !st.shell.cfg["recorder"]["mic"].as_str().unwrap_or("").is_empty(),
            ..Default::default()
        }
    }

    /// All at once (island.activityMode "all"): every activity but music as
    /// a row (IslandActivity), without "reset"
    fn act_rows(&mut self, material: bool, roles: &ui::Theme, card: &str) -> Vec<ui::ActRow> {
        // (not the card's (the music's, else the focused one's), nor dictation's)
        let acts: Vec<Activity> = self.island.activities.iter().filter(|a| a.kind != card && a.kind != "music" && a.kind != "dictation").cloned().collect();
        acts.iter()
            .map(|a| {
                let raw = island::color(&a.color).unwrap_or(roles.get_accent());
                let list = a.all.iter().enumerate().filter(|(_, c)| c.0 != "reset").map(|(k, (_, i, f, on, d))| ui::Ctl { icon: glyph(i).into(), fill: *f, on: *on, danger: *d, name: a.all_names.get(k).cloned().unwrap_or_default().into() }).collect();
                let controls = self.ctl_model(&format!("row:{}", a.kind), list);
                ui::ActRow {
                    kind: a.kind.as_str().into(),
                    icon: crate::icons::glyph_or(&a.icon, "circle").into(),
                    tint: if material && !island::is_red(raw) { roles.get_m3_primary() } else { raw },
                    title: a.title.as_str().into(),
                    detail: if a.detail.is_empty() { a.time.as_str() } else { a.detail.as_str() }.into(),
                    progress: a.progress,
                    build: a.build,
                    built: a.built,
                    controls,
                    lines: {
                        let n = a.lines.len();
                        let rows: Vec<SharedString> = a.lines[n.saturating_sub(3)..].iter().map(|l| SharedString::from(l.as_str())).collect();
                        let m = self.lines_rows.entry(format!("row:{}", a.kind)).or_default();
                        m.set(rows);
                        m.model()
                    },
                }
            })
            .collect()
    }

    fn alert_rows(&mut self, material: bool, roles: &ui::Theme) -> Vec<ui::AlertRow> {
        let alerts = self.island.alerts.clone();
        self.alert_kids.retain(|uid, _| alerts.iter().any(|a| a.uid == *uid));
        // (alert_fit: the island as wide as its widest alert needs, then each
        // one's actions fitted to that, in one row)
        let acts_of = |e: &serde_json::Value| -> Vec<alert_fit::Act> {
            let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
            if s("kind") == "hud" || s("kind") == "ringing" || e["card"].is_object() {
                return Vec::new();
            }
            let more: Vec<String> = e["more"].as_array().map(|m| m.iter().map(|x| x["text"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
            alert_fit::acts(&s("action"), &s("action2"), &more)
        };
        let trailing = |e: &serde_json::Value| -> f32 {
            match e["batteries"].as_array().map_or(0, |p| p.len()) {
                0 if e["battery"].as_f64().is_some() => 34.0,
                0 => 0.0,
                1 => 34.0,
                n => n as f32 * 28.0 + (n - 1) as f32 * 6.0,
            }
        };
        self.alerts_w = alerts
            .iter()
            .filter(|al| al.event["kind"].as_str() != Some("hud") && al.event["kind"].as_str() != Some("ringing") && !al.event["card"].is_object())
            .map(|al| alert_fit::plan(al.event["title"].as_str().unwrap_or(""), al.event["subtitle"].as_str().unwrap_or(""), trailing(&al.event), &acts_of(&al.event)).w)
            .fold(alert_fit::MIN_W, f32::max);
        let shared_w = self.alerts_w;
        alerts
            .iter()
            .map(|al| {
                let e = &al.event;
                let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
                let kind = s("kind");
                let raw = island::color(&s("color")).unwrap_or(roles.get_accent());
                let tint = if material { if island::is_red(raw) { roles.get_m3_error() } else { roles.get_m3_primary() } } else { raw };
                let value = e["value"].as_f64();
                let ringed = matches!(kind.as_str(), "charging" | "battery" | "timer" | "temperature") && value.is_some();
                let ring_color = |v: f64| if v <= 0.2 { roles.get_danger() } else if material { roles.get_m3_primary() } else { roles.get_success() };
                let mut rings: Vec<ui::Ring> = Vec::new();
                if let Some(parts) = e["batteries"].as_array().filter(|p| !p.is_empty()) {
                    for p in parts {
                        let v = p["value"].as_f64().unwrap_or(0.0);
                        rings.push(ui::Ring { arc: island::arc(17.0, 17.0, 15.0, v as f32).into(), color: ring_color(v), text: format!("{}", (v * 100.0).round()).into(), label: p["label"].as_str().unwrap_or("").into() });
                    }
                } else if let Some(v) = e["battery"].as_f64() {
                    rings.push(ui::Ring { arc: island::arc(17.0, 17.0, 15.0, v as f32).into(), color: ring_color(v), text: format!("{}", (v * 100.0).round()).into(), label: SharedString::new() });
                }
                let card = &e["card"];
                let picture = self.picture(&s("picture"));
                let art = self.picture(&s("art"));
                let call = &e["call"];
                let app_icon = card["appIcon"].as_str().or(call["appIcon"].as_str()).filter(|n| !n.is_empty()).and_then(|n| {
                    let n = n.strip_prefix("file://").unwrap_or(n);
                    if n.starts_with('/') { tessera_core::away::file(std::path::Path::new(n)) } else { crate::icon_theme::find(n, None).or_else(|| crate::icon_theme::find(&n.to_lowercase(), None)) }
                }).and_then(|p| load(&p));
                let call_photo = self.picture(call["photo"].as_str().unwrap_or(""));
                let sub_color = island::color(&s("subtitleColor"));
                let card_buttons: Vec<SharedString> = card["buttons"].as_array().map(|m| m.iter().take(2).map(|x| SharedString::from(x["text"].as_str().unwrap_or(""))).collect()).unwrap_or_default();
                let more: Vec<SharedString> = e["more"].as_array().map(|m| m.iter().map(|x| SharedString::from(x["text"].as_str().unwrap_or(""))).collect()).unwrap_or_default();
                let kids = self.alert_kids.entry(al.uid).or_default().clone();
                kids.0.set(rings);
                kids.1.set(more);
                kids.2.set(card_buttons);
                // (one row or two: alert_fit::plan alone, placed in the shared width)
                let alone = alert_fit::plan(&s("title"), &s("subtitle"), trailing(e), &acts_of(e));
                let plan = alert_fit::place(&s("subtitle"), trailing(e), &alone.shown, alone.inline, shared_w);
                let act_inline = plan.inline;
                let act_w = plan.widths.first().copied().unwrap_or(0.0);
                let sub2 = plan.sub_lines > 1;
                kids.3.set(plan.shown.iter().zip(&plan.widths).map(|(x, w)| ui::AlertAct { label: x.label.as_str().into(), key: x.key.as_str().into(), role: x.role.index(), w: *w }).collect());
                ui::AlertRow {
                    uid: al.uid as i32,
                    kind: kind.as_str().into(),
                    icon: crate::icons::glyph_or(&s("icon"), "bell").into(),
                    tint,
                    title: s("title").into(),
                    subtitle: s("subtitle").into(),
                    sub_color: sub_color.unwrap_or_default(),
                    has_sub_color: sub_color.is_some(),
                    ringed,
                    // (IslandGlyph: Wi-Fi joined fills its arcs in; these ripple)
                    wifi: kind == "network" && s("icon") == "wifi-high",
                    ripple: ["device", "usb", "display", "custom", "notification"].contains(&kind.as_str()) || (kind == "network" && s("icon") != "wifi-high" && e["ripple"].as_bool().unwrap_or(false)),
                    ring_arc: island::arc(22.0, 22.0, 20.0, value.unwrap_or(0.0) as f32).into(),
                    rings: kids.0.model(),
                    action: s("action").into(),
                    action2: s("action2").into(),
                    more: kids.1.model(),
                    card_buttons: kids.2.model(),
                    acts: kids.3.model(),
                    act_w,
                    act_inline,
                    sub2,
                    has_picture: picture.is_some(),
                    picture: picture.unwrap_or_default(),
                    has_art: art.is_some(),
                    art: art.unwrap_or_default(),
                    card: card.is_object(),
                    headline: s("headline").into(),
                    card_name: card["name"].as_str().unwrap_or("").into(),
                    card_time: card["time"].as_str().unwrap_or("").into(),
                    card_text: card["text"].as_str().unwrap_or("").into(),
                    card_initials: card["initials"].as_str().unwrap_or("").into(),
                    has_app_icon: app_icon.is_some(),
                    app_icon: app_icon.unwrap_or_default(),
                    hud: kind == "hud",
                    hud_of: e["hud"].as_str().unwrap_or("volume").into(),
                    hud_value: value.unwrap_or(0.0) as f32,
                    device: s("device").into(),
                    leaving: al.leaving,
                    delay: al.delay as i64,
                    call_name: call["name"].as_str().unwrap_or(e["title"].as_str().unwrap_or("")).into(),
                    call_app: call["app"].as_str().unwrap_or(e["subtitle"].as_str().unwrap_or("")).into(),
                    call_initials: call["initials"].as_str().unwrap_or("").into(),
                    call_open_only: call["openOnly"].as_bool().unwrap_or(false),
                    has_call_photo: call_photo.is_some(),
                    call_photo: call_photo.unwrap_or_default(),
                }
            })
            .collect()
    }

    /// What the music card's Apps row is made from (a change: made again)
    fn mix_source_key(&self, st: &State) -> String {
        let snd = st.shell.get::<tessera_core::services::audio::Sound>().cloned().unwrap_or_default();
        let sinks: Vec<(u32, &str)> = snd.sinks.iter().map(|d| (d.index, d.name.as_str())).collect();
        format!("{}{}{}{:?}{:?}", self.out_open, self.mix_pick, snd.default_sink, tessera_core::services::appmix::apps(&snd, true), sinks)
    }

    /// The ⋯ sheet's mixer: each app playing (its icon mutes it, its level,
    /// its output button), under the app picked the outputs to move it to;
    /// then the output in use (a click lists the others to switch to)
    fn mix_rows(&mut self, st: &State) -> Vec<ui::LevelRow> {
        use tessera_core::services::{appmix, audio};
        let snd = st.shell.get::<audio::Sound>().cloned().unwrap_or_default();
        let apps = appmix::apps(&snd, true);
        self.mix_key = self.mix_source_key(st);
        if !apps.iter().any(|a| a.key == self.mix_pick) {
            self.mix_pick.clear();
        }
        let mut v = Vec::new();
        let n = apps.len();
        let pickable = snd.sinks.len() > 1;
        // (an app picked: it alone, with its outputs; else the first few)
        let shown: Vec<&appmix::App> = if self.mix_pick.is_empty() { apps.iter().take(MIX_APPS).collect() } else { apps.iter().filter(|a| a.key == self.mix_pick).collect() };
        for a in shown {
            let pic = self.app_icon(&a.icon);
            v.push(ui::LevelRow {
                id: format!("app:{}", a.key).into(),
                kind: "mixapp".into(),
                title: a.name.as_str().into(),
                icon: glyph("app-window").into(),
                value: if a.muted { 0.0 } else { a.volume.min(1.0) as f32 },
                muted: a.muted,
                on: self.mix_pick == a.key,
                has_pic: pic.is_some(),
                pic: pic.unwrap_or_default(),
                sub: appmix::output_label(a, &snd).into(),
                sub_icon: if pickable { glyph(appmix::app_output_icon(a, &snd)).into() } else { Default::default() },
            });
            if self.mix_pick == a.key && pickable {
                for d in &snd.sinks {
                    v.push(ui::LevelRow {
                        id: format!("mixto:{}\u{1f}{}", a.key, d.name).into(),
                        kind: "mixout".into(),
                        title: audio::name_of(d).into(),
                        icon: glyph(appmix::output_icon(appmix::output_kind(d))).into(),
                        on: a.sink() == Some(d.index),
                        ..Default::default()
                    });
                }
            }
        }
        if self.mix_pick.is_empty() && n > MIX_APPS {
            v.push(ui::LevelRow { id: "mix:more".into(), kind: "mixmore".into(), title: format!("+{} more in Quick Settings", n - MIX_APPS).into(), ..Default::default() });
        }
        // the output in use; a click lists them all (a tick on this one)
        if let Some(d) = snd.sink() {
            v.push(ui::LevelRow {
                id: "out:toggle".into(),
                kind: "outhead".into(),
                title: audio::name_of(d).into(),
                icon: glyph(appmix::output_icon(appmix::output_kind(d))).into(),
                on: self.out_open && pickable,
                // (only one output: nothing to pick, no caret)
                sub: if pickable { "pick".into() } else { Default::default() },
                ..Default::default()
            });
            if self.out_open && pickable {
                for o in &snd.sinks {
                    v.push(ui::LevelRow {
                        id: format!("sink:{}", o.name).into(),
                        kind: "mixout".into(),
                        title: audio::name_of(o).into(),
                        icon: glyph(appmix::output_icon(appmix::output_kind(o))).into(),
                        on: o.name == snd.default_sink,
                        ..Default::default()
                    });
                }
            }
        }
        v
    }

    /// Push the data into every bar
    fn refresh(&mut self, st: &mut State) {
        let mix = self.mix_rows(st);
        self.mix.set_keyed(mix, |l| l.id.clone());
        let snapshot = st.shell.get::<Snapshot>().cloned().unwrap_or_default();
        let bat = st.shell.get::<Battery>().cloned().unwrap_or_default();
        let wifi = st.shell.get::<Wifi>().cloned().unwrap_or_default();
        let bt = st.shell.get::<Bluetooth>().cloned().unwrap_or_default();
        let players = st.shell.get::<Players>().cloned().unwrap_or_default();
        let tray_now = st.shell.get::<Tray>().cloned().unwrap_or_default();
        let shell = Self::shell_state(st);
        let high_contrast = st.shell.look.contrast > 0;
        let cfg = Self::cfg(st);
        let material = st.shell.look.material;
        let class = snapshot.class.clone();
        let app_name = self.app_name(&class);
        let (short, long) = settings::clock_formats(&st.shell.cfg);
        let (clock, clock_long) = (now(&short), now(&long));
        let logo = settings::menu_icon(&st.shell.cfg);
        let now_ms = ms_now();
        // the bar's look over the wallpaper (MenuBar.qml: opaque, wallInk, pills)
        let opaque = cfg.background || cfg.auto_hide;
        let pills = material && !opaque;
        let pinned = shell.bool("island.pinned");
        let fs_mode = if shell.str("island.fsMode").is_empty() { "show".to_string() } else { shell.str("island.fsMode").to_string() };
        // (only the icons still there: a key holds the app's bus name, so each
        // start of a tray app left its last icon here; 24 Dec)
        self.tray_images.retain(|k, _| tray_now.items.iter().any(|t| t.key == *k));
        self.tray_rows.retain(|k, _| tray_now.items.iter().any(|t| t.key == *k));
        let tray_images: HashMap<String, slint::Image> = tray_now.items.clone().iter().map(|t| (t.key.clone(), self.tray_image(t))).collect();
        let bases: BTreeMap<String, i32> = shell.get("spaces.bases").as_object().map(|o| o.iter().filter_map(|(k, v)| v.as_i64().map(|b| (k.clone(), b as i32))).collect()).unwrap_or_default();
        let labels: BTreeMap<i32, String> = shell.get("spaces.labels").as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string()))).collect()).unwrap_or_default();
        // (the numbers the chips say, as Overview's: workspaces.numbering)
        let mut space_numbers = tessera_core::wm::spaces::Info::from_json(shell.get("spaces"), cfg.workspace_count);
        space_numbers.open = cfg.spaces_open;
        space_numbers.renumber(&snapshot);
        let open_menu = self.menu.as_ref().filter(|m| m.open).map(|m| (m.output.clone(), m.kind.clone()));
        let tray_menu = match &open_menu {
            Some((_, MenuKind::Tray(k, _))) => k.clone(),
            _ => String::new(),
        };
        let event = self.island.event().cloned();
        let has_card = self.island.has_card();
        // the art for the music card's background / the island (made once per picture and look)
        // (0: Glass, the island's art; 1: Material, blurred; 2: Glass, playerArt "faded": its edges faded out)
        let art_mode = if material { 1 } else if st.shell.cfg["island"]["playerArt"].as_str() == Some("faded") { 2 } else { 0 };
        if self.bg_art.0 != self.art.0 || self.bg_art.1 != art_mode {
            self.bg_art = (self.art.0.clone(), art_mode, self.art.1.as_ref().and_then(|a| background_art(a, art_mode)));
            for b in &mut self.bars {
                b.live_key.clear();
            }
        }
        let island_art = !material
            && st.shell.cfg["island"]["playerArt"].as_str().unwrap_or("island") == "island"
            && st.shell.cfg["island"]["playerLayout"].as_str().unwrap_or("overlay") != "side"
            && self.bg_art.2.is_some()
            && (if cfg.activity_mode == "all" { self.island.activities.iter().any(|a| a.kind == "music") } else { self.island.primary().is_some_and(|a| a.kind == "music") });
        // the distro's logo for the system menu (menuIcon "distro")
        let logo_name = if st.shell.cfg["appearance"]["menuIcon"].as_str() == Some("distro") { os_logo() } else { String::new() };
        if logo_name != self.logo.0 {
            let img = if logo_name.is_empty() { None } else { crate::icon_theme::find(&logo_name, None).and_then(|p| load(&p)) };
            self.logo = (logo_name, img);
        }
        // Caffeine: keep the screen awake while it's on (the bar's own inhibitor)
        let awake = shell.bool("caffeine.on");
        if awake && self.inhibitor.is_none() {
            self.inhibitor = self.bars.first().and_then(|b| st.inhibit_idle(&b.surface));
            self.inhibitor_on = self.bars.first().map(|b| b.output.clone()).unwrap_or_default();
        } else if !awake {
            if let Some(i) = self.inhibitor.take() {
                i.destroy();
            }
        }
        let live_count = self.island.activities.len() as i32;
        let live_index = self.island.focus_index() as i32;
        // the open island's last line (IslandStatus): icons and figures
        let stats = island_stats(&bat, &shell);
        let battery_tip = if shell.str("battery.summary").is_empty() { items::battery_tip(&bat) } else { shell.str("battery.summary").to_string() };
        let playing = players.chosen().is_some_and(|p| self.shown_playing(p));
        // dictation (dictation.rs): its card follows the host's stage, opens
        // by itself as it starts (and again to write), shrinks after 3 s of speech
        // (a voice command uses the same card: host/desktop voice.rs's state)
        let vc = shell.get("voice");
        let dc = if vc["stage"].as_str().is_some_and(|s| !s.is_empty()) { vc.clone() } else { shell.get("dictation").clone() };
        let dict_stage = dc["stage"].as_str().unwrap_or("").to_string();
        self.dict.follow(&dict_stage, dc["session"].as_i64().unwrap_or(0));
        if dict_stage != "listening" && !self.dict_wave.is_empty() {
            self.dict_wave.clear();
            self.dict_bars.set(Vec::new());
            self.dict_tile.set(Vec::new());
        }
        // (in every activity mode: while it's on, dictation's card is the open island's)
        let dictating = self.island.activities.iter().any(|a| a.kind == "dictation");
        let dict_open = self.dict.open() && dictating;
        let dict_view = self.dict_view(&dc, now_ms);
        // the assistant (assistant.rs): its card open by itself while it's on
        // (every mode, over dictation's), its chips and links, its light
        let asst = shell.get("assistant").clone();
        let asst_stage = asst["stage"].as_str().unwrap_or("").to_string();
        // (shown in the centre, Spotlight's window draws it: the island stays as it is)
        let asst_centre = assistant::mode_of(&asst) == "centre";
        let asst_open = !asst_stage.is_empty() && !asst_centre && self.island.activities.iter().any(|a| a.kind == "assistant");
        self.asst_logo_sync(st, asst_open);
        self.asst_steps.set(assistant::steps(&asst));
        if !assistant::speaking(&asst) {
            self.asst_spoken.clear();
        }
        self.asst_msgs.set(assistant::asst_msgs(&asst, &self.asst_spoken));
        // (a new stage: the choice starts over; the composer keeps what's typed until it's sent)
        if asst_stage != self.asst_stage {
            if asst_stage.is_empty() {
                self.asst_draft.clear();
            }
            // (it stays on the screen it opened on, the focused one then, as
            // the pointer or the focus moves on while you type)
            if self.asst_stage.is_empty() || asst_stage.is_empty() {
                self.asst_output = if asst_stage.is_empty() { String::new() } else { snapshot.focused.clone() };
            }
            self.asst_sel = -1;
            self.asst_stage = asst_stage.clone();
            self.asst_hint();
        }
        self.asst_panel_rows(&asst);
        self.asst_fold.stage(&asst_stage);
        let asst_speaking = assistant::speaking(&asst);
        if asst_stage != "listening" && !asst_speaking && self.asst_wave_rows.len() > 0 {
            self.asst_wave = dictation::Wave::default();
            self.asst_wave_rows.set(Vec::new());
            self.asst_pill_rows.set(Vec::new());
        }
        let asst_still = spring::still(&st.shell.cfg, tessera_core::saver::on());
        // the tour (host shell tour.rs): the island is its guide on the scene's screen
        let tour_state = shell.get("tour").clone();
        let tour_view = tour::view(&tour_state, asst_still);
        {
            let t = st.shell.sender(NAME);
            // (a voice command lights it too: listening, then working out the words)
            // (and while an answer is read aloud, even with its card closed:
            // voice2, the host's tts `light`)
            let tts_light = shell.get("tts")["light"].as_bool() == Some(true) && shell.get("tts")["speaking"].as_bool() == Some(true);
            let light_stage = if (asst_speaking && (asst_open || asst_centre)) || tts_light {
                // (read aloud: the light follows the voice, as while it listens;
                // the assistant's `speaking`, host tts.rs)
                "listening".to_string()
            } else if asst_open || (asst_centre && !asst_stage.is_empty()) {
                asst_stage.clone()
            } else {
                match shell.get("voice")["phase"].as_str().unwrap_or("") {
                    "listening" => "listening".to_string(),
                    "hearing" => "thinking".to_string(),
                    // (done: it fades)
                    "pending" | "confirm" | "said" => "answer".to_string(),
                    _ => String::new(),
                }
            };
            let on = if self.asst_output.is_empty() { snapshot.focused.clone() } else { self.asst_output.clone() };
            self.asst_light.follow(st, &light_stage, &on, asst_still, move || t(Box::new(M::AsstLightEnd)));
        }
        let asst_glow = self.asst_light.island_glow(&st.shell.cfg, asst_still);
        let lit = self.asst_light.phase != tessera_core::edgefx::assist::Phase::Off;
        let mut bars = std::mem::take(&mut self.bars);
        let mut any_expanded = false;
        // the open card's kind (as the live card below picks it: the
        // assistant's, dictation's, all at once the music, else the focused
        // one): its ⋯ sheet, and whether the status line shows (more.rs)
        self.card_kind = {
            let acts = &self.island.activities;
            acts.iter()
                .find(|a| a.kind == "assistant")
                .or_else(|| acts.iter().find(|a| a.kind == "dictation"))
                .or_else(|| if cfg.activity_mode == "all" { acts.iter().find(|a| a.kind == "music").or(self.island.primary()) } else { self.island.primary() })
                .map(|a| a.kind.clone())
                .unwrap_or_default()
        };
        let card_kind_s = self.card_kind.clone();
        let card_kind = (!card_kind_s.is_empty()).then_some(card_kind_s.as_str());
        let mut sheet = std::mem::take(&mut self.more);
        for b in &mut bars {
            // light under this bar's strip (its screen's top 32 px, where the
            // picture covers it): dark ink
            let screen = crate::surfaces::kit::screen_named(st, &b.output).unwrap_or((1920.0, 1080.0));
            let wall = self.wall.top_on(st, &b.output);
            let light = wall.as_ref().is_some_and(|w| w.dark_ink_under(screen, (0.0, 0.0, screen.0, 32.0)).unwrap_or(w.light));
            // Material's pills (no background): pills and all in them take
            // the wallpaper's light or dark (light pills, dark ink on a light
            // one), the island's idle pill with them; an opaque bar is a
            // surface and keeps the system's
            let want = if pills { Some(!light) } else { None };
            if want != b.theme_dark {
                match want {
                    Some(dark) => {
                        let mut look = st.shell.look.clone();
                        look.dark = dark;
                        theme::apply(&b.ui.global::<ui::Theme>(), &look, st.shell.plugin);
                    }
                    None => st.shell.apply_theme(&b.ui.global::<ui::Theme>()),
                }
                b.theme_dark = want;
                b.glass_sent.clear();
                b.chips_key.clear();
                b.live_key.clear();
                b.alerts_key.clear();
            }
            let theme = b.ui.global::<ui::Theme>();
            let label = theme.get_label();
            // (Glass, straight on the wallpaper; Increase contrast: full strength)
            let wall_ink = if opaque {
                label
            } else if light {
                slint::Color::from_argb_u8(if high_contrast { 255 } else { 217 }, 0, 0, 0)
            } else {
                slint::Color::from_argb_u8(if high_contrast { 255 } else { 245 }, 255, 255, 255)
            };
            let ink = if pills { theme.get_m3_on_surface() } else { wall_ink };
            let ui = &b.ui;
            ui.set_ink(ink);
            ui.set_ink_dark(luma(ink) < 0.5);
            ui.set_wall_ink(wall_ink);
            ui.set_pills(pills);
            ui.set_opaque(opaque);
            ui.set_bg(if material {
                theme.get_m3_surface_container()
            } else if cfg.auto_hide {
                theme.get_bar_tint().with_alpha(0.92)
            } else {
                theme.get_bar_tint()
            });
            ui.set_corners(cfg.screen_corners);
            ui.set_corner_r(cfg.corner_radius as f32);
            let tour_here = tour::here(&tour_state, &b.output);
            // fullscreen and auto-hide
            let over_fs = snapshot.fullscreen_on(&b.output);
            let panel_here = !shell.str("open").is_empty() && (shell.str("screen") == b.output || shell.str("screen").is_empty());
            let menu_here = open_menu.as_ref().is_some_and(|(o, _)| *o == b.output);
            // a centred panel (Search, the App Drawer, Shortcuts…) here: the
            // island rests as its pill under it (#148, #169, #177)
            let centred_here = panel_here && island::centred_panel(shell.str("open"));
            let showing = event.is_some();
            // (the assistant opens on its screen only: the focused one when it opened)
            let asst_here = b.output == self.asst_output || self.asst_output.is_empty();
            // (folded to its pill: the island's live activity, open only while the pointer is on it)
            let asst_open_here = asst_open && asst_here && !self.asst_fold.folded();
            if showing && !b.had_event {
                // (pinned but not hovered, an alert opens it as unpinned and
                // goes: a card held under the pinned island stayed for good)
                b.alerts_below = (b.hover_open || asst_open_here) && !over_fs && !centred_here;
            } else if !showing {
                b.alerts_below = false;
            }
            b.had_event = showing;
            // (dictation's card open by itself counts as the pointer resting on it)
            // (the tour's guide holds it open, over a centred panel too: Search is one of its tasks)
            let view = island::view(&self.island, b.hover_open || dict_open || asst_open_here || tour_here.guide, pinned, over_fs, &fs_mode, b.fs_open, b.alerts_below, centred_here && !tour_here.guide);
            ui.set_tour(if tour_here.guide { tour_view.clone() } else { ui::TourView::default() });
            ui.set_asst(assistant::view(&asst, asst_here));
            ui.set_asst_folded(self.asst_fold.folded());
            ui.set_asst_sel(self.asst_sel);
            ui.set_asst_glow_blur(asst_glow.0);
            ui.set_asst_glow_alpha(if lit { asst_glow.1 } else { 0.0 });
            ui.set_dict(dict_view.clone());
            // (gone with its last alert's words, not LEAVE_MS later: an empty card stayed, 24 Dec)
            ui.set_alerts_below(b.alerts_below && self.island.alerting());
            any_expanded |= view.mode == Mode::Expanded;
            // the ⋯ sheet: closed with the island, an alert over it, its activity gone
            let inside = view.event_inside && view.mode == Mode::Expanded;
            if sheet.sync(&b.output, view.mode == Mode::Expanded, inside, card_kind) {
                self.out_open = false;
                self.mix_pick.clear();
            }
            ui.set_more_open(sheet.open_on(&b.output));
            ui.set_more_able(card_kind.is_some_and(more::has_more));
            ui.set_stats_line(more::stats_in_view(inside, card_kind, !self.island.activities.is_empty(), view.pinned_rest));
            let revealed = !cfg.auto_hide || b.hovered || panel_here || menu_here || (cfg.island && event.is_some()) || (!shell.str("names.window").is_empty() && shell.str("names.output") == b.output);
            // (the scene's blur is up: only the island comes above it, never the bar's items)
            let seen = !over_fs || (cfg.auto_hide && (b.hovered || panel_here || menu_here));
            // (over a full-screen app the compositor hides the bar, and it
            // leaves with its space as that slides out: drawn till then. Gone
            // here at once it left an empty strip on the space going (25 Dec).
            // Lifted over the app, for the island, or always over it
            // (auto-hide), or by a maximized window, nothing hides it but this.)
            let lifted = cfg.island && over_fs && matches!(view.mode, Mode::Expanded | Mode::Pill);
            b.raised = over_fs && (b.raised || lifted || cfg.auto_hide || !snapshot.covered_on(&b.output));
            let chrome = seen || !b.raised;
            b.seen = seen;
            ui.set_revealed(revealed);
            ui.set_chrome(chrome);
            // (nothing grows out of a bar nobody sees)
            anchors::seen(&b.output, seen);
            ui.set_menu_up(panel_here || menu_here);
            // left
            ui.set_logo(logo.into());
            ui.set_has_logo_image(self.logo.1.is_some());
            ui.set_logo_image(self.logo.1.clone().unwrap_or_default());
            // (the assistant open in the island: its own dark container, never the song's art behind it)
            ui.set_island_art(island_art && !asst_open_here);
            ui.set_reduce_motion(st.shell.cfg["appearance"]["reduceMotion"].as_bool().unwrap_or(false));
            ui.set_app_menu(cfg.app_menu);
            // the front window's name for the session, and typing it here (host
            // wm/names.rs; asked for on one display. The bar has the keyboard
            // meanwhile, so no window is in front: the app stays the one named)
            let asked = shell.str("names.window").to_string();
            let here = !asked.is_empty() && shell.str("names.output") == b.output;
            // (typed over its tag, or its menu open: tessera-decorations' nametag.rs)
            let asking = here && shell.str("names.at") == "bar";
            if !here {
                ui.set_app_name(app_name.as_str().into());
                let a = &snapshot.window.address;
                let a = if a.is_empty() || a.starts_with("0x") { a.clone() } else { format!("0x{a}") };
                ui.set_window_name(shell.get("spaces.windows")[a.as_str()].as_str().unwrap_or("").into());
            } else if asking && !ui.get_name_asking() {
                ui.set_name_was(shell.get("spaces.windows")[asked.as_str()].as_str().unwrap_or("").into());
            }
            if !asking && ui.get_name_asking() {
                // (now, not after the next frame: a covered bar draws none,
                // and kept the keyboard for good)
                let typing = ui.get_island_typing() || ui.get_island_grab();
                b.typing = typing;
                if !typing {
                    b.surface.layer.set_keyboard_interactivity(if b.keys { KeyboardInteractivity::OnDemand } else { KeyboardInteractivity::None });
                    b.surface.layer.commit();
                }
            }
            ui.set_name_asking(asking);
            ui.set_window_menu(cfg.window_menu);
            ui.set_window_title(if cfg.window_title { snapshot.window.title.as_str() } else { "" }.into());
            ui.set_open_menu(
                match &open_menu {
                    Some((o, MenuKind::System)) if *o == b.output => "system",
                    Some((o, MenuKind::App)) if *o == b.output => "app",
                    Some((o, MenuKind::Window)) if *o == b.output => "window",
                    _ => "",
                }
                .into(),
            );
            // centre: the spaces
            let mut groups = spaces::groups(&b.output, &bases, &snapshot, cfg.workspace_count, cfg.other_spaces, &labels);
            // open (menubar.spacesShown): this display's spaces that are
            // there and the current one, as Overview and All Windows list them
            if cfg.spaces_open {
                if let Some(own) = groups.first_mut() {
                    own.ids = tessera_core::wm::spaces::only_open(std::mem::take(&mut own.ids), snapshot.active.get(&b.output).copied(), &snapshot);
                }
            }
            let active = snapshot.active.get(&b.output).copied().unwrap_or(0);
            let keep = active != b.last_active;
            b.last_active = active;
            let strip = spaces::strip(&b.output, &groups, &snapshot, cfg.workspace_count, cfg.workspace_overflow == "dynamic", b.start, keep);
            b.start = strip.start;
            let icons = cfg.workspaces == "icons";
            let mut x = 0.0f32;
            let mut chips = Vec::new();
            let mut left_x = 0.0;
            let mut right_x = 0.0;
            if strip.arrows.is_some() {
                left_x = 0.0;
                x = 14.0;
            }
            for (i, c) in strip.chips.iter().enumerate() {
                if i == strip.own_shown && strip.arrows.is_some() {
                    right_x = x;
                    x += 14.0;
                }
                let fall = match c.past {
                    0 => 1.0,
                    1 => 0.7,
                    2 => 0.45,
                    _ => 0.0,
                };
                let apps: Vec<slint::Image> = if icons { c.apps.iter().filter_map(|a| self.app_icon(a)).collect() } else { Vec::new() };
                let with_icons = icons && !apps.is_empty();
                let base_w = if with_icons {
                    apps.len() as f32 * 14.0 + 10.0
                } else if material {
                    if c.active {
                        30.0
                    } else if c.shown_there {
                        22.0
                    } else {
                        14.0
                    }
                } else if c.active || c.shown_there {
                    26.0
                } else {
                    18.0
                };
                let w = base_w * fall;
                let mark_w = if c.mark.is_empty() || fall < 1.0 { 0.0 } else { alert_fit::text_w(&c.mark, 10.0, true) + 10.0 };
                chips.push(ui::Chip { id: c.id, n: space_numbers.number(c.id), x, w, active: c.active, elsewhere: c.elsewhere, shown_there: c.shown_there, occupied: c.occupied, icons: with_icons, apps: tessera_core::rows::shared(apps), mark: c.mark.as_str().into(), mark_w, fall });
                if fall > 0.0 {
                    x += mark_w + w + 2.0;
                }
            }
            if strip.arrows.is_some() && strip.own_shown == strip.chips.len() {
                right_x = x;
                x += 14.0;
            }
            let strip_w = (x - 2.0).max(0.0);
            // (the same chips: changed in place, so their widths and colours animate)
            let chips_key = format!("{strip:?}{icons}{material}{:?}", space_numbers.numbers);
            if chips_key != b.chips_key {
                b.chips_key = chips_key;
                b.chips.set_keyed(chips, |c| c.id);
            }
            ui.set_strip_w(strip_w);
            let (l, r) = strip.arrows.clone().unwrap_or_default();
            ui.set_arrows(strip.arrows.is_some());
            ui.set_left_x(left_x);
            ui.set_right_x(right_x);
            ui.set_left_more(l.more);
            ui.set_left_hot(l.hot);
            ui.set_right_more(r.more);
            ui.set_right_hot(r.hot);
            ui.set_spaces_shown(cfg.workspaces != "off" && !cfg.island && chrome);
            // the island
            ui.set_island_on(cfg.island || tour_here.guide);
            // (the small cover beside the title even with the cover behind: to compare)
            ui.set_music_thumb_always(tessera_core::env::is_set("MUSIC_THUMB"));
            ui.set_island_mode(match view.mode {
                // (the scene's blur up and the island not its guide: hidden under it)
                Mode::Idle => 0,
                Mode::Compact => 1,
                Mode::Expanded => 2,
                Mode::Pill => 3,
                Mode::Hidden => 4,
            });
            ui.set_event_inside(view.event_inside && view.mode == Mode::Expanded);
            ui.set_has_card(has_card);
            ui.set_hot(shell.bool("island.hot"));
            ui.set_pinned(pinned);
            ui.set_pinned_rest(view.pinned_rest);
            ui.set_layout(cfg.activity_layout.as_str().into());
            ui.set_playing(playing);
            // (the dancing bars hold still on battery under 30 %: IslandLive's barClock)
            let on_battery = bat.present && !bat.charging && bat.state != 1 && bat.state != 4;
            ui.set_bars_hold(on_battery && bat.percent / 100.0 < 0.3);
            ui.set_bars_slow(on_battery);
            ui.set_live_count(live_count);
            ui.set_live_index(live_index);
            ui.set_stats(stats.clone());
            ui.set_battery_tip(battery_tip.as_str().into());
            if let Some(e) = &event {
                let card = &e.event["card"];
                let text = if card.is_object() {
                    format!("{}{}", card["name"].as_str().unwrap_or(""), card["text"].as_str().map(|t| format!(": {}", t.split_whitespace().collect::<Vec<_>>().join(" "))).unwrap_or_default())
                } else {
                    let sub = e.event["subtitle"].as_str().unwrap_or("");
                    format!("{}{}", e.event["title"].as_str().unwrap_or(""), if sub.is_empty() { String::new() } else { format!(" · {sub}") })
                };
                let more = self.island.alerts.len();
                ui.set_pill_text(if more > 1 { format!("{text}  +{}", more - 1) } else { text }.into());
                ui.set_pill_icon(crate::icons::glyph_or(e.event["icon"].as_str().unwrap_or(""), "bell").into());
                ui.set_pill_tint(island::color(e.event["color"].as_str().unwrap_or("")).unwrap_or(theme.get_accent()));
            }
            // (only when they changed: a new model redraws and lays out again)
            // (ModelRc compares by identity: keys of what they show instead)
            let all_mode = cfg.activity_mode == "all";
            let live_key = format!("{material}{all_mode}{:?}{:?}{:?}{}{}{}", self.island.primary(), self.island.activities, players.chosen(), self.art.0, self.art.1.is_some(), self.pictures_in);
            if live_key != b.live_key {
                let primary = self.island.primary().cloned();
                // the open card: dictation's while it's on (every mode: it takes the
                // open island over), else the focused one (all at once: the music,
                // with the others as rows)
                let dictation = self.island.activities.iter().find(|a| a.kind == "assistant").or_else(|| self.island.activities.iter().find(|a| a.kind == "dictation")).cloned();
                // (all at once: the music, else the focused one, with its ⋯; the
                // others as rows under it; 30 Nov: a timer alone was a row with
                // the status line under it and no ⋯)
                let card = if dictation.is_some() { dictation } else if all_mode { self.island.activities.iter().find(|a| a.kind == "music").cloned().or(primary.clone()) } else { primary.clone() };
                // (the last one ended: the pill keeps it to fade out with, it emptied at once; 24 Dec)
                if primary.is_some() {
                    let pill = self.live_struct(st, primary.as_ref(), "pill", &cfg, material, &theme);
                    b.ui.set_live(pill);
                }
                let card_live = self.live_struct(st, card.as_ref(), "card", &cfg, material, &theme);
                b.ui.set_card(card_live);
                // (the assistant here: the others only as a badge beside it, the music first)
                let other = self.island.activities.iter().find(|a| a.kind == "music").or_else(|| self.island.activities.iter().find(|a| a.kind != "assistant" && a.kind != "dictation")).cloned();
                let badge = self.live_struct(st, other.as_ref(), "badge", &cfg, material, &theme);
                b.ui.set_asst_badge(badge);
                b.ui.set_asst_badge_on(other.is_some() && card.as_ref().is_some_and(|c| c.kind == "assistant"));
                b.ui.set_card_on(card.is_some());
                b.ui.set_all_mode(all_mode);
                let card_k = card.as_ref().map(|c| c.kind.clone()).unwrap_or_default();
                let mut rows = if all_mode { self.act_rows(material, &theme, &card_k) } else { Vec::new() };
                // (what fits under the card and above the status line; "+N more" for the rest, #363)
                let card_h = if card.is_some() { (if card.as_ref().is_some_and(|c| c.kind == "music") { island::music_card_h(true, true) } else if card.as_ref().is_some_and(|c| c.kind == "assistant") { 200.0 } else { 120.0 }) + 10.0 } else { 0.0 };
                let heights: Vec<f32> = rows.iter().map(|r| if r.kind == "captions" && slint::Model::row_count(&r.lines) > 0 { (20.0 + slint::Model::row_count(&r.lines) as f32 * 18.0).max(36.0) } else if r.progress >= 0.0 { 42.0 } else { 36.0 }).collect();
                let keep = island::fit(&heights, 10.0, island::room(ISLAND_H as f32, false) - card_h - 32.0, 18.0);
                let more = rows.len().saturating_sub(keep);
                rows.truncate(keep);
                b.ui.set_act_more(more as i32);
                self.act_rows_model.set_keyed(rows, |r| r.kind.clone());
                b.live_key = live_key;
            }
            // (shared by the bars: kept by uid, so a row doesn't play its
            // entrance again, nor lose a press, when it changes)
            let alerts_key = alerts_key(material, &self.island.alerts, self.pictures_in);
            if alerts_key != b.alerts_key {
                let mut alerts = self.alert_rows(material, &theme);
                // (what fits the open island; "+N more" for the rest, #363)
                let heights: Vec<f32> = alerts.iter().map(alert_h).collect();
                let keep = island::fit(&heights, 10.0, island::room(ISLAND_H as f32, true), 18.0);
                let more = alerts.len().saturating_sub(keep);
                alerts.truncate(keep);
                b.ui.set_alerts_more(more as i32);
                b.ui.set_alerts_w(self.alerts_w);
                self.alert_rows.set_keyed(alerts, |a| a.uid);
                b.alerts_key = alerts_key;
            }
            // right: within its room (#383): what it needs as last drawn
            // gives the next step (one a look: the layout follows a frame later)
            let need = b.ui.get_right_need();
            if let Some(before) = b.squeeze_from.take() {
                if b.squeeze > 0 {
                    b.freed[b.squeeze as usize - 1] = (before - need).max(0.0);
                }
            }
            let freed = if b.squeeze > 0 { b.freed[b.squeeze as usize - 1] } else { 0.0 };
            let step = items::squeeze_step(b.squeeze, need, b.ui.get_side_room(), freed);
            if step != b.squeeze {
                if step > b.squeeze {
                    b.squeeze_from = Some(need);
                }
                b.squeeze = step;
                let tx = st.tx.clone();
                slint::Timer::single_shot(std::time::Duration::from_millis(30), move || {
                    let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::Squeeze)));
                });
            }
            let entries = items::entries(&items::Inputs {
                bar: &cfg,
                material,
                screen: &b.output,
                shell: &shell,
                battery: &bat,
                wifi: &wifi,
                bt: &bt,
                players: &players,
                tray: &tray_now,
                tray_open: self.tray_open,
                tray_menu: &tray_menu,
                clock: &clock,
                clock_long: &clock_long,
                now_ms,
                squeeze: b.squeeze,
            });
            let rows: Vec<ui::Entry> = entries.iter().map(|e| entry_struct(e, &tray_images)).collect();
            // (an item gone: what it opened has nothing to go back into)
            for old in slint::Model::iter(&b.entries.model()).filter(|o| !rows.iter().any(|r| r.id == o.id)) {
                if let Some(panel) = opens(&old.id).filter(|_| old.id != "clock") {
                    anchors::forget(&b.output, panel);
                }
            }
            b.entries.set_keyed(rows, |r| r.id.clone());
            // the surface: layer, reserved zone, height
            let layer = if cfg.auto_hide || lifted { Layer::Overlay } else { Layer::Top };
            let exclusive = if cfg.auto_hide { 0 } else { BAR_H as i32 };
            let height = Self::bar_height(st, b, &cfg);
            if layer != b.layer {
                b.surface.layer.set_layer(layer);
                b.layer = layer;
                b.surface.layer.commit();
            }
            if exclusive != b.exclusive {
                b.surface.layer.set_exclusive_zone(exclusive);
                b.exclusive = exclusive;
                b.surface.layer.commit();
            }
            if height != b.height {
                b.height = height;
                b.surface.show(0, height);
            }
        }
        self.bars = bars;
        self.more = sheet;
        self.hud_level(st);
        self.island_size(st);
        self.island_art();
        // the HUD's inline list: the outputs (and the apps playing) or the inputs
        let hud = self.hud_kind();
        if hud.is_none() {
            self.levels_open = false;
            self.levels_page.clear();
        }
        let lines: Vec<ui::LevelRow> = if self.levels_open {
            let row = |id: String, kind: &str, title: &str, icon: &str| ui::LevelRow { id: id.into(), kind: kind.into(), title: title.into(), icon: glyph(icon).into(), ..Default::default() };
            let mut v: Vec<ui::LevelRow> = Vec::new();
            if hud.as_deref() == Some("brightness") {
                // each display with its own level (the built-in one: its picture)
                let shell = Self::shell_state(st);
                for d in shell.get("displays").as_array().cloned().unwrap_or_default() {
                    let built_in = d["builtIn"].as_bool().unwrap_or(false);
                    let pic = if built_in { self.picture(&tessera_core::env::root().join("shell/assets/devices/laptop.svg").to_string_lossy()) } else { None };
                    v.push(ui::LevelRow {
                        value: d["value"].as_f64().unwrap_or(0.5) as f32,
                        has_pic: pic.is_some(),
                        pic: pic.unwrap_or_default(),
                        ..row(format!("display:{}", d["id"].as_str().unwrap_or("")), "display", d["name"].as_str().unwrap_or(""), "monitor")
                    });
                }
                v.push(row("settings".into(), "settings", "Display settings", "gear"));
            } else {
                let snd = st.shell.get::<tessera_core::services::audio::Sound>().cloned().unwrap_or_default();
                let mic = hud.as_deref() == Some("mic");
                if self.levels_page == "apps" && !mic {
                    // the apps playing, each with its level
                    v.push(row("page:list".into(), "back", "App volumes", "caret-left"));
                    for a in tessera_core::services::appmix::apps(&snd, false) {
                        let pic = self.app_icon(&a.icon);
                        v.push(ui::LevelRow {
                            value: if a.muted { 0.0 } else { a.volume.min(1.0) as f32 },
                            muted: a.muted,
                            has_pic: pic.is_some(),
                            pic: pic.unwrap_or_default(),
                            ..row(format!("app:{}", a.key), "app", &a.name, "app-window")
                        });
                    }
                } else {
                    let (devs, def, pre) = if mic { (&snd.sources, &snd.default_source, "source:") } else { (&snd.sinks, &snd.default_sink, "sink:") };
                    for d in devs {
                        let title = if !d.nick.is_empty() { d.nick.clone() } else { d.description.clone() };
                        let icon = if mic { "microphone" } else if d.bluetooth { "headphones" } else { "speaker-high" };
                        // (AudioStreams.picture: a Bluetooth device's drawing, the computer's for built-in ones, none for HDMI / USB)
                        let t = format!("{title} {}", d.name).to_lowercase();
                        let kind = if d.bluetooth || t.contains("bluez") {
                            Some(if ["buds", "pods", "earbud", "earphone"].iter().any(|k| t.contains(k)) { "earbuds" } else if t.contains("speaker") { "speaker" } else { "headphones" })
                        } else if ["hdmi", "displayport", "usb", "webcam", "camera"].iter().any(|k| t.contains(k)) {
                            None
                        } else {
                            Some("laptop")
                        };
                        let pic = kind.and_then(|k| self.picture(&tessera_core::env::root().join(format!("shell/assets/devices/{k}.svg")).to_string_lossy()));
                        v.push(ui::LevelRow { on: d.name == *def, value: d.volume as f32, has_pic: pic.is_some(), pic: pic.unwrap_or_default(), ..row(format!("{pre}{}", d.name), "choice", &title, icon) });
                    }
                    if !mic && !tessera_core::services::appmix::apps(&snd, false).is_empty() {
                        v.push(row("page:apps".into(), "nav", "App volumes", "sliders-horizontal"));
                    }
                    v.push(row("settings".into(), "settings", "Sound settings", "gear"));
                }
            }
            v
        } else {
            Vec::new()
        };
        self.levels.set_keyed(lines, |l| l.id.clone());
        for b in &self.bars {
            b.ui.set_levels_open(self.levels_open);
        }
        // the Recent list (the host's history, newest first): the last five, the
        // rest a click away in Notification Center, which has them all
        let list = shell.get("island.list").as_array().cloned().unwrap_or_default();
        let now_s = ms_now();
        let h24 = tessera_core::locale::clock24(&st.shell.cfg);
        let rows: Vec<ui::RecentRow> = list
            .iter()
            .take(RECENT_SHOWN)
            .map(|l| {
                let s = |k: &str| l[k].as_str().unwrap_or("").to_string();
                let picture = self.picture(&s("picture"));
                let mut detail: Vec<String> = Vec::new();
                if !s("subtitle").is_empty() {
                    detail.push(s("subtitle"));
                }
                if let Some(b) = l["battery"].as_f64() {
                    detail.push(format!("{}%", (b * 100.0).round()));
                }
                if l["times"].as_i64().unwrap_or(1) > 1 {
                    detail.push(format!("×{}", l["times"].as_i64().unwrap_or(1)));
                }
                ui::RecentRow {
                    hid: l["hid"].as_i64().unwrap_or(0) as i32,
                    icon: crate::icons::glyph_or(&s("icon"), "bell").into(),
                    tint: island::color(&s("color")).unwrap_or(slint::Color::from_rgb_u8(255, 255, 255)),
                    title: s("title").into(),
                    detail: detail.join(" · ").into(),
                    ago: island::ago(l["at"].as_f64().unwrap_or(now_s), now_s, h24).into(),
                    has_act: l["act"].as_bool().unwrap_or(false),
                    has_picture: picture.is_some(),
                    picture: picture.unwrap_or_default(),
                }
            })
            .collect();
        self.recent_rows.set_keyed(rows, |r| r.hid);
        for b in &self.bars {
            b.ui.set_recent_n(list.len() as i32);
        }
        // the recording's card open with a microphone: its level (IslandFocusCard's micMeter)
        let rec = shell.get("recorder");
        let mic = st.shell.cfg["recorder"]["mic"].as_str().unwrap_or("").to_string();
        let meter = any_expanded
            && !mic.is_empty()
            && !rec["micMuted"].as_bool().unwrap_or(false)
            && !rec["paused"].as_bool().unwrap_or(false)
            && (self.island.primary().is_some_and(|a| a.kind == "recording") || (st.shell.cfg["island"]["activityMode"].as_str() == Some("all") && self.island.activities.iter().any(|a| a.kind == "recording")));
        self.follow_meter(st, if meter { Some(mic) } else { None });
        let music_open = any_expanded && self.island.activities.iter().any(|a| a.kind == "music");
        self.follow_position(st, music_open);
        if any_expanded != self.island_res {
            self.island_res = any_expanded;
            tessera_core::shell::ask("resources.use", serde_json::json!([{"kind": "desktop", "on": any_expanded}]));
            // (the popover's own graphs keep the last minute while it could open)
            let _ = st.tx.send(crate::Msg::Part("resources", Box::new(serde_json::json!({"warm": any_expanded}))));
        }
    }

    /// Re-arm the clock: on the minute, or every second when it shows
    /// seconds or something counts (a recording, the island's activities)
    fn tick(&mut self, st: &mut State) {
        // (a time-of-day wallpaper steps on: the ink follows; at most every 20 s)
        self.follow_wallpaper(st, false);
        self.refresh(st);
        let every_second = st.shell.cfg["menubar"]["showSeconds"].as_bool().unwrap_or(false) || Self::shell_state(st).bool("recording.on");
        let secs = now("%S").parse::<u64>().unwrap_or(0);
        // (at most 10 s: Slint's timers run on the monotonic clock, which
        // stands still in suspend, and a clock or time-zone change moves the
        // minute's boundary; the bar must not show a stale time for a minute)
        let wait = if every_second { 1000 } else { ((60 - secs.min(59)) * 1000 + 50).min(10_000) };
        let tx = st.tx.clone();
        self.clock.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(wait), move || {
            let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::Tick)));
        });
    }

    /// The island's alerts leave on time (Island.qml's sweep, every 250 ms)
    fn arm_sweep(&mut self, st: &State) {
        if self.island.alerts.is_empty() {
            self.sweep.stop();
            return;
        }
        if !self.sweep.running() {
            let tx = st.tx.clone();
            self.sweep.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(250), move || {
                let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::Sweep)));
            });
        }
    }

    fn apply_theme(&mut self, st: &State) {
        for b in &mut self.bars {
            st.shell.apply_theme(&b.ui.global::<ui::Theme>());
            // (the system's: refresh fills it for the wallpaper again)
            b.theme_dark = None;
            // (the look's motion: its island spring is made again, at rest)
            b.size = None;
            b.size_tick.stop();
            b.glass_sent.clear();
            b.chips_key.clear();
            b.live_key.clear();
            b.alerts_key.clear();
        }
        if let Some(m) = &mut self.menu {
            st.shell.apply_theme(&m.ui.global::<ui::Theme>());
            m.glass_sent.clear();
        }
    }

    /// `menubar.screens` changed: bars come and go to match
    fn screens_changed(&mut self, st: &mut State) {
        let list = st.shell.cfg["menubar"]["screens"].clone();
        let gone: Vec<String> = self.bars.iter().filter(|b| !crate::surfaces::on_screen(&list, &b.output)).map(|b| b.output.clone()).collect();
        for g in gone {
            self.output_removed(st, &g);
        }
        for (o, n) in st.outputs_now() {
            self.output_added(st, &o, &n);
        }
    }

    // ── The menus ────────────────────────────────────────────────────────

    fn rows_for(&mut self, st: &State, kind: &MenuKind, output: &str) -> Vec<Row> {
        let style = menus::key_style(&st.shell.cfg);
        let snapshot = st.shell.get::<Snapshot>().cloned().unwrap_or_default();
        match kind {
            MenuKind::System => {
                let user = std::env::var("USER").unwrap_or_default();
                menus::system(output, Self::shell_state(st).num("updates") as i32, &user, style)
            }
            MenuKind::App => {
                let class = snapshot.class.clone();
                let name = self.app_name(&class);
                let entry = desktop_entry(&class).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
                let mut rows = menus::app(&name, &entry, &class);
                let pids: Vec<i64> = snapshot.clients.iter().filter(|w| !class.is_empty() && w.class == class).map(|w| w.pid).collect();
                if tessera_core::services::quit::waiting(&pids) {
                    rows.push(menus::force_quit(&name, &class));
                }
                rows
            }
            MenuKind::Window => {
                let rows = menus::window(&snapshot.window, style);
                let setups = Self::shell_state(st).get("setups").clone();
                if setups["on"].as_bool() != Some(true) {
                    return rows;
                }
                let class = &snapshot.window.class;
                let entry = desktop_entry(class).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
                let not = setups["never"].as_array().is_some_and(|l| l.iter().filter_map(|a| a.as_str()).any(|a| a.eq_ignore_ascii_case(class) || a.eq_ignore_ascii_case(&entry)));
                menus::with_never_place(rows, class, not)
            }
            MenuKind::Space(id) => {
                let shell = Self::shell_state(st);
                let labels = shell.get("spaces.labels");
                let bases = shell.get("spaces.bases");
                let here = snapshot.workspaces.iter().find(|w| w.id == *id).map(|w| w.monitor.clone()).unwrap_or_else(|| output.to_string());
                let displays: Vec<(String, String)> = snapshot
                    .active
                    .keys()
                    .filter(|n| bases.get(n.as_str()).is_some())
                    .map(|n| (n.clone(), bases[n.as_str()].as_i64().and_then(|b| labels[b.to_string()].as_str()).unwrap_or(n).to_string()))
                    .collect();
                menus::space(*id, &here, &displays)
            }
            // (rows come with the item's answer: last time's until then, or "Loading…")
            MenuKind::Tray(key, _) => self.tray_rows.get(key).cloned().unwrap_or_else(|| menus::tray_waiting(false)),
        }
    }

    fn show_rows(m: &mut MenuEntry, rows: Vec<Row>, material: bool) {
        let groups = menus::groups(&rows);
        let ui_rows: Vec<ui::MenuRow> = rows
            .iter()
            .zip(groups)
            .map(|(r, (first, last))| ui::MenuRow {
                text: r.text.as_str().into(),
                shortcut: r.shortcut.as_str().into(),
                separator: r.separator,
                header: r.header,
                checkable: r.checked.is_some(),
                checked: r.checked == Some(true),
                enabled: r.enabled,
                tiles: tessera_core::rows::shared(r.tiles.iter().map(|t| ui::MenuTile { x: t.frac[0], y: t.frac[1], w: t.frac[2], h: t.frac[3], label: t.label.as_str().into() }).collect::<Vec<_>>()),
                first,
                last,
            })
            .collect();
        m.ui.set_menu_w(if material { menus::material_width(&rows) } else { menus::width(&rows) });
        // (Glass: room for a tick wherever a row can have one, so its words
        // don't move when it's ticked)
        m.ui.set_any_checks(rows.iter().any(|r| if material { r.checked == Some(true) } else { r.checked.is_some() }));
        m.ui_rows.set(ui_rows);
        m.rows = rows;
        m.ui.set_current(-1);
    }

    /// The menu's window: the whole screen (Popover.qml's catcher: a click
    /// anywhere outside the panel closes it; the bar's strip stays the bar's),
    /// kept once made, hidden while closed
    fn menu_window(&mut self, st: &mut State, output: &str) -> bool {
        if self.menu.as_ref().is_some_and(|m| m.output != output) {
            let m = self.menu.take().unwrap();
            st.shell.glass.set(&m.output, MENU_NS, &[]);
            let _ = m.ui.hide();
            m.surface.hide();
            st.drop_surface(&m.surface);
        }
        if self.menu.is_some() {
            return true;
        }
        let Some(wl_output) = st.output_named(output) else { return false };
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: MENU_NS,
            output: Some((&wl_output, output)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            // (from the screen's top, over the bar's reserved strip)
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        let ui = ui::Menu::new().expect("Menu");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.global::<ui::Symbols>().on_of(|g| crate::icons::symbol(&g).into());
        let to = st.shell.sender(NAME);
        let (to2, to3, to4, to5, to6) = (to.clone(), to.clone(), to.clone(), to.clone(), to.clone());
        ui.on_activated(move |i| to(Box::new(M::MenuActivated(i))));
        ui.on_tile(move |i, j| to5(Box::new(M::MenuTile(i, j))));
        ui.on_step(move |d| to4(Box::new(M::MenuStep(d))));
        ui.on_dismissed(move || to2(Box::new(M::MenuDismissed)));
        ui.on_closed(move || to3(Box::new(M::MenuClosed)));
        ui.on_hovered(move |h| to6(Box::new(M::MenuHovered(h))));
        {
            let (t, o) = (st.shell.sender(NAME), output.to_string());
            ui.on_bar_click(move |x, y| t(Box::new(M::BarClick(o.clone(), x, y))));
        }
        let ui_rows = Rows::new();
        ui.set_rows(ui_rows.model());
        ui.show().expect("show menu");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.menu = Some(MenuEntry { output: output.to_string(), surface, ui, a11y, open: false, glass_sent: String::new(), kind: MenuKind::System, rows: Vec::new(), ui_rows, region_sent: String::new(), hovered: false, trail: Vec::new(), drill: None, waiting: false });
        true
    }

    fn open_menu(&mut self, st: &mut State, output: String, kind: MenuKind, x: f32) {
        // the same one again: it closes (a toggle)
        if self.menu.as_ref().is_some_and(|m| m.open && m.kind == kind && m.output == output) {
            self.close_menu(st);
            return;
        }
        if !self.menu_window(st, &output) {
            return;
        }
        let rows = self.rows_for(st, &kind, &output);
        let material = st.shell.look.material;
        let m = self.menu.as_mut().unwrap();
        let first = !m.open;
        // (open, or on its way back: it moves over to its new item)
        let over = m.ui.get_openness() > 0.5;
        m.kind = kind.clone();
        m.drill = None;
        m.waiting = matches!(kind, MenuKind::Tray(..));
        Self::show_rows(m, rows, material);
        // (no x, by a shortcut: under its item all the same)
        let given = x;
        let x = if x > 0.5 { x } else { anchors::recall(&output, &m.anchor()).unwrap_or(x) };
        m.set_from(match kind {
            // (a space's: out of its chip)
            MenuKind::Space(_) => Some(anchors::Item { x: x - 12.0, y: 3.0, w: 24.0, h: 24.0, r: 12.0 }),
            _ => anchors::clicked(given, &output, &m.anchor()),
        });
        if over {
            m.restage(0.0);
        }
        let screen_w = self.bars.iter().find(|b| b.output == output).map_or(1920.0, |b| b.surface.logical_size().0 as f32);
        // (a space's menu is a context menu: centred on the chip, Workspaces.openMenu)
        let px = if matches!(kind, MenuKind::Space(_)) {
            (x - m.ui.get_panel_want_w() / 2.0).clamp(8.0, (screen_w - m.ui.get_panel_want_w() - 8.0).max(8.0))
        } else {
            menus::panel_x(x, m.ui.get_panel_want_w(), screen_w, material)
        };
        m.ui.set_panel_left(px);
        m.ui.set_context(matches!(kind, MenuKind::Space(_)));
        m.ui.set_can_back(false);
        if let MenuKind::Tray(key, path) = &kind {
            self.tray_menu = key.clone();
            if let Some(m) = self.menu.as_mut() {
                m.trail.clear();
            }
            tray::menu(key, path, st.shell.sender(NAME));
            // (and kept up to date while it's open)
            tray::follow(key, path, 0, st.shell.sender(NAME));
        }
        let m = self.menu.as_mut().unwrap();
        m.region_sent.clear();
        m.open = true;
        if first {
            m.hovered = false;
            // (the keyboard while it's open: arrows, Return, Escape; MenuPopover's Exclusive)
            m.surface.layer.set_keyboard_interactivity(tessera_core::outside::POPOVER_KEYS);
            m.surface.show(0, 0);
        }
        m.ui.set_shown(true);
        m.ui.invoke_open();
        self.menu_hold(st);
        self.refresh(st);
    }

    /// An open system / app / Window menu follows the active app, the window's
    /// state and the updates count as they change (the QML's live bindings);
    /// its rows change in place
    fn live_menu_rows(&mut self, st: &mut State) {
        let Some((kind, output)) = self.menu.as_ref().filter(|m| m.open && matches!(m.kind, MenuKind::System | MenuKind::App | MenuKind::Window)).map(|m| (m.kind.clone(), m.output.clone())) else { return };
        let rows = self.rows_for(st, &kind, &output);
        let material = st.shell.look.material;
        if let Some(m) = self.menu.as_mut() {
            if m.rows != rows {
                let current = m.ui.get_current();
                Self::show_rows(m, rows, material);
                m.ui.set_current(current);
            }
        }
    }

    /// Popover.autoClose: 5 s with the pointer away from the panel, it closes
    fn menu_hold(&mut self, st: &State) {
        // (a space's context menu has no autoClose)
        let want = self.menu.as_ref().is_some_and(|m| m.open && !m.hovered && !matches!(m.kind, MenuKind::Space(_)));
        if want {
            let tx = st.tx.clone();
            self.menu_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(MENU_AUTO_CLOSE_MS), move || {
                let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::MenuAutoClose)));
            });
        } else {
            self.menu_timer.stop();
        }
    }

    fn close_menu(&mut self, st: &mut State) {
        // (standalone, a System or Window menu Panels opened: Panels hears it
        // closed, so the next shortcut opens it again rather than closing it)
        if tessera_core::host::standalone()
            && matches!(self.shell_open.as_str(), "systemMenu" | "windowMenu")
            && self.menu.as_ref().is_some_and(|m| m.open && matches!(m.kind, MenuKind::System | MenuKind::Window))
        {
            bridge::call(&["panels", "close"]);
        }
        self.menu_timer.stop();
        if let Some(m) = &mut self.menu {
            if m.open {
                m.go_back();
                // (input passes through while it fades, as the QML's mask)
                m.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                m.surface.layer.commit();
                st.set_input_region(&m.surface, Some(&[]));
                m.region_sent = "closed".into();
                self.menu_never_shown(st);
            }
        }
        if !self.tray_menu.is_empty() {
            tray::unfollow();
        }
        // (a tray menu closed: the tucked-away tray's 12 s start again)
        if !self.tray_menu.is_empty() && self.tray_open {
            let tx = st.tx.clone();
            self.tray_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(12), move || {
                let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::TrayCollapse)));
            });
        }
        self.tray_menu.clear();
        self.refresh(st);
    }

    /// Closed before its first frame: it never moved, so nothing will say it's
    /// gone, and it stayed, an invisible layer over the whole screen
    fn menu_never_shown(&mut self, st: &mut State) {
        if self.menu.as_ref().is_some_and(|m| m.ui.get_openness() <= 0.001) {
            self.menu_closed(st);
        }
    }

    fn menu_closed(&mut self, st: &mut State) {
        // (closed: hidden, kept for the next one)
        if let Some(m) = self.menu.as_mut().filter(|m| !m.open) {
            st.shell.glass.set(&m.output, MENU_NS, &[]);
            m.glass_sent.clear();
            m.ui.set_gliding(false);
            m.ui.set_swapped(false);
            m.surface.hide();
        }
    }

    fn run(&mut self, st: &mut State, a: Action) {
        match a {
            Action::None => {}
            Action::Act(what, arg) => bridge::call(&["rustui", "act", what, &arg]),
            Action::Ipc(v) => bridge::call(&v.iter().map(String::as_str).collect::<Vec<_>>()),
            Action::Dispatch(d) => hypr::dispatch(d),
            Action::Tray(id) => {
                if let Some(MenuKind::Tray(key, path)) = self.menu.as_ref().map(|m| m.kind.clone()) {
                    // (its own Quit: one that doesn't is seen to, as the dock's)
                    let ends = self.menu.as_ref().is_some_and(|m| m.rows.iter().any(|r| r.action == Action::Tray(id) && tessera_core::services::quit::ends_it(&r.text)));
                    let name = st.shell.get::<Tray>().and_then(|t| t.items.iter().find(|i| i.key == key)).map(|i| i.label().to_string()).unwrap_or_default();
                    tray::menu_event(&key, &path, id, ends.then_some(name));
                }
            }
            Action::TraySub(id) => {
                if let Some(MenuKind::Tray(key, path)) = self.menu.as_ref().map(|m| m.kind.clone()) {
                    if let Some(m) = self.menu.as_mut() {
                        let label = m.rows.iter().find(|r| r.action == Action::TraySub(id)).map(|r| r.text.trim_end_matches(" ›").trim_end().to_string()).unwrap_or_default();
                        m.trail.push((id, label));
                        m.drill = Some(m.ui.get_hot_y());
                    }
                    tray::submenu(&key, &path, id, st.shell.sender(NAME));
                    tray::follow(&key, &path, id, st.shell.sender(NAME));
                }
            }
            Action::TrayBack => {
                if let Some(MenuKind::Tray(key, path)) = self.menu.as_ref().map(|m| m.kind.clone()) {
                    let up = self.menu.as_mut().and_then(|m| {
                        m.trail.pop();
                        m.drill = Some(0.0);
                        m.trail.last().map(|t| t.0)
                    });
                    match up {
                        Some(id) => tray::submenu(&key, &path, id, st.shell.sender(NAME)),
                        None => tray::menu(&key, &path, st.shell.sender(NAME)),
                    }
                    tray::follow(&key, &path, up.unwrap_or(0), st.shell.sender(NAME));
                }
            }
        }
    }

    fn menu_activated(&mut self, st: &mut State, i: i32) {
        let Some(row) = self.menu.as_ref().and_then(|m| m.rows.get(i as usize).cloned()) else { return };
        if row.separator || row.header || !row.enabled || self.menu.as_ref().is_some_and(|m| m.waiting) {
            return;
        }
        if !row.keep_open {
            self.close_menu(st);
        }
        self.run(st, row.action);
    }

    // ── What the bar's items do ──────────────────────────────────────────

    fn toggle_at(output: &str, panel: &str, x: f32) {
        // (and where it is, for when it opens by a shortcut)
        if x > 0.0 {
            anchors::remember(output, panel, x);
        }
        bridge::call(&["rustui", "act", "toggleAt", &format!("{panel} {output} {}", x.round())]);
    }

    fn clicked(&mut self, st: &mut State, output: String, id: String, right: bool, x: f32) {
        let was = self.menu.as_ref().filter(|m| m.open && m.output == output).map(|m| m.kind.clone());
        if self.menu.as_ref().is_some_and(|m| m.open) {
            self.close_menu(st);
        }
        let act = |what: &str, arg: &str| bridge::call(&["rustui", "act", what, arg]);
        if let Some(key) = id.strip_prefix("tray:") {
            // (its own menu open: the click closes it, as a toggle)
            if matches!(&was, Some(MenuKind::Tray(k, _)) if k == key) {
                return;
            }
            let Some(item) = st.shell.get::<Tray>().and_then(|t| t.items.iter().find(|i| i.key == key).cloned()) else { return };
            // (where to put a popup an app draws itself: under the item,
            // not the screen's top-left corner)
            let (ax, ay) = (x.round() as i32, BAR_H as i32);
            if !right && !item.item_is_menu {
                tray::activate(key, ax, ay);
            } else if !item.menu.is_empty() {
                self.open_menu(st, output, MenuKind::Tray(item.key.clone(), item.menu.clone()), x);
            } else if right {
                tray::context_menu(key, ax, ay);
            }
            return;
        }
        if let Some(b) = id.strip_prefix("util:") {
            match b {
                "screenshot" => bridge::call(&["screen", "region", "screenshot"]),
                "keyboard" => Self::toggle_at(&output, "keyboard", x),
                "colorPicker" => bridge::call(&["screen", "region", "color"]),
                "mic" => act("mic", ""),
                "darkMode" => act("darkMode", ""),
                "powerProfile" => act("powerProfile", ""),
                "record" => act("record", ""),
                _ => {}
            }
            return;
        }
        match id.as_str() {
            "recording" => act("stopRecording", ""),
            "shelf" => act("shelf", &output),
            "caffeine" => act("page", &format!("caffeine {output}")),
            "focus" => act("page", &format!("focus {output}")),
            "keyboard" => act("keyboardLayout", ""),
            "trayArrow" => {
                self.tray_open = !self.tray_open;
                // (tucked away again a while later, unless one of their menus is open)
                let tx = st.tx.clone();
                self.tray_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(12), move || {
                    let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::TrayCollapse)));
                });
                self.refresh(st);
            }
            "nowPlaying" => Self::toggle_at(&output, "nowPlaying", x),
            "resources" => Self::toggle_at(&output, "resourcesMenu", x),
            "weather" => Self::toggle_at(&output, "weatherMenu", x),
            "battery" => Self::toggle_at(&output, "batteryMenu", x),
            "bluetooth" => Self::toggle_at(&output, "bluetoothMenu", x),
            "wifi" => Self::toggle_at(&output, "wifiMenu", x),
            "sound" => Self::toggle_at(&output, "soundMenu", x),
            "privacy" => Self::toggle_at(&output, "privacyMenu", x),
            "ai" => Self::toggle_at(&output, "sidebar", x),
            "search" => Self::toggle_at(&output, "spotlight", x),
            "controlCenter" => Self::toggle_at(&output, "controlCenter", x),
            "clock" => Self::toggle_at(&output, "notificationCenter", x),
            _ => {}
        }
    }

    /// Spaces.go: a space that isn't there yet is made on its own display
    fn go(&self, st: &State, id: i32) {
        let snapshot = st.shell.get::<Snapshot>().cloned().unwrap_or_default();
        let exists = snapshot.workspaces.iter().any(|w| w.id == id);
        let shell = Self::shell_state(st);
        let owner = shell.get("spaces.bases").as_object().and_then(|o| o.iter().find(|(_, b)| b.as_i64() == Some(spaces::base_of(id) as i64)).map(|(n, _)| n.clone()));
        match owner {
            Some(o) if !exists => bridge::run(&["hyprctl", "eval", &format!("hl.dispatch(hl.dsp.focus({{ monitor = {o:?} }}))\nhl.dispatch(hl.dsp.focus({{ workspace = {id} }}))\n")]),
            _ => hypr::focus_workspace(id),
        }
    }

    /// The left half of the bar: brightness (with a backlight); the right: volume
    fn scrolled(&self, st: &State, left: bool, dy: f32) {
        if !Self::cfg(st).scroll_gestures {
            return;
        }
        let step = if dy > 0.0 { 0.05 } else { -0.05 };
        if left {
            // (as the brightness keys: the display you're working on, an
            // external monitor through DDC, else the backlight; it moved
            // only the backlight, the panel that was off; GitHub #3)
            tessera_core::shell::ask("brightness.step", serde_json::json!([step]));
        } else {
            let now = st.shell.get::<tessera_core::services::audio::Sound>().and_then(|s| s.sink().map(|d| d.volume)).unwrap_or(0.0);
            // (up never lowers: a sink past 100 % set elsewhere stays there)
            let v = if step > 0.0 { (now + step).min(1.0).max(now) } else { (now + step).clamp(0.0, 1.0) };
            if (v - now).abs() > 1e-9 {
                set_level(st, false, v, false);
            }
        }
    }

    fn qml_uid(&self, uid: i32) -> i64 {
        self.island.alerts.iter().find(|a| a.uid == uid as u64).map(|a| a.qml_uid).unwrap_or(0)
    }

    /// Glass with playerArt "island": the music's art as the open island, one
    /// picture per bar at the open island's size (made again only when the
    /// art, that size or the screen's scale change)
    fn island_art(&mut self) {
        let Some(src) = self.bg_art.2.clone() else { return };
        for b in &mut self.bars {
            if !b.ui.get_island_art() {
                continue;
            }
            let (w, h) = (b.ui.get_isl_want_w(), b.ui.get_isl_want_h());
            // (only the open island's size: closing keeps the last picture)
            if h < 60.0 {
                continue;
            }
            let scale = b.ui.window().scale_factor();
            let radius = b.ui.global::<ui::Theme>().get_radius_tile();
            let key = format!("{}|{w:.0}x{h:.0}|{scale}|{radius}", self.bg_art.0);
            if key == b.art_key {
                continue;
            }
            b.art_key = key;
            let t = std::time::Instant::now();
            if let Some(img) = island_art_picture(&src, w, h, radius, scale) {
                b.ui.set_island_art_img(img);
            }
            if tessera_core::env::is_set("DEBUG") {
                eprintln!("debug: island art {w:.0}x{h:.0} @{scale} made in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }

    /// Each island's size follows where its layout wants it on Qt's spring
    /// (IslandView.qml's SpringAnimation): a new size while it moves is a new
    /// target, from where it is with the speed it has
    fn island_size(&mut self, st: &State) {
        // (Reduce motion, and battery saver, which turns it on: the new size at once)
        let still = spring::still(&st.shell.cfg, tessera_core::saver::on());
        let trace = tessera_core::env::is_set("FRAMELOG");
        for b in &mut self.bars {
            let want = (b.ui.get_isl_want_w() as f64, b.ui.get_isl_want_h() as f64);
            let Some(sz) = b.size.clone() else {
                let t = b.ui.global::<ui::Theme>();
                let (k, d) = spring::island(t.get_material() || t.get_snappy(), t.get_expressive());
                // (epsilon half a pixel, as the HUD's: Qt's 0.01 kept a whole bar
                // redrawing for a second of sub-pixel tail after each change)
                b.size = Some(Rc::new(std::cell::RefCell::new((spring::Spring::at(want.0, k, d, ISLAND_EPSILON), spring::Spring::at(want.1, k, d, ISLAND_EPSILON)))));
                b.ui.set_isl_spring_w(want.0 as f32);
                b.ui.set_isl_spring_h(want.1 as f32);
                continue;
            };
            {
                let mut s = sz.borrow_mut();
                if (s.0.target() - want.0).abs() < 0.01 && (s.1.target() - want.1).abs() < 0.01 {
                    continue;
                }
                if tessera_core::env::is_set("DEBUG") && (s.0.moving() || s.1.moving()) {
                    eprintln!("debug: island {} size retargeted while moving: {:.0}x{:.0} -> {:.0}x{:.0}", b.output, s.0.target(), s.1.target(), want.0, want.1);
                }
                // (a pixel or less, at rest: a text's width changed under the pill;
                // no animation worth a frame for it)
                let small = !s.0.moving() && !s.1.moving() && (s.0.target() - want.0).abs() <= 1.0 && (s.1.target() - want.1).abs() <= 1.0;
                if still || small {
                    s.0.jump(want.0);
                    s.1.jump(want.1);
                    b.size_tick.stop();
                    b.ui.set_isl_spring_w(want.0 as f32);
                    b.ui.set_isl_spring_h(want.1 as f32);
                    continue;
                }
                let t = b.ui.global::<ui::Theme>();
                let (_, d) = spring::island(t.get_material() || t.get_snappy(), t.get_expressive());
                s.0.aim(want.0, d);
                s.1.aim(want.1, d);
            }
            if b.size_tick.running() {
                continue; // (the running tick carries it to the new size)
            }
            let ui = b.ui.as_weak();
            let out = b.output.clone();
            let mut last = std::time::Instant::now();
            let mut shown = (b.ui.get_isl_spring_w(), b.ui.get_isl_spring_h());
            b.size_tick.start_while(move || {
                let now = std::time::Instant::now();
                let ms = now.duration_since(last).as_secs_f64() * 1000.0;
                last = now;
                let mut s = sz.borrow_mut();
                // (a frame that took long, its content just made: on from here, no leap)
                s.0.advance(ms.min(spring::FRAME_MAX_MS));
                s.1.advance(ms.min(spring::FRAME_MAX_MS));
                // (only a change that shows: a tenth of a pixel or more, or the end)
                let (w, h) = (s.0.value() as f32, s.1.value() as f32);
                let done = !s.0.moving() && !s.1.moving();
                if done || (w - shown.0).abs() >= 0.1 || (h - shown.1).abs() >= 0.1 {
                    shown = (w, h);
                    if let Some(ui) = ui.upgrade() {
                        ui.set_isl_spring_w(w);
                        ui.set_isl_spring_h(h);
                    }
                }
                if trace {
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
                    eprintln!("framelog spring island@{out} {t:.6} +{ms:.1} {:.1}x{:.1}", s.0.value(), s.1.value());
                }
                s.0.moving() || s.1.moving()
            });
        }
    }

    /// The HUD's level bar follows its value on Qt's spring: a step while
    /// it moves retargets it (the speed kept), never starts it over
    fn hud_level(&mut self, st: &State) {
        let want = self.island.alerts.iter().find(|a| a.kind() == "hud" && !a.leaving).map(|a| a.event["value"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * HUD_BAR_PX);
        let Some(to) = want else {
            if self.hud_spring.take().is_some() {
                self.hud_tick.stop();
            }
            return;
        };
        let still = st.shell.look.material || spring::still(&st.shell.cfg, tessera_core::saver::on());
        let set = |bars: &[BarEntry], v: f64| {
            for b in bars {
                b.ui.set_hud_level((v / HUD_BAR_PX) as f32);
            }
        };
        let Some(sp) = self.hud_spring.clone() else {
            // (a new HUD: its bar starts at the level, as the QML's binding does)
            self.hud_spring = Some(std::rc::Rc::new(std::cell::RefCell::new(spring::Spring::at(to, 5.0, 0.4, 0.5))));
            set(&self.bars, to);
            return;
        };
        if (sp.borrow().target() - to).abs() < 1e-6 {
            // (at rest: a bar made since, another screen's, gets it too; the same value changes nothing)
            if !sp.borrow().moving() {
                set(&self.bars, sp.borrow().value());
            }
            return;
        }
        if still {
            sp.borrow_mut().jump(to);
            self.hud_tick.stop();
            set(&self.bars, to);
            return;
        }
        let was_moving = sp.borrow().moving() && self.hud_tick.running();
        sp.borrow_mut().retarget(to);
        if was_moving {
            return; // (the running tick carries it to the new target)
        }
        let bars: Vec<slint::Weak<ui::Bar>> = self.bars.iter().map(|b| b.ui.as_weak()).collect();
        let mut last = std::time::Instant::now();
        self.hud_tick.start_while(move || {
            let now = std::time::Instant::now();
            let mut s = sp.borrow_mut();
            s.advance(now.duration_since(last).as_secs_f64() * 1000.0);
            last = now;
            let v = (s.value() / HUD_BAR_PX) as f32;
            for b in bars.iter().filter_map(|w| w.upgrade()) {
                b.set_hud_level(v);
            }
            s.moving()
        });
    }

    /// The HUD showing: volume | mic | brightness
    fn hud_kind(&self) -> Option<String> {
        self.island.alerts.iter().find(|a| a.kind() == "hud").map(|a| a.event["hud"].as_str().unwrap_or("volume").to_string())
    }

    /// A click on the bar's strip caught by a menu or status menu over it
    /// (Popover's catcher: `Panels.barItemAt(..).clicked()`): the bar gets the
    /// click as if the pointer were there; on no item, its empty strip closes them
    fn bar_click(&mut self, output: &str, x: f32, y: f32) {
        let Some(b) = self.bars.iter().find(|b| b.output == output) else { return };
        let w = b.surface.window();
        let position = slint::LogicalPosition::new(x, y);
        use slint::platform::{PointerEventButton, WindowEvent};
        w.dispatch_event(WindowEvent::PointerMoved { position });
        w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        // (the pointer is really over the menu: nothing stays lit)
        w.dispatch_event(WindowEvent::PointerExited);
    }

    /// Where the song is now: the last reading, moved on while it plays
    fn position_now(&self, p: &mpris::Player) -> f64 {
        let (bus, pos, at) = &self.position;
        if *bus != p.bus {
            return 0.0;
        }
        let len = p.track.length as f64 / 1e6;
        let since = if p.playing { at.map_or(0.0, |t| t.elapsed().as_secs_f64()) } else { 0.0 };
        let now = pos + since;
        if len > 0.0 {
            now.min(len)
        } else {
            now
        }
    }

    /// The player's own volume when it has one, else the system output's
    fn volume_now(&self, st: &State) -> f64 {
        self.player_volume.unwrap_or_else(|| st.shell.get::<tessera_core::services::audio::Sound>().and_then(|s| s.sink().map(|d| d.volume)).unwrap_or(0.0))
    }

    fn muted_now(&self, st: &State) -> bool {
        match self.player_volume {
            Some(v) => v < 0.01,
            None => st.shell.get::<tessera_core::services::audio::Sound>().and_then(|s| s.sink().map(|d| d.muted)).unwrap_or(false),
        }
    }

    /// Ask the shown player where it is and how loud (a thread; M::Position)
    fn read_position(&self, st: &State) {
        let Some(p) = st.shell.get::<Players>().and_then(|p| p.chosen().cloned()) else { return };
        let tx = st.tx.clone();
        std::thread::spawn(move || {
            let get = |prop: &str| mpris::number(&p.bus, prop);
            let pos = get("Position").map(|us| us / 1e6);
            let vol = get("Volume");
            let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::Position(p.bus.clone(), pos, vol))));
        });
    }

    /// The recording microphone's level while its card shows: parec at 8 kHz
    /// mono, the peak of each 80 ms (PwNodePeakMonitor's); stopped (its
    /// process, by its own handle) when the card goes
    fn follow_meter(&mut self, st: &State, source: Option<String>) {
        let same = self.meter.as_ref().map(|m| &m.0) == source.as_ref();
        // (parec ended: the source unplugged, PipeWire restarted. Reaped
        // here, and started again: the meter froze, the child a zombie)
        let ended = self.meter.as_mut().is_some_and(|(_, c)| c.try_wait().ok().flatten().is_some());
        if same && !(ended && meter_may_restart(self.meter_at, std::time::Instant::now())) {
            return;
        }
        if let Some((_, mut child)) = self.meter.take() {
            let _ = child.kill();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            for b in &self.bars {
                b.ui.set_mic_level(0.0);
            }
        }
        let Some(src) = source else { return };
        let dev = if src == "default" { "@DEFAULT_SOURCE@".to_string() } else { src.clone() };
        let child = std::process::Command::new("parec")
            .args(["--raw", "--format=s16le", "--channels=1", "--rate=8000", "--latency-msec=40", "-d", &dev])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return };
        if let Some(mut out) = child.stdout.take() {
            let tx = st.tx.clone();
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = [0u8; 1280];
                while out.read_exact(&mut buf).is_ok() {
                    let peak = buf.chunks_exact(2).map(|c| (i16::from_le_bytes([c[0], c[1]]) as i32).unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0;
                    if tx.send(crate::Msg::Part(NAME, Box::new(M::MicLevel(peak.min(1.0))))).is_err() {
                        break;
                    }
                }
                // (it ended: the meter falls to nothing, not frozen where it was)
                let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::MicLevel(0.0))));
            });
        }
        self.meter_at = Some(std::time::Instant::now());
        self.meter = Some((src, child));
    }

    /// Dictation's level (host dictation.rs, 20 a second while listening):
    /// the waves move on; 3 s of speech shrink the card to the pill
    /// The voice's level while the assistant listens: its light follows it
    /// (round the screen, or the island's glow), no whole refresh
    /// Tessera's icon while the island holds the assistant: a frame every 40 ms
    /// (Reduce motion, battery saver: one still frame); stopped when it closes
    fn asst_logo_sync(&mut self, st: &State, open: bool) {
        if !open {
            self.asst_logo_timer.stop();
            return;
        }
        let Some(b) = self.bars.first() else { return };
        let th = b.ui.global::<ui::Theme>();
        let style = tessera_core::edgefx::Style::chosen(st.shell.cfg["circle"]["glow"].as_str().unwrap_or(""));
        let material = th.get_material();
        let key = format!("{style:?}{material}{:?}", th.get_m3_primary());
        if self.asst_logo.is_none() || self.asst_logo_for != key {
            let pal = material.then(|| [th.get_m3_primary(), th.get_m3_tertiary(), th.get_m3_secondary(), th.get_m3_primary().mix(&th.get_m3_tertiary(), 0.5)]);
            self.asst_logo = Some(tessera_core::assistant_logo::LogoAnim::new(tessera_core::assistant_logo::LogoFx::new(style, pal)));
            self.asst_logo_for = key;
        }
        if self.asst_logo_timer.running() {
            return;
        }
        let still = spring::still(&st.shell.cfg, tessera_core::saver::on());
        if let Some(l) = self.asst_logo.as_mut() {
            l.restart();
            let img = if still { l.still() } else { l.tick("idle", 0.0) };
            for b in &self.bars {
                b.ui.set_asst_logo(img.clone());
            }
        }
        if !still {
            let t = st.shell.sender(NAME);
            self.asst_logo_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(40), move || t(Box::new(M::AsstLogoTick)));
        }
    }

    fn asst_logo_tick(&mut self, st: &State) {
        let a = st.shell.get::<ShellState>().map(|s| s.get("assistant").clone()).unwrap_or_default();
        if a["stage"].as_str().unwrap_or("").is_empty() || assistant::mode_of(&a) == "centre" {
            self.asst_logo_timer.stop();
            return;
        }
        let mode = assistant::voice_mode(&a);
        let level = if matches!(mode, "listening" | "speaking") { self.asst_logo_level } else { 0.0 };
        if let Some(l) = self.asst_logo.as_mut() {
            let img = l.tick(mode, level);
            for b in &self.bars {
                b.ui.set_asst_logo(img.clone());
            }
        }
    }

    fn asst_level(&mut self, st: &mut State, raw: f32) {
        self.asst_logo_level = raw.clamp(0.0, 1.0);
        if self.asst_light.phase != tessera_core::edgefx::assist::Phase::Listening {
            return;
        }
        // (the island's waveform: the bar's twelve, the pill's five)
        if !self.asst_stage.is_empty() {
            self.asst_wave.push(raw);
            self.asst_wave_rows.set(dictation::bars(&self.asst_wave, 12));
            self.asst_pill_rows.set(dictation::bars(&self.asst_wave, dictation::PILL_BARS));
        }
        self.asst_light.level(raw);
        for b in &self.bars {
            b.ui.set_asst_level(raw);
        }
        let still = spring::still(&st.shell.cfg, tessera_core::saver::on());
        let (blur, alpha) = self.asst_light.island_glow(&st.shell.cfg, still);
        for b in &self.bars {
            b.ui.set_asst_glow_blur(blur);
            b.ui.set_asst_glow_alpha(alpha);
        }
    }

    /// The assistant's panel: its rows for the host's state and the words
    /// typed (assistant::panel), drawn (an app's icon looked up once by name)
    fn asst_panel_rows(&mut self, asst: &serde_json::Value) {
        // (the island's: none since it's a chat (28 Nov evening): Enter sends, the
        // questions for you are inline in the conversation)
        let _ = asst;
        let rows: Vec<assistant::PanelRow> = Vec::new();
        let mut drawn = Vec::with_capacity(rows.len());
        let mut last_section = "";
        for r in &rows {
            let img = if r.icon.is_empty() {
                None
            } else {
                self.asst_icons.entry(r.icon.clone()).or_insert_with(|| crate::icon_theme::find(&r.icon, None).and_then(|p| load(&p))).clone()
            };
            let head = r.section != last_section;
            drawn.push(ui::AsstRow {
                kind: r.kind.into(),
                head: if head { r.section.into() } else { SharedString::new() },
                sep: !head,
                title: r.title.as_str().into(),
                subtitle: r.subtitle.as_str().into(),
                glyph: crate::icons::glyph_or(&r.glyph, "sparkle").into(),
                has_img: img.is_some(),
                img: img.unwrap_or_default(),
                tessera: r.tessera,
                busy: r.busy,
            });
            last_section = r.section;
        }
        if self.asst_sel >= rows.len() as i32 {
            self.asst_sel = -1;
        }
        self.asst_panel = rows;
        self.asst_rows.set(drawn);
        for b in &self.bars {
            b.ui.set_asst_sel(self.asst_sel);
        }
    }

    /// "— Ask Tessera" after the typed words (assistant::hint_markdown), in each bar's dim ink
    fn asst_hint(&self) {
        for b in &self.bars {
            let th = b.ui.global::<ui::Theme>();
            let dim = if th.get_material() { th.get_m3_on_surface_variant() } else { slint::Color::from_argb_u8(0x73, 0xff, 0xff, 0xff) };
            let md = assistant::hint_markdown(&self.asst_draft, &assistant::hex(dim));
            b.ui.set_asst_hint(slint::StyledText::from_markdown(&md).unwrap_or_default());
        }
    }

    /// A row of the assistant's panel run (Enter on it, or a click)
    fn asst_run(&mut self, st: &State, i: usize) {
        let Some(r) = self.asst_panel.get(i) else { return };
        let busy = st.shell.get::<ShellState>().is_some_and(|s| {
            let setup = &s.get("assistant")["setup"];
            setup["installing"].as_bool().unwrap_or(false) || setup["pulling"].as_str().is_some_and(|p| !p.is_empty())
        });
        if let Some((call, args)) = assistant::run_call(r, &self.asst_draft, busy) {
            tessera_core::shell::ask(&call, args);
        }
    }

    fn dict_level(&mut self, st: &mut State, raw: f32) {
        if self.dict.stage != "listening" {
            return;
        }
        self.dict_wave.push(raw);
        self.dict_tile.set(dictation::bars(&self.dict_wave, dictation::TILE_BARS));
        self.dict_bars.set(dictation::bars(&self.dict_wave, dictation::PILL_BARS));
        if self.dict.heard(raw) {
            self.refresh(st);
        }
    }

    /// Dictation's row and its words, from the host's state (`dictation`):
    /// the words keep their elements while they stay the same; new and
    /// corrected ones arrive blurred (fresh), guesses dim until they settle
    fn dict_view(&mut self, dc: &serde_json::Value, now_ms: f64) -> ui::DictView {
        let s = |k: &str| dc[k].as_str().unwrap_or("").to_string();
        let stage = s("stage");
        let listening = stage == "listening";
        let started = dc["startedAt"].as_f64().unwrap_or(0.0);
        let max = dc["maxSeconds"].as_f64().unwrap_or(120.0);
        let elapsed = if started > 0.0 { ((now_ms - started) / 1000.0).max(0.0) } else { 0.0 };
        // (no words while you speak: only the typed ones, once it's done,
        // revealed one after another, the top line first)
        // (a voice command: the words as recognised, as soon as they are)
        let voice = dc["voice"].as_bool() == Some(true);
        let said = if stage == "done" || voice { s("typed") } else { String::new() };
        if said.is_empty() {
            self.dict_words.clear();
        } else {
            self.dict_words.update(&said, now_ms);
        }
        let list = self.dict_words.list();
        let (top, bottom) = dictation::two_lines(list, dictation::LINE_CHARS);
        let n_top = top.len();
        let word = |(k, i): (usize, usize)| {
            let w = &list[i];
            ui::DictWord {
                id: w.id as i32,
                text: w.text.as_str().into(),
                fresh: now_ms - w.born < dictation::FRESH_MS,
                delay: dictation::reveal_delay(k) as i32,
            }
        };
        let top_rows: Vec<ui::DictWord> = top.into_iter().enumerate().map(word).collect();
        let bottom_rows: Vec<ui::DictWord> = bottom.into_iter().enumerate().map(|(k, i)| word((n_top + k, i))).collect();
        self.dict_top.set_keyed(top_rows, |w| w.id);
        self.dict_bottom.set_keyed(bottom_rows, |w| w.id);
        let left = if listening { dictation::left(elapsed, max) } else { None };
        // (the time stops where you stopped)
        if listening || stage.is_empty() {
            self.dict_secs = elapsed.floor() as i64;
        }
        let secs = self.dict_secs;
        let time = format!("{}:{:02}", secs / 60, secs % 60);
        if voice {
            // the big line: the time while it listens, then what it'll do
            // ("I'll open Firefox", "Close Firefox?"); under it, what's happening
            let title = s("title");
            let big = if title.is_empty() { time } else { title };
            let status = s("status");
            return ui::DictView {
                stage: stage.as_str().into(),
                elapsed_shape: zeros(&big).into(),
                elapsed: big.into(),
                status: if status.is_empty() { dictation::status(&stage, left.as_deref()) } else { status }.into(),
                warn: left.is_some(),
                said: said.into(),
                hint: s("hint").into(),
            };
        }
        ui::DictView {
            stage: stage.as_str().into(),
            elapsed_shape: zeros(&time).into(),
            elapsed: time.into(),
            status: dictation::status(&stage, left.as_deref()).into(),
            warn: left.is_some(),
            said: said.into(),
            hint: dictation::hint(&s("mode")).into(),
        }
    }

    /// While an island is open with music: read it each second
    fn follow_position(&mut self, st: &State, want: bool) {
        if want && !self.pos_timer.running() {
            self.read_position(st);
            let tx = st.tx.clone();
            self.pos_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
                let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::PosTick)));
            });
        } else if !want && self.pos_timer.running() {
            self.pos_timer.stop();
        }
    }

    fn seek(&mut self, st: &mut State, frac: f32) {
        let Some(p) = st.shell.get::<Players>().and_then(|p| p.chosen().cloned()) else { return };
        if p.track.length <= 0 {
            return;
        }
        let target = (frac.clamp(0.0, 1.0) as f64 * p.track.length as f64) as i64;
        tessera_core::services::mpris::seek(&p.bus, &p.track, target, (self.position_now(&p) * 1e6) as i64);
        self.position = (p.bus.clone(), target as f64 / 1e6, Some(std::time::Instant::now()));
        for b in &mut self.bars {
            b.live_key.clear();
        }
        self.refresh(st);
    }

    fn set_volume(&mut self, st: &mut State, v: f32) {
        let v = v.clamp(0.0, 1.0) as f64;
        match (self.player_volume, st.shell.get::<Players>().and_then(|p| p.chosen().cloned())) {
            (Some(_), Some(p)) => {
                mpris::set_volume(&p.bus, v);
                self.player_volume = Some(v);
            }
            _ => set_level(st, false, v, true),
        }
        for b in &mut self.bars {
            b.live_key.clear();
        }
        self.refresh(st);
    }

    fn toggle_mute(&mut self, st: &mut State) {
        match self.player_volume {
            Some(v) if v > 0.01 => {
                self.saved_volume = v;
                self.set_volume(st, 0.0);
            }
            Some(_) => {
                let back = if self.saved_volume > 0.01 { self.saved_volume } else { 0.6 };
                self.set_volume(st, back as f32);
            }
            None => toggle_muted(st, false),
        }
    }

    /// Bring the player's window forward (MPRIS Raise, and its window by class), then close panels
    fn open_player(&mut self, st: &mut State) {
        let Some(p) = st.shell.get::<Players>().and_then(|p| p.chosen().cloned()) else { return };
        mpris::raise(&p.bus);
        let want = p.bus.trim_start_matches("org.mpris.MediaPlayer2.").split('.').next().unwrap_or("").to_lowercase();
        if let Some(c) = st.shell.get::<Snapshot>().and_then(|s| s.clients.iter().find(|c| !want.is_empty() && c.class.to_lowercase().contains(&want)).cloned()) {
            hypr::dispatch(format!("hl.dsp.focus({{ window = \"address:{}\" }})", c.address));
        }
        bridge::call(&["panels", "close"]);
    }

    /// An activity's control: of the pill (its pieces) or, `all`, of every
    /// one (the open card, a row)
    fn island_control(&mut self, st: &mut State, kind: &str, i: i32, all: bool) {
        if kind == "music" {
            let Some(p) = st.shell.get::<Players>().and_then(|p| p.chosen().cloned()) else { return };
            let cfg = Self::cfg(st);
            let mut cmds = Vec::new();
            for (piece, cmd) in [("prev", "Previous"), ("play", "PlayPause"), ("next", "Next")] {
                if all || cfg.shows("music", piece) {
                    cmds.push(cmd);
                }
            }
            if let Some(cmd) = cmds.get(i as usize) {
                mpris::control(&p.bus, cmd);
                if *cmd == "PlayPause" {
                    // (shown at once; the player's own word follows)
                    self.play_shown = Some((p.bus.clone(), !self.shown_playing(&p), std::time::Instant::now()));
                    let tx = st.tx.clone();
                    slint::Timer::single_shot(std::time::Duration::from_millis(1500), move || {
                        let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::PlaySettle)));
                    });
                    self.update_activities(st);
                    self.refresh(st);
                }
            }
        } else if all {
            // (all at once, the others are rows, without "reset": the index counts without it)
            let Some(a) = self.island.activities.iter().find(|a| a.kind == kind) else { return };
            let rows = Self::cfg(st).activity_mode == "all";
            let idx = if rows { a.all.iter().enumerate().filter(|(_, c)| c.0 != "reset").nth(i as usize).map(|(j, _)| j) } else { Some(i as usize) };
            if let Some(j) = idx {
                bridge::call(&["rustui", "act", "live", &format!("{kind} {j} all")]);
            }
        } else {
            bridge::call(&["rustui", "act", "live", &format!("{kind} {i}")]);
        }
    }

    fn handle(&mut self, st: &mut State, m: M) {
        match m {
            M::Tick => self.tick(st),
            M::Squeeze => self.refresh(st),
            M::PlaySettle => {
                if self.play_shown.as_ref().is_some_and(|(_, _, t)| t.elapsed() >= std::time::Duration::from_millis(1400)) {
                    self.play_shown = None;
                    self.update_activities(st);
                    self.refresh(st);
                }
            }
            M::Sweep => {
                let on = st.pointer_surface();
                for b in &self.bars {
                    if b.ui.get_hovered() && !on.as_ref().is_some_and(|p| Rc::ptr_eq(p, &b.surface)) {
                        b.surface.window().dispatch_event(slint::platform::WindowEvent::PointerExited);
                    }
                }
                if self.island.sweep(ms_now()) {
                    self.refresh(st);
                }
                self.arm_sweep(st);
            }
            M::MusicLinger => {
                self.update_activities(st);
                self.refresh(st);
            }
            M::TrayCollapse => {
                if self.tray_menu.is_empty() && self.tray_open {
                    self.tray_open = false;
                    self.refresh(st);
                }
            }
            M::NameDone(name) => {
                let asked = st.shell.get::<ShellState>().map(|s| s.str("names.window").to_string()).unwrap_or_default();
                match name {
                    Some(n) if !asked.is_empty() => tessera_core::wm::ask("names.window", serde_json::json!([asked, n])),
                    _ => tessera_core::wm::ask("names.cancel", serde_json::json!([])),
                }
            }
            M::NameEdit => tessera_core::wm::ask("names.ask", serde_json::json!([])),
            M::NameMenu(o, x, y) => {
                let a = st.shell.get::<Snapshot>().map(|s| s.window.address.clone()).unwrap_or_default();
                let a = if a.is_empty() || a.starts_with("0x") { a } else { format!("0x{a}") };
                if !a.is_empty() {
                    tessera_core::wm::ask("names.menu", serde_json::json!([a, o, x, y]));
                }
            }
            M::Menu(o, kind, x) => {
                let k = match kind.as_str() {
                    "app" => MenuKind::App,
                    "window" => MenuKind::Window,
                    _ => MenuKind::System,
                };
                self.open_menu(st, o, k, x);
            }
            M::Clicked(o, id, right, x) => self.clicked(st, o, id, right, x),
            M::MenuActivated(i) => self.menu_activated(st, i),
            M::MenuTile(i, j) => {
                let a = self.menu.as_ref().and_then(|m| m.rows.get(i as usize)).and_then(|r| r.tiles.get(j as usize)).map(|t| t.action.clone());
                if let Some(a) = a {
                    self.close_menu(st);
                    self.run(st, a);
                }
            }
            M::MenuStep(d) => {
                if let Some(m) = &self.menu {
                    let next = menus::step(&m.rows, m.ui.get_current(), d);
                    m.ui.set_current(next);
                }
            }
            M::MenuDismissed => self.close_menu(st),
            M::MenuClosed => self.menu_closed(st),
            M::MenuHovered(h) => {
                if let Some(m) = self.menu.as_mut() {
                    m.hovered = h;
                }
                self.menu_hold(st);
            }
            M::BarClick(o, x, y) => self.bar_click(&o, x, y),
            M::ShelfHot(on) => {
                if let Some(d) = self.drag.as_mut() {
                    d.1 = on;
                }
            }
            M::LevelPick(id) => {
                use tessera_core::services::audio::{self, Cmd};
                if let Some(page) = id.strip_prefix("page:") {
                    // App volumes › and back
                    self.levels_page = if page == "apps" { "apps".into() } else { String::new() };
                    self.refresh(st);
                } else if id == "settings" {
                    let page = if self.hud_kind().as_deref() == Some("brightness") { "displays" } else { "sound" };
                    tessera_core::shell::ask("panels.openSettings", serde_json::json!([page]));
                    self.levels_open = false;
                    self.island.hold(false, ms_now());
                    self.refresh(st);
                } else if id == "out:toggle" {
                    // the ⋯ sheet's output: its list opens, or is put away
                    self.out_open = !self.out_open;
                    self.mix_pick.clear();
                    self.refresh(st);
                } else if let Some(k) = id.strip_prefix("mixout:").map(|k| k.strip_prefix("app:").unwrap_or(k)) {
                    // an app's output button: its outputs listed under it, or put away
                    self.mix_pick = if self.mix_pick == k { String::new() } else { k.to_string() };
                    self.refresh(st);
                } else if let Some((k, sink)) = id.strip_prefix("mixto:").and_then(|t| t.split_once('\u{1f}')) {
                    use tessera_core::services::appmix;
                    let snd = st.shell.get::<tessera_core::services::audio::Sound>().cloned().unwrap_or_default();
                    if let Some(a) = appmix::find(&snd, k) {
                        appmix::send_all(appmix::move_plan(&a, &snd, sink));
                    }
                    self.mix_pick.clear();
                    self.refresh(st);
                } else if let Some(n) = id.strip_prefix("sink:") {
                    audio::send(Cmd::DefaultSink(n.to_string()));
                    // (the ⋯ sheet's list: picked, it's put away)
                    if self.out_open {
                        self.out_open = false;
                        self.refresh(st);
                    }
                } else if let Some(n) = id.strip_prefix("source:") {
                    audio::send(Cmd::DefaultSource(n.to_string()));
                }
            }
            M::LevelSet(id, v) => {
                use tessera_core::services::{appmix, audio::Sound};
                if let Some(k) = id.strip_prefix("app:") {
                    // (every stream of the app; moving its level unmutes it)
                    if let Some(a) = st.shell.get::<Sound>().and_then(|s| appmix::find(s, k)) {
                        appmix::send_all(appmix::volume_cmds(&a, v as f64));
                    }
                } else if let Some(d) = id.strip_prefix("display:") {
                    tessera_core::shell::ask("brightness.setFor", serde_json::json!([d, v.clamp(0.0, 1.0), true]));
                }
            }
            M::RecentRun(hid) => tessera_core::shell::ask("island.alertAct", serde_json::json!([hid])),
            M::RecentForget(hid) => tessera_core::shell::ask("island.forget", serde_json::json!([hid])),
            M::RecentMore => {
                // (the island closes with the click: it stayed, emptied, under
                // the pointer while Notification Center opened)
                for b in &mut self.bars {
                    b.hover_open = false;
                }
                self.refresh(st);
                bridge::call(&["panels", "open", "notificationCenter"]);
            }
            M::RecentClear => tessera_core::shell::ask("island.clear", serde_json::json!([])),
            M::Seek(f) => self.seek(st, f),
            M::Volume(v) => self.set_volume(st, v),
            M::Mute => self.toggle_mute(st),
            M::OpenPlayer => self.open_player(st),
            M::IslandEscape => {
                // (Esc on a ringing call declines it; else the newest alert goes)
                if self.island.ringing() {
                    bridge::call(&["calls", "decline"]);
                } else if let Some(uid) = self.island.event().map(|a| a.uid) {
                    let q = self.qml_uid(uid as i32);
                    self.island.remove(uid);
                    if q != 0 {
                        bridge::call(&["rustui", "act", "islandRemove", &q.to_string()]);
                    }
                    self.refresh(st);
                }
            }
            M::OpenCast => {
                let output = self.bars.iter().find(|b| b.hovered).or(self.bars.first()).map(|b| b.output.clone()).unwrap_or_default();
                bridge::call(&["rustui", "act", "page", &format!("cast {output}")]);
            }
            M::LevelMute(id) => {
                use tessera_core::services::{appmix, audio::Sound};
                if let Some(k) = id.strip_prefix("app:") {
                    if let Some(a) = st.shell.get::<Sound>().and_then(|s| appmix::find(s, k)) {
                        appmix::send_all(appmix::mute_cmds(&a));
                    }
                }
            }
            M::IslandFocusAt(i) => {
                if self.island.focus_at(i.max(0) as usize) {
                    self.refresh(st);
                }
            }
            M::MicLevel(v) => {
                for b in &self.bars {
                    b.ui.set_mic_level(v);
                }
            }
            M::PosTick => self.read_position(st),
            // (a late answer from the player shown before this one)
            M::Position(bus, ..) if st.shell.get::<Players>().and_then(|p| p.chosen()).is_some_and(|p| p.bus != bus) => {}
            M::Position(bus, pos, vol) => {
                if let Some(p) = pos {
                    self.position = (bus, p, Some(std::time::Instant::now()));
                }
                self.player_volume = vol;
                for b in &mut self.bars {
                    b.live_key.clear();
                }
                self.refresh(st);
            }
            M::EmptyClick => {
                if self.menu.as_ref().is_some_and(|m| m.open) {
                    self.close_menu(st);
                }
                // (a status menu, the Control Center… Panels' popover open: closed)
                if !self.shell_open.is_empty() {
                    bridge::call(&["panels", "close"]);
                }
            }
            M::MenuAutoClose => {
                if self.menu.as_ref().is_some_and(|m| m.open && !m.hovered) {
                    self.close_menu(st);
                }
            }
            M::Go(id) => self.go(st, id),
            M::SpaceMenu(o, id, x) => self.open_menu(st, o, MenuKind::Space(id), x),
            M::Arrow(o, d) => {
                if let Some(b) = self.bars.iter_mut().find(|b| b.output == o) {
                    b.start += d;
                }
                self.refresh(st);
            }
            M::SpaceWheel(d) => hypr::dispatch(format!("hl.dsp.focus({{ workspace = \"m{}1\" }})", if d > 0 { "+" } else { "-" })),
            M::Scrolled(left, dy) => self.scrolled(st, left, dy),
            M::IslandHover(o, on) => {
                if let Some(b) = self.bars.iter_mut().find(|b| b.output == o) {
                    b.hover_open = on;
                }
                // (the assistant answered: the pointer leaving folds it to its pill)
                if o == self.asst_output || self.asst_output.is_empty() {
                    self.asst_fold.hover(on);
                }
                self.refresh(st);
            }
            M::IslandPill(o) => {
                if let Some(b) = self.bars.iter_mut().find(|b| b.output == o) {
                    b.fs_open = true;
                }
                self.refresh(st);
            }
            M::IslandCycle(dx, dy) => {
                // (Slint's wheel: logical px, up positive; Qt's angleDelta: 120 a notch)
                if self.island.scroll(dx as f64 * 8.0, dy as f64 * 8.0, ms_now()) != 0 {
                    self.refresh(st);
                }
            }
            M::IslandControl(k, i, all) => self.island_control(st, &k, i, all),
            // the HUD's symbol: mute (not brightness)
            M::IslandAct(_, which) if which == "mute" => match self.hud_kind().as_deref() {
                Some("brightness") => {}
                Some("mic") => toggle_muted(st, true),
                _ => toggle_muted(st, false),
            },
            // the HUD's button: the outputs or inputs (the shell's Sound menu
            // under it), the displays (the Control Center's brightness)
            M::IslandAct(_, which) if which.starts_with("levels ") => {
                let output = self.bars.iter().find(|b| b.hovered).or(self.bars.first()).map(|b| b.output.clone()).unwrap_or_default();
                let _ = output;
                // IslandLevels: the outputs or inputs (and the apps), or the displays, inline under the row
                self.levels_open = !self.levels_open;
                self.levels_page.clear();
                self.island.hold(self.levels_open, ms_now());
                self.refresh(st);
            }
            M::IslandAct(_, which) if which == "answer" || which == "decline" => bridge::call(&["calls", &which]),
            M::IslandAct(uid, which) => {
                let q = self.qml_uid(uid);
                bridge::call(&["rustui", "act", "islandAct", &format!("{q} {which}")]);
                self.island.dismiss(ms_now());
                self.refresh(st);
            }
            M::IslandDismiss(uid) => {
                let q = self.qml_uid(uid);
                self.island.remove(uid as u64);
                if q != 0 {
                    bridge::call(&["rustui", "act", "islandRemove", &q.to_string()]);
                }
                self.refresh(st);
            }
            M::IslandLevel(v) => {
                let v = v.clamp(0.0, 1.0);
                match self.hud_kind().as_deref() {
                    Some("brightness") => tessera_core::services::brightness::set(v as f64),
                    Some("mic") => set_level(st, true, v as f64, false),
                    _ => set_level(st, false, v as f64, false),
                }
            }
            M::IslandPin => bridge::call(&["rustui", "act", "islandPin", ""]),
            M::IslandMore(o, what) => {
                let kind = self.card_kind.clone();
                if self.more.event(&o, &what, &kind) {
                    // (closed: its lists put away for next time)
                    if !self.more.is_open() {
                        self.out_open = false;
                        self.mix_pick.clear();
                    }
                    self.refresh(st);
                }
            }
            M::AsstLightEnd => self.asst_light.ended(st),
            M::AsstGlow => {
                let still = spring::still(&st.shell.cfg, tessera_core::saver::on());
                let (blur, alpha) = self.asst_light.island_glow(&st.shell.cfg, still);
                for b in &self.bars {
                    b.ui.set_asst_glow_blur(blur);
                    b.ui.set_asst_glow_alpha(alpha);
                }
            }
            M::AsstLogoTick => self.asst_logo_tick(st),
            M::AsstAct(w, x) => {
                if assistant::local_act(&w) {
                    match (w.as_str(), x.as_str()) {
                        ("fold", "min") => self.asst_fold.minimize(),
                        ("fold", "open") => self.asst_fold.open(),
                        _ => {}
                    }
                    // (Show more: the island grows on its spring for the whole answer)
                    self.refresh(st);
                    self.island_size(st);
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
                let x = if w == "speak" && x.is_empty() {
                    st.shell.get::<ShellState>().and_then(|s| s.get("assistant")["answer"].as_str().map(String::from)).unwrap_or_default()
                } else {
                    x
                };
                if w == "speak" {
                    self.asst_spoken = x.clone();
                }
                let (call, args) = assistant::call_for(&w, &x);
                tessera_core::shell::ask(&call, args);
            }
            M::AsstDraft(text) => {
                if text != self.asst_draft {
                    self.asst_draft = text.clone();
                    self.asst_sel = -1;
                    // (the Tessera row and the hint now; the host's suggestions a moment later)
                    let asst = st.shell.get::<ShellState>().map(|s| s.get("assistant").clone()).unwrap_or_default();
                    self.asst_panel_rows(&asst);
                    self.asst_hint();
                    for b in &self.bars {
                        b.ui.set_asst_sel(-1);
                    }
                    self.island_size(st);
                    tessera_core::shell::ask("assistant.draft", serde_json::json!([text]));
                }
            }
            M::AsstKey(k) => {
                let selectable: Vec<bool> = self.asst_panel.iter().map(|r| r.selectable()).collect();
                match assistant::nav(&selectable, self.asst_sel, &k) {
                    assistant::Nav::Move(i) => {
                        self.asst_sel = i;
                        for b in &self.bars {
                            b.ui.set_asst_sel(i);
                        }
                    }
                    assistant::Nav::Run(i) => self.asst_run(st, i),
                    assistant::Nav::Ask => {
                        // (the composer's Enter: what's typed is asked, at any stage)
                        if let Some((call, args)) = assistant::send_call(&self.asst_draft, "island") {
                            tessera_core::shell::ask(&call, args);
                        }
                    }
                    assistant::Nav::Close => tessera_core::shell::ask("assistant.close", serde_json::json!([])),
                    assistant::Nav::None => {}
                }
            }
            M::AsstPick(i) => {
                if let Ok(i) = usize::try_from(i) {
                    self.asst_run(st, i);
                }
            }
            M::Ask => tessera_core::shell::ask("assistant.open", serde_json::json!(["island"])),
            M::TourAct(w) => tessera_core::shell::ask("tour.act", serde_json::json!([w])),
            M::ResPopover(o, key, open, x, y) => {
                let v = if open { serde_json::json!({"open": true, "key": key, "x": x, "y": y, "screen": o}) } else { serde_json::json!({"open": false, "key": key, "screen": o}) };
                let _ = st.tx.send(crate::Msg::Part("resources", Box::new(v)));
            }
            M::IslandHold(on) => {
                self.island.hold(on, ms_now());
                bridge::call(&["rustui", "act", "islandHold", if on { "1" } else { "0" }]);
                self.arm_sweep(st);
            }
            M::Picture(url, path, px) => {
                // (what the decoder couldn't read, an SVG, is loaded here)
                let img = px.map(slint::Image::from_rgba8).or_else(|| path.and_then(|p| tessera_core::away::file(&p)).and_then(|p| load(&p)));
                if img.is_some() {
                    self.pictures.insert(url, img);
                    self.pictures_in += 1;
                    self.refresh(st);
                }
            }
            M::Art(url, path, px) => {
                if url == self.art.0 {
                    self.art.1 = px.map(slint::Image::from_rgba8).or_else(|| path.as_deref().and_then(tessera_core::away::file).and_then(|p| load(&p)));
                    self.bg_art.0.clear();
                    for b in &mut self.bars {
                        // (the island's cut of it: made from the picture before)
                        b.art_key.clear();
                    }
                    self.refresh(st);
                }
            }
        }
    }

    /// The input region: the bar strip (or its 2 px edge while hidden), the island
    fn region(b: &BarEntry, cfg: &settings::Bar) -> Vec<(i32, i32, i32, i32)> {
        let (w, h) = b.surface.logical_size();
        let ui = &b.ui;
        let mut r = Vec::new();
        let chrome = b.seen;
        let revealed = ui.get_revealed();
        // (the assistant open in this island: the whole window, which covers
        // the screen meanwhile, so a press outside the island closes it)
        // (the ⋯ sheet open: the same, a press outside it closes it)
        if (cfg.island && revealed && (ui.get_island_typing() || ui.get_island_grab())) || ui.get_name_asking() {
            return vec![(0, 0, w as i32, h as i32)];
        }
        if revealed && chrome {
            r.push((0, 0, w as i32, BAR_H as i32));
        } else if cfg.auto_hide {
            r.push((0, 0, w as i32, 2));
        }
        if cfg.island && revealed && ui.get_below_o() > 0.01 {
            r.push((ui.get_below_x().floor() as i32, ui.get_below_y().floor() as i32, ui.get_below_w().ceil() as i32, ui.get_below_h().ceil() as i32));
        }
        // the assistant's results panel
        if cfg.island && revealed && ui.get_apanel_o() > 0.01 && ui.get_apanel_h() > 0.5 {
            r.push((ui.get_apanel_x().floor() as i32, ui.get_apanel_y().floor() as i32, ui.get_apanel_w().ceil() as i32, ui.get_apanel_h().ceil() as i32));
        }
        if cfg.island && revealed && ui.get_island_mode() != 4 {
            r.push((ui.get_isl_x().floor() as i32 - 4, 0, ui.get_isl_w().ceil() as i32 + 8, (ui.get_isl_y() + ui.get_isl_h()).ceil() as i32 + 4));
        }
        r
    }
}

/// IslandStatus.qml's figures: the battery (when there is one), CPU, the
/// temperature (with a reading) and memory
fn island_stats(bat: &Battery, shell: &ShellState) -> ui::IslandStats {
    let pct = |v: f64| format!("{}%", (v * 100.0).round() as i64);
    let temp = shell.num("resources.temperature");
    let level = (bat.percent / 100.0).clamp(0.0, 1.0) as f32;
    let zero = |t: &str| -> SharedString { t.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect::<String>().into() };
    let (cpu, mem) = (pct(shell.num("resources.cpu")), pct(shell.num("resources.memory")));
    let temp_s = if temp > 0.0 { format!("{}°", temp.round() as i64) } else { String::new() };
    ui::IslandStats {
        battery_shape: zero(&format!("{}%", (level * 100.0).round())),
        cpu_shape: zero(&cpu),
        temp_shape: zero(&temp_s),
        mem_shape: zero(&mem),
        battery: bat.present,
        level,
        charging: bat.state == 1 || bat.state == 4,
        cpu: pct(shell.num("resources.cpu")).into(),
        temp: if temp > 0.0 { format!("{}°", temp.round() as i64).into() } else { SharedString::new() },
        mem: pct(shell.num("resources.memory")).into(),
        hot: shell.bool("island.hot"),
        cpu_icon: glyph("cpu").into(),
        temp_icon: glyph("thermometer-simple").into(),
        mem_icon: glyph("memory").into(),
    }
}

/// The art as the open island (Glass, playerArt "island"): `w` × `h` logical
/// px at `scale`, the picture cropped as `cover`, opaque to 30 % of the height
/// then fading to clear at the bottom, cut to the glass's squircle (n = 4,
/// reaching 1.28 × the radius) at the four corners: what island.slint drew
/// with ~100 clipped strips, as one picture
fn island_art_picture(img: &slint::Image, w: f32, h: f32, radius: f32, scale: f32) -> Option<slint::Image> {
    let src = img.to_rgba8()?;
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let (pw, ph) = ((w * scale).round().max(1.0) as usize, (h * scale).round().max(1.0) as usize);
    if sw == 0 || sh == 0 || pw > 4096 || ph > 4096 {
        return None;
    }
    let px = src.as_slice();
    let (w, h) = (w as f64, h as f64);
    // cover: the art scaled to fill, centred
    let c = (w / sw as f64).max(h / sh as f64);
    let (ox, oy) = ((w - sw as f64 * c) / 2.0, (h - sh as f64 * c) / 2.0);
    let re = (radius as f64 * 1.28).min(w.min(h) / 2.0);
    let inset = |d: f64| -> f64 {
        if d >= re {
            return 0.0;
        }
        re - re * (1.0 - ((re - d) / re.max(1.0)).powi(4)).max(0.0).powf(0.25)
    };
    let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(pw as u32, ph as u32);
    let o = out.make_mut_slice();
    for y in 0..ph {
        let ly = (y as f64 + 0.5) / scale as f64;
        let f = ly / h;
        // (29 Nov, "I want the cover to be seen": whole to 60 %, then only
        // half fading under the rows, which the scrim darkens; was gone by the foot)
        let fade = if f < 0.6 { 1.0 } else { 1.0 - 0.45 * (f - 0.6) / 0.4 };
        let cut = inset(ly.min(h - ly));
        let sy = ((ly - oy) / c - 0.5).clamp(0.0, (sh - 1) as f64);
        let (y0, fy) = (sy.floor() as usize, sy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..pw {
            let lx = (x as f64 + 0.5) / scale as f64;
            let i = y * pw + x;
            if fade <= 0.0 || lx < cut || lx > w - cut {
                o[i] = slint::Rgba8Pixel { r: 0, g: 0, b: 0, a: 0 };
                continue;
            }
            let sx = ((lx - ox) / c - 0.5).clamp(0.0, (sw - 1) as f64);
            let (x0, fx) = (sx.floor() as usize, sx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let mix = |a: u8, b: u8, t: f64| a as f64 + (b as f64 - a as f64) * t;
            let (p00, p01, p10, p11) = (px[y0 * sw + x0], px[y0 * sw + x1], px[y1 * sw + x0], px[y1 * sw + x1]);
            let ch = |g: fn(&slint::Rgba8Pixel) -> u8| mix(mix(g(&p00), g(&p01), fx) as u8, mix(g(&p10), g(&p11), fx) as u8, fy);
            let a = ch(|p| p.a) * fade;
            o[i] = slint::Rgba8Pixel { r: ch(|p| p.r).round() as u8, g: ch(|p| p.g).round() as u8, b: ch(|p| p.b).round() as u8, a: a.round().clamp(0.0, 255.0) as u8 };
        }
    }
    Some(slint::Image::from_rgba8(out))
}

/// The album art as a background: Material, a small copy (Slint scales it
/// up: a blur) for the card under a wash; Glass, the picture (at most 640 px)
/// to be the island, faded by island.slint over its live height
fn background_art(img: &slint::Image, mode: u8) -> Option<slint::Image> {
    let material = mode == 1;
    let src = img.to_rgba8()?;
    let (w, h) = (src.width() as usize, src.height() as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let px = src.as_slice();
    if material {
        let n = 24usize;
        let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(n as u32, n as u32);
        let o = out.make_mut_slice();
        for oy in 0..n {
            for ox in 0..n {
                let (x0, x1) = (ox * w / n, ((ox + 1) * w / n).max(ox * w / n + 1));
                let (y0, y1) = (oy * h / n, ((oy + 1) * h / n).max(oy * h / n + 1));
                let (mut r, mut g, mut b, mut c) = (0u32, 0u32, 0u32, 0u32);
                for y in y0..y1.min(h) {
                    for x in x0..x1.min(w) {
                        let p = px[y * w + x];
                        r += p.r as u32;
                        g += p.g as u32;
                        b += p.b as u32;
                        c += 1;
                    }
                }
                let c = c.max(1);
                o[oy * n + ox] = slint::Rgba8Pixel { r: (r / c) as u8, g: (g / c) as u8, b: (b / c) as u8, a: 255 };
            }
        }
        return Some(slint::Image::from_rgba8(out));
    }
    // Glass, "faded": the open island's part of it (centre-cropped to the open
    // music island, 392 × 186 since 29 Nov: a wide video thumbnail too,
    // as PreserveAspectCrop shows it), its edges fading to clear (edgefade.frag,
    // fade 0.28 / 0.22 / 0.28 / 0.6: left, top, right, bottom)
    if mode == 2 {
        let aspect = 392.0 / island::music_island_h(true, true) as f64;
        let (cw, ch) = if (w as f64 / h as f64) > aspect { ((h as f64 * aspect) as usize, h) } else { (w, (w as f64 / aspect) as usize) };
        let (cx, cy) = ((w - cw.min(w)) / 2, (h - ch.min(h)) / 2);
        let step = (cw / 368).max(1);
        let (ow, oh) = ((cw / step).max(1), (ch / step).max(1));
        let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(ow as u32, oh as u32);
        let o = out.make_mut_slice();
        let ss = |e: f64, x: f64| {
            let t = (x / e).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        for y in 0..oh {
            for x in 0..ow {
                let (u, v) = ((x as f64 + 0.5) / ow as f64, (y as f64 + 0.5) / oh as f64);
                let a = ss(0.28, u) * ss(0.22, v) * ss(0.28, 1.0 - u) * ss(0.6, 1.0 - v);
                let mut q = px[((cy + y * step).min(h - 1)) * w + (cx + x * step).min(w - 1)];
                q.a = (q.a as f64 * a).round() as u8;
                o[y * ow + x] = q;
            }
        }
        return Some(slint::Image::from_rgba8(out));
    }
    // (at most 640 px across, as the QML loads it)
    let step = (w.max(h) / 640).max(1);
    let (ow, oh) = (w / step, h / step);
    let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(ow as u32, oh as u32);
    let o = out.make_mut_slice();
    // (the fade is drawn over the island's live height: island.slint's bands)
    for y in 0..oh {
        for x in 0..ow {
            o[y * ow + x] = px[(y * step) * w + x * step];
        }
    }
    Some(slint::Image::from_rgba8(out))
}

/// The default output's (or input's) volume, through the sound server's own
/// protocol (core's audio: PulseAudio, or PipeWire's pipewire-pulse), as the
/// OSD and Control Center set it. wpctl (WirePlumber's) only before the
/// server has answered: plain PulseAudio, or PipeWire without WirePlumber,
/// has no wpctl. `unmute`: a level above 0 also unmutes it
fn set_level(st: &State, mic: bool, v: f64, unmute: bool) {
    use tessera_core::services::audio::{self, Cmd, Sound};
    let dev = st.shell.get::<Sound>().and_then(|s| if mic { s.source() } else { s.sink() }).cloned();
    match dev {
        Some(d) => {
            let v = v.clamp(0.0, 1.0);
            audio::send(if mic { Cmd::SourceVolume { index: d.index, channels: d.channels, volume: v } } else { Cmd::SinkVolume { index: d.index, channels: d.channels, volume: v } });
            if unmute && v > 0.0 && d.muted {
                audio::send(if mic { Cmd::SourceMute { index: d.index, muted: false } } else { Cmd::SinkMute { index: d.index, muted: false } });
            }
        }
        None if tessera_core::util::on_path("wpctl") => {
            let target = if mic { "@DEFAULT_AUDIO_SOURCE@" } else { "@DEFAULT_AUDIO_SINK@" };
            bridge::run(&["wpctl", "set-volume", "-l", "1.0", target, &format!("{v:.2}")]);
            if unmute && v > 0.0 {
                bridge::run(&["wpctl", "set-mute", target, "0"]);
            }
        }
        None => {}
    }
}

/// Mute or unmute the default output (or input): as set_level
fn toggle_muted(st: &State, mic: bool) {
    use tessera_core::services::audio::{self, Cmd, Sound};
    match st.shell.get::<Sound>().and_then(|s| if mic { s.source() } else { s.sink() }).cloned() {
        Some(d) => audio::send(if mic { Cmd::SourceMute { index: d.index, muted: !d.muted } } else { Cmd::SinkMute { index: d.index, muted: !d.muted } }),
        None if tessera_core::util::on_path("wpctl") => bridge::run(&["wpctl", "set-mute", if mic { "@DEFAULT_AUDIO_SOURCE@" } else { "@DEFAULT_AUDIO_SINK@" }, "toggle"]),
        None => {}
    }
}

/// The distro's logo icon name (os-release LOGO), "" without one
fn os_logo() -> String {
    let text = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    text.lines().find_map(|l| l.strip_prefix("LOGO=")).map(|v| v.trim_matches('"').to_string()).unwrap_or_default()
}

/// 1:05
fn mmss(secs: f64) -> String {
    let s = secs.max(0.0) as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn entry_struct(e: &items::Entry, tray_images: &HashMap<String, slint::Image>) -> ui::Entry {
    let mut out = ui::Entry {
        id: e.id.as_str().into(),
        icon: e.icon.into(),
        fill: e.fill,
        bold: e.bold,
        text: e.text.as_str().into(),
        tip: e.tip.as_str().into(),
        danger: e.tone == items::Tone::Danger,
        active: e.active,
        badge: e.badge,
        indicator: e.indicator.as_str().into(),
        unread: e.unread,
        // (the clock: its width with every digit a 0, as the island's time)
        text_shape: if e.id == "clock" { zeros(&e.text).into() } else { Default::default() },
        ..Default::default()
    };
    match &e.glyph {
        items::Glyph::Icon => {}
        items::Glyph::Battery { level, charging, plugged, low_power, show_percent } => {
            out.glyph = 1;
            out.level = *level;
            out.charging = *charging;
            out.plugged = *plugged;
            out.low_power = *low_power;
            out.show_percent = *show_percent;
        }
        items::Glyph::Wifi { on, connected, strength } => {
            out.glyph = 2;
            out.wifi_on = *on;
            out.wifi_lit = if !connected {
                ""
            } else if *strength > 0.66 {
                glyph("wifi-high")
            } else if *strength > 0.33 {
                glyph("wifi-medium")
            } else {
                glyph("wifi-low")
            }
            .into();
        }
        items::Glyph::Privacy([camera, mic, location, share]) => {
            out.glyph = 3;
            out.camera = *camera;
            out.mic = *mic;
            out.location = *location;
            out.share = *share;
        }
        items::Glyph::Tray(key) => {
            out.glyph = 4;
            out.image = tray_images.get(key).cloned().unwrap_or_default();
        }
    }
    out
}

impl Part for Menubar {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        // (audio, brightness: the volume and brightness the bar sets, set_level)
        for s in ["hypr", "status", "bluez", "mpris", "tray", "audio", "brightness"] {
            st.shell.want(s);
        }
        self.follow_wallpaper(st, true);
        self.tick(st);
    }

    fn output_added(&mut self, st: &mut State, output: &WlOutput, name: &str) {
        if self.bars.iter().any(|b| b.output == name) || !crate::surfaces::on_screen(&st.shell.cfg["menubar"]["screens"], name) {
            return;
        }
        let cfg = Self::cfg(st);
        let height = if cfg.island { ISLAND_H } else { TIP_H };
        let exclusive = if cfg.auto_hide { 0 } else { BAR_H as i32 };
        let layer = if cfg.auto_hide { Layer::Overlay } else { Layer::Top };
        let surface = st.prepare_surface(Self::spec(output, name, height, exclusive, layer));
        let ui = ui::Bar::new().expect("Bar");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.global::<ui::Symbols>().on_of(|g| crate::icons::symbol(&g).into());
        let out = name.to_string();
        let to = st.shell.sender(NAME);
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_menu(move |k, x| to(Box::new(M::Menu(o.clone(), k.to_string(), x))));
        }
        ui.on_name_done({
            let to = to.clone();
            move |t| to(Box::new(M::NameDone(Some(t.to_string()))))
        });
        ui.on_name_edit({
            let to = to.clone();
            move || to(Box::new(M::NameEdit))
        });
        ui.on_name_menu({
            let (to, o) = (to.clone(), out.clone());
            move |x, y| to(Box::new(M::NameMenu(o.clone(), x, y)))
        });
        ui.on_name_cancel({
            let to = to.clone();
            move || to(Box::new(M::NameDone(None)))
        });
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_clicked(move |id, b, x| to(Box::new(M::Clicked(o.clone(), id.to_string(), b == slint::platform::PointerEventButton::Right, x))));
        }
        {
            // (where each item with a menu sits: a menu opened by a shortcut,
            // with no click's x, goes under its item: anchors.rs)
            let o = out.clone();
            // (a pull down from the bar's right end brings Control Center, on
            // the clock and past it Notification Center: swipe.rs, 24 Dec)
            let clock = Rc::new(std::cell::Cell::new(None));
            let at = clock.clone();
            tessera_core::swipe::watch_bar(&surface, st.tx.clone(), move || at.get());
            // (and its whole highlight, 3 px down the bar, 24 high: what it
            // opens grows out of it)
            ui.on_item_placed(move |id, x, w, r| {
                if id == "clock" {
                    clock.set(Some(x));
                    anchors::remember(&o, tessera_core::swipe::CLOCK, x);
                }
                if let Some(panel) = opens(&id) {
                    anchors::remember_box(&o, panel, anchors::Item { x, y: 3.0, w, h: 24.0, r });
                }
            });
        }
        {
            let to = to.clone();
            ui.on_go(move |id| to(Box::new(M::Go(id))));
        }
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_space_menu(move |id, x| to(Box::new(M::SpaceMenu(o.clone(), id, x))));
        }
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_arrow(move |d| to(Box::new(M::Arrow(o.clone(), d))));
        }
        {
            let to = to.clone();
            ui.on_space_wheel(move |d| to(Box::new(M::SpaceWheel(d))));
        }
        {
            let to = to.clone();
            ui.on_scrolled(move |left, dy| to(Box::new(M::Scrolled(left, dy))));
        }
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_island_hover(move |on| to(Box::new(M::IslandHover(o.clone(), on))));
        }
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_island_pill(move || to(Box::new(M::IslandPill(o.clone()))));
        }
        {
            let to = to.clone();
            ui.on_island_cycle(move |dx, dy| to(Box::new(M::IslandCycle(dx, dy))));
        }
        {
            let to = to.clone();
            ui.on_island_control(move |k, i, all| to(Box::new(M::IslandControl(k.to_string(), i, all))));
        }
        {
            let to = to.clone();
            ui.on_island_act(move |u, w| to(Box::new(M::IslandAct(u, w.to_string()))));
        }
        {
            let to = to.clone();
            ui.on_island_dismiss(move |u| to(Box::new(M::IslandDismiss(u))));
        }
        {
            let to = to.clone();
            ui.on_island_level(move |v| to(Box::new(M::IslandLevel(v))));
        }
        {
            let to = to.clone();
            ui.on_island_pin(move || to(Box::new(M::IslandPin)));
        }
        {
            let to = to.clone();
            ui.on_island_hold(move |on| to(Box::new(M::IslandHold(on))));
        }
        {
            let to = to.clone();
            ui.on_empty_click(move || to(Box::new(M::EmptyClick)));
        }
        {
            let to = to.clone();
            ui.on_shelf_hot(move |on| to(Box::new(M::ShelfHot(on))));
        }
        {
            let to = to.clone();
            ui.on_focus_at(move |i| to(Box::new(M::IslandFocusAt(i))));
        }
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_island_more(move |w| to(Box::new(M::IslandMore(o.clone(), w.to_string()))));
        }
        // (Material's cookie for the focus card's badge)
        ui.set_cookie(crate::surfaces::shapes::outline("cookie9").into());
        {
            let t = to.clone();
            ui.on_recent_run(move |h| t(Box::new(M::RecentRun(h))));
            let t = to.clone();
            ui.on_recent_forget(move |h| t(Box::new(M::RecentForget(h))));
            let t = to.clone();
            ui.on_recent_clear(move || t(Box::new(M::RecentClear)));
            let t = to.clone();
            ui.on_recent_more(move || t(Box::new(M::RecentMore)));
            let t = to.clone();
            ui.on_music_seek(move |f| t(Box::new(M::Seek(f))));
            let t = to.clone();
            ui.on_music_volume(move |v| t(Box::new(M::Volume(v))));
            let t = to.clone();
            ui.on_music_mute(move || t(Box::new(M::Mute)));
            let t = to.clone();
            ui.on_open_player(move || t(Box::new(M::OpenPlayer)));
            let t = to.clone();
            ui.on_open_cast(move || t(Box::new(M::OpenCast)));
            let t = to.clone();
            ui.on_island_escape(move || t(Box::new(M::IslandEscape)));
            let t = to.clone();
            ui.on_asst_act(move |w, x| t(Box::new(M::AsstAct(w.to_string(), x.to_string()))));
            let t = to.clone();
            ui.on_asst_key(move |k| t(Box::new(M::AsstKey(k.to_string()))));
            let t = to.clone();
            ui.on_asst_pick(move |i| t(Box::new(M::AsstPick(i))));
            let t = to.clone();
            ui.on_asst_edited(move |w| t(Box::new(M::AsstDraft(w.to_string()))));
            let t = to.clone();
            ui.on_ask(move || t(Box::new(M::Ask)));
            let t = to.clone();
            ui.on_tour_act(move |w| t(Box::new(M::TourAct(w.to_string()))));
        }
        {
            let (to, o) = (to.clone(), out.clone());
            ui.on_res_popover(move |k, open, x, y| to(Box::new(M::ResPopover(o.clone(), k.to_string(), open, x, y))));
        }
        let (chips, entries) = (Rows::new(), Rows::new());
        ui.set_chips(chips.model());
        ui.set_entries(entries.model());
        ui.set_alerts(self.alert_rows.model());
        ui.set_act_rows(self.act_rows_model.model());
        ui.set_recent(self.recent_rows.model());
        ui.set_levels(self.levels.model());
        ui.set_mix_rows(self.mix.model());
        {
            let t = to.clone();
            ui.on_level_pick(move |id| t(Box::new(M::LevelPick(id.to_string()))));
            let t = to.clone();
            ui.on_level_set(move |id, v| t(Box::new(M::LevelSet(id.to_string(), v))));
            let t = to.clone();
            ui.on_level_mute(move |id| t(Box::new(M::LevelMute(id.to_string()))));
        }
        ui.set_dict_tile(self.dict_tile.model());
        ui.set_dict_bars(self.dict_bars.model());
        ui.set_dict_top(self.dict_top.model());
        ui.set_dict_bottom(self.dict_bottom.model());
        ui.set_asst_steps(self.asst_steps.model());
        ui.set_asst_rows(self.asst_rows.model());
        ui.set_asst_msgs(self.asst_msgs.model());
        ui.set_asst_wave(self.asst_wave_rows.model());
        ui.set_asst_pill_bars(self.asst_pill_rows.model());
        ui.show().expect("show bar");
        // (files dragged over the bar can be dropped on the shelf item)
        st.accept_drops(&surface, true);
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.bars.push(BarEntry {
            output: out,
            surface,
            ui,
            a11y,
            glass_sent: String::new(),
            region_sent: String::new(),
            layer,
            exclusive,
            height,
            hovered: false,
            hover_open: false,
            alerts_below: false,
            had_event: false,
            fs_open: false,
            start: 0,
            last_active: 0,
            seen: true,
            // (made while a full-screen app is up, it may be over it)
            raised: true,
            chips,
            entries,
            chips_key: String::new(),
            live_key: String::new(),
            alerts_key: String::new(),
            squeeze: 0,
            freed: [0.0; items::SQUEEZE_MAX as usize],
            squeeze_from: None,
            keys: false,
            typing: false,
            size: None,
            size_tick: Default::default(),
            art_key: String::new(),
            theme_dark: None,
        });
        self.refresh(st);
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if let Some(i) = self.bars.iter().position(|b| b.output == name) {
            // (Caffeine's inhibitor lives on a bar's surface: it goes with
            // it, and is made again on a bar that's still there)
            let moved = self.inhibitor_on == name && self.inhibitor.is_some();
            if moved {
                if let Some(x) = self.inhibitor.take() {
                    x.destroy();
                }
            }
            let b = self.bars.remove(i);
            st.drop_surface(&b.surface);
            anchors::seen(name, false);
            // (the pointer was on its island: nothing says it left, and the
            // next alerts would stay for good)
            if b.hovered && !self.levels_open {
                self.island.hold(false, ms_now());
                bridge::call(&["rustui", "act", "islandHold", "0"]);
                self.arm_sweep(st);
            }
            if moved {
                self.inhibitor = self.bars.first().and_then(|b| st.inhibit_idle(&b.surface));
                self.inhibitor_on = self.bars.first().map(|b| b.output.clone()).unwrap_or_default();
            }
        }
        if self.menu.as_ref().is_some_and(|m| m.output == name) {
            let m = self.menu.take().unwrap();
            st.drop_surface(&m.surface);
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        self.screens_changed(st);
        self.follow_wallpaper(st, true);
        self.tick(st); // (the clock's format, the menu icon, the background)
        if look {
            self.apply_theme(st);
            self.refresh(st);
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        self.apply_theme(st);
    }

    fn urgent_data(&self, what: TypeId) -> bool {
        // (an item's highlight is Panels' open panel: it fades as the panel
        // starts closing, as MenuBarItem's `active` binding does, not two
        // frames later, which ran it ~35 ms past the panel's close)
        what == TypeId::of::<ShellState>()
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        // The icon index arrived (or the theme changed): icons looked up before
        // it may be wrong or missing: look them up again
        if what == TypeId::of::<tessera_core::services::icons::Icons>() {
            self.app_icons.clear();
            self.logo.0.clear();
            for b in &mut self.bars {
                b.chips_key.clear();
                b.alerts_key.clear();
                b.live_key.clear();
            }
            self.refresh(st);
            return;
        }
        if what == TypeId::of::<IslandCall>() {
            let Some(c) = st.shell.get::<IslandCall>().cloned() else { return };
            let now = ms_now();
            match c.op.as_str() {
                "post" => {
                    self.island.post(c.event.clone(), c.ms as f64, c.uid, now);
                }
                "update" => self.island.update(c.uid, &c.event),
                "change" => self.island.change(c.uid, c.event.clone(), c.ms as f64, now),
                "remove" => self.island.remove_qml(c.uid),
                "dismiss" => self.island.dismiss(c.event["since"].as_f64().unwrap_or(0.0)),
                _ => {}
            }
            // a new alert closes the compact pill over a fullscreen app
            for b in &mut self.bars {
                if c.op == "post" {
                    b.fs_open = false;
                }
            }
            self.arm_sweep(st);
            self.refresh(st);
            return;
        }
        if what == TypeId::of::<LiveActivities>() {
            self.live = st.shell.get::<LiveActivities>().map(|l| l.0.iter().map(Activity::from_json).filter(|a| a.kind != "music").collect()).unwrap_or_default();
            self.update_activities(st);
            self.refresh(st);
            return;
        }
        if what == TypeId::of::<Players>() {
            // (the player agrees with what's shown: its word from now on)
            if let (Some((bus, want, _)), Some(p)) = (&self.play_shown, st.shell.get::<Players>().and_then(|p| p.chosen())) {
                if *bus != p.bus || p.playing == *want {
                    self.play_shown = None;
                }
            }
            let playing = st.shell.get::<Players>().and_then(|p| p.chosen()).is_some_and(|p| p.playing);
            if self.was_playing && !playing {
                // paused: music stays a minute (Island.musicLingers)
                self.linger_until = ms_now() + 60_000.0;
                let tx = st.tx.clone();
                self.linger.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(60_100), move || {
                    let _ = tx.send(crate::Msg::Part(NAME, Box::new(M::MusicLinger)));
                });
            }
            self.was_playing = playing;
            if let Some(p) = st.shell.get::<Players>().and_then(|p| p.chosen()) {
                if mpris::follow_playhead(&mut self.position, &mut self.head_seen, p, std::time::Instant::now()) && self.pos_timer.running() {
                    self.read_position(st);
                }
            }
            self.follow_art(st);
            self.update_activities(st);
        }
        if what == TypeId::of::<ShellState>() {
            // A QML popover opened or closed over the bar (Esc, a click
            // elsewhere): the pointer may have left an item without the bar
            // hearing it go (the popover's catcher took it, and Hyprland
            // says the bar has it again when the catcher goes even though
            // nothing moved), so every bar lets go of its hover and press,
            // as the QML bar does; the next motion over an item lights it
            // again. (Only a bar the pointer was off had let go: the item
            // that opened the popover stayed lit after Esc.)
            let open = st.shell.get::<ShellState>().map(|s| s.str("open").to_string()).unwrap_or_default();
            // Standalone: the shell's own System and Window menus (Panels'
            // systemMenu / windowMenu: a shortcut, `ipc panels open`) are this
            // bar's, as no QML Menus.qml draws them; beside the QML it does
            if tessera_core::host::standalone() && open != self.shell_open {
                let ss = Self::shell_state(st);
                let kind = match open.as_str() {
                    "systemMenu" => Some(MenuKind::System),
                    "windowMenu" => Some(MenuKind::Window),
                    _ => None,
                };
                match kind {
                    Some(k) => {
                        let screen = ss.str("screen").to_string();
                        let output = if screen.is_empty() { self.bars.first().map(|b| b.output.clone()).unwrap_or_default() } else { screen };
                        let x = ss.num("panels.anchorX") as f32;
                        if !self.menu.as_ref().is_some_and(|m| m.open && m.kind == k && m.output == output) {
                            self.open_menu(st, output, k, x);
                        }
                    }
                    None => {
                        // (Panels closed it, or opened something else: closed here
                        // without telling Panels back)
                        if matches!(self.shell_open.as_str(), "systemMenu" | "windowMenu") {
                            if let Some(m) = self.menu.as_mut().filter(|m| m.open && matches!(m.kind, MenuKind::System | MenuKind::Window)) {
                                m.go_back();
                                self.menu_never_shown(st);
                                self.refresh(st);
                            }
                        }
                    }
                }
            }
            if open != self.shell_open {
                let closed = !self.shell_open.is_empty();
                self.shell_open = open;
                let on = st.pointer_surface();
                for b in &self.bars {
                    if closed || !on.as_ref().is_some_and(|p| Rc::ptr_eq(p, &b.surface)) {
                        b.surface.window().dispatch_event(slint::platform::WindowEvent::PointerExited);
                    }
                }
            }
            // (a recording's time counts each second)
            self.tick(st);
            self.live_menu_rows(st);
            return;
        }
        if what == TypeId::of::<Snapshot>() || what == TypeId::of::<ShellState>() {
            self.live_menu_rows(st);
        }
        if what == TypeId::of::<Snapshot>() {
            let key = Self::snap_key(st);
            if key == self.snap_key {
                return;
            }
            self.snap_key = key;
        }
        if [TypeId::of::<Snapshot>(), TypeId::of::<Battery>(), TypeId::of::<Wifi>(), TypeId::of::<Bluetooth>(), TypeId::of::<Players>(), TypeId::of::<Tray>(), TypeId::of::<WallTop>()].contains(&what) {
            self.refresh(st);
            return;
        }
        // (the sound server's newest reading: the music card's Apps row and
        // the HUD's list follow it; only when what they show changed)
        if what == TypeId::of::<tessera_core::services::audio::Sound>() {
            let key = self.mix_source_key(st);
            if key != self.mix_key || (self.levels_open && self.levels_page == "apps") {
                self.mix_key = key;
                self.refresh(st);
            }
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
        // `qs ipc call island next|previous` (the host tells it): the focus moves
        let msg = match msg.downcast::<serde_json::Value>() {
            Ok(v) => {
                // dictation's microphone level (host dictation.rs: 20 a second while listening)
                if let Some(d) = v.get("dictation") {
                    let level = d["level"].as_f64().unwrap_or(0.0) as f32;
                    self.dict_level(st, level);
                    // (voice commands listen with dictation's meter: the assistant's light follows it too,
                    // and the centre's orb, mic and waveform while it listens there)
                    if self.asst_stage == "listening" {
                        let _ = st.tx.send(crate::Msg::Part("spotlight", Box::new(serde_json::json!({"assistantLevel": level}))));
                    }
                    self.asst_level(st, level);
                    return;
                }
                // voice commands' microphone level (host voice.rs, 20 a second while
                // it listens): the voice card's wave, the assistant's light and wave
                if let Some(l) = v.get("voiceLevel").and_then(|l| l.as_f64()) {
                    self.dict_level(st, l as f32);
                    self.asst_level(st, l as f32);
                    return;
                }
                // (the words so far: the voice card reads them from the state; chat-ui may use this)
                if v.get("voicePartial").is_some() {
                    return;
                }
                // the assistant listening: your voice's level, for its light (host assistant.level)
                if let Some(l) = v.get("assistantLevel").and_then(|l| l.as_f64()) {
                    let _ = st.tx.send(crate::Msg::Part("spotlight", Box::new(serde_json::json!({"assistantLevel": l}))));
                    self.asst_level(st, l as f32);
                    return;
                }
                // Super+Space (option G, spotlight lib.rs): held, the light's window
                // made ahead from the field's centre; held to its end, the ripple
                // round the screen (or to the island); let go early, it goes
                if let Some(r) = v.get("assistantRipple") {
                    let screen = r["screen"].as_str().unwrap_or("").to_string();
                    let origin = (r["x"].as_f64().unwrap_or(960.0) as f32, r["y"].as_f64().unwrap_or(250.0) as f32);
                    let ms = r["ms"].as_u64().unwrap_or(tessera_core::edgefx::assist::RIPPLE_MS);
                    let still = r["still"].as_bool().unwrap_or(false);
                    match r["stage"].as_str().unwrap_or("go") {
                        "ready" => self.asst_light.prepare(st, &screen, origin, still),
                        "cancel" => self.asst_light.cancel(st),
                        _ => {
                            let t = st.shell.sender(NAME);
                            self.asst_light.go(st, &screen, origin, ms, still, move || t(Box::new(M::AsstLightEnd)));
                            // (island only: its outline lights as the ripple reaches it, holds, fades)
                            if assistant::reach(&st.shell.cfg) == tessera_core::edgefx::hold::Reach::Island {
                                self.asst_glow_timers.clear();
                                // (lit as it lands; off once its hold and fade are over: the island's own 600 ms fade)
                                let gone = ms + ((tessera_core::edgefx::hold::LAND_HOLD_S + tessera_core::edgefx::hold::LAND_FADE_S) * 1000.0) as u64 + 50;
                                for at in [ms, gone] {
                                    let to = st.shell.sender(NAME);
                                    let tm = slint::Timer::default();
                                    tm.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(at), move || to(Box::new(M::AsstGlow)));
                                    self.asst_glow_timers.push(tm);
                                }
                            }
                        }
                    }
                    return;
                }
                // the answer read aloud: its output level (host tts.rs, 20 a second
                // while it plays), for the same waveform and light as your voice's
                if let Some(l) = v.get("ttsLevel").and_then(|l| l.as_f64()) {
                    let _ = st.tx.send(crate::Msg::Part("spotlight", Box::new(serde_json::json!({"assistantLevel": l}))));
                    self.asst_level(st, l as f32);
                    return;
                }
                if v["barClick"].as_bool() == Some(true) {
                    let o = v["screen"].as_str().unwrap_or("").to_string();
                    self.bar_click(&o, v["x"].as_f64().unwrap_or(0.0) as f32, v["y"].as_f64().unwrap_or(0.0) as f32);
                    return;
                }
                let d = match v["island"].as_str() {
                    Some("next") => -NOTCH_PX,
                    Some("previous") => NOTCH_PX,
                    _ => 0.0,
                };
                if d != 0.0 && self.island.scroll(0.0, d, ms_now()) != 0 {
                    self.refresh(st);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<TrayMenu>() {
            Ok(t) => {
                // a tray item's menu (or one of its submenus) came back
                let material = st.shell.look.material;
                if let Some(m) = self.menu.as_mut().filter(|m| m.open && matches!(&m.kind, MenuKind::Tray(k, _) if *k == t.key)) {
                    // (in a submenu: "‹ <the level above>" first)
                    let back_to = (!m.trail.is_empty()).then(|| if m.trail.len() >= 2 { m.trail[m.trail.len() - 2].1.clone() } else { String::new() });
                    let rows = menus::tray_answer(&t.root, back_to.as_deref(), t.failed);
                    m.ui.set_can_back(back_to.is_some());
                    m.waiting = false;
                    if back_to.is_none() && !t.failed {
                        self.tray_rows.insert(t.key.clone(), rows.clone());
                    }
                    if t.live {
                        // (the app changed it while open: in place, the highlight kept)
                        if m.rows != rows {
                            let current = m.ui.get_current();
                            Self::show_rows(m, rows, material);
                            m.ui.set_current(current);
                        }
                    } else if let Some(from) = m.drill.take() {
                        // (a submenu: its rows rise out of its row, the panel stays put)
                        Self::show_rows(m, rows, material);
                        m.restage(from);
                    } else if m.rows != rows {
                        Self::show_rows(m, rows, material);
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        self.handle(st, *m);
    }

    /// Files dragged over a bar: the shelf item under them takes them
    /// (MenuBar.qml's DropArea: not our own drags; dropped there, they go on
    /// the shelf and it shows; anywhere else on the bar, refused)
    fn drag(&mut self, st: &mut State, surface: &Rc<Surface>, ev: &tessera_core::dnd::Drag) {
        use tessera_core::dnd::Drag;
        let Some(b) = self.bars.iter().find(|b| Rc::ptr_eq(&b.surface, surface)) else { return };
        let output = b.output.clone();
        match ev {
            Drag::Enter { x, ours, mimes, .. } => {
                if *ours || !mimes.iter().any(|m| m == "text/uri-list" || m.starts_with("text/plain")) {
                    st.refuse_drop();
                    return;
                }
                self.drag = Some((output, false));
                b.ui.set_drag_x(*x);
                b.ui.set_drag_over(true);
            }
            Drag::Motion { x, .. } => b.ui.set_drag_x(*x),
            Drag::Leave => {
                b.ui.set_drag_over(false);
                self.drag = None;
            }
            Drag::Drop { uris, text, .. } => {
                b.ui.set_drag_over(false);
                let hot = self.drag.take().is_some_and(|d| d.1);
                if hot && (!uris.is_empty() || !text.is_empty()) {
                    tessera_core::shell::ask("shelf", serde_json::json!(["drop", uris, text]));
                    tessera_core::shell::ask("shelf", serde_json::json!(["show", "menubar", output]));
                } else {
                    st.refuse_drop();
                }
            }
        }
    }

    fn keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        // Clicking another window takes the keyboard: the menu closes, as on macOS
        if self.menu.as_ref().is_some_and(|m| m.open && Rc::ptr_eq(&m.surface, s)) {
            self.close_menu(st);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        let name = s.output.clone();
        self.output_removed(st, &name);
    }

    /// The pointer (auto-hide), the input region, the glass shapes for the
    /// plugin (the strip, the island, the tip, the menu), then accessibility
    fn after_frame(&mut self, st: &mut State) {
        // (an open menu closes on a press on another screen too: outside.rs)
        match self.menu.as_ref().filter(|m| m.open) {
            Some(m) => tessera_core::outside::open(&st.tx, NAME, &m.output),
            None => tessera_core::outside::close(&st.tx, NAME),
        }
        self.after_frame_drawn(st);
        // (the island's next size, after this frame's glass shapes went out:
        // set before them, the glass took the size a frame ahead of the
        // island it's under, and the island flickered as it closed)
        self.island_size(st);
        self.island_art();
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        let mut v: Vec<&mut crate::a11y::A11y> = self.bars.iter_mut().filter_map(|b| b.a11y.as_mut()).collect();
        if let Some(m) = self.menu.as_mut().and_then(|m| m.a11y.as_mut()) {
            v.push(m);
        }
        v
    }

    fn stats(&self) {
        for b in &self.bars {
            eprintln!("tessera-ui: stats {}", b.surface.stats.borrow_mut().report(&format!("bar:{}", b.output)));
        }
        if let Some(m) = &self.menu {
            eprintln!("tessera-ui: stats {}", m.surface.stats.borrow_mut().report("menu"));
        }
    }

    /// On the way out: no glass left behind
    fn quit(&mut self, _: &mut State) {
        if let Some((_, mut c)) = self.meter.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        for b in &self.bars {
            Glass::clear_now(&b.output, BAR_NS);
        }
        if let Some(m) = &self.menu {
            Glass::clear_now(&m.output, MENU_NS);
        }
    }
}

#[cfg(test)]
mod art_tests {
    use super::island_art_picture;

    #[test]
    fn the_island_art_is_one_picture_cut_and_faded() {
        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(64, 64);
        for p in buf.make_mut_slice() {
            *p = slint::Rgba8Pixel { r: 200, g: 100, b: 50, a: 255 };
        }
        let art = slint::Image::from_rgba8(buf);
        let pic = island_art_picture(&art, 392.0, 263.0, 36.0, 2.0).unwrap();
        let px = pic.to_rgba8().unwrap();
        let (w, h) = (px.width() as usize, px.height() as usize);
        assert_eq!((w, h), (784, 526));
        let at = |x: usize, y: usize| px.as_slice()[y * w + x];
        // (the top middle: the art, opaque; a corner: cut by the squircle)
        assert_eq!(at(w / 2, 4).a, 255);
        assert_eq!(at(w / 2, 4).r, 200);
        assert_eq!(at(0, 0).a, 0);
        assert_eq!(at(w - 1, 0).a, 0);
        // (29 Nov, the cover seen: whole to 60 %, then half fading under the
        // rows, which the scrim darkens; no longer clear at the foot)
        assert_eq!(at(w / 2, h / 2).a, 255);
        assert!(at(w / 2, h * 8 / 10).a < 255 && at(w / 2, h * 8 / 10).a > 128);
        let foot = at(w / 2, h - 1).a;
        assert!((130..=150).contains(&foot), "{foot}");
    }
}

/// A microphone meter whose parec ended may start it again: not more than
/// every 2 s (a source that's gone ends each new one at once)
fn meter_may_restart(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_none_or(|t| now.duration_since(t) >= std::time::Duration::from_secs(2))
}

#[cfg(test)]
mod meter_tests {
    use super::meter_may_restart;

    #[test]
    fn an_ended_mic_meter_restarts_but_not_in_a_loop() {
        let now = std::time::Instant::now();
        assert!(meter_may_restart(None, now));
        assert!(!meter_may_restart(Some(now), now + std::time::Duration::from_millis(500)));
        assert!(meter_may_restart(Some(now), now + std::time::Duration::from_secs(2)));
    }
}

#[cfg(test)]
mod item_panel_tests {
    use super::{item_panel, opens};

    #[test]
    fn the_items_that_open_menus_under_them() {
        assert_eq!(item_panel("sound"), Some("soundMenu"));
        assert_eq!(item_panel("wifi"), Some("wifiMenu"));
        assert_eq!(item_panel("nowPlaying"), Some("nowPlaying"));
        assert_eq!(item_panel("clock"), None);
        // (and what else remembers its place, to grow out of)
        assert_eq!(opens("clock"), Some("notificationCenter"));
        assert_eq!(opens("window"), Some("windowMenu"));
        assert_eq!(opens("battery"), Some("batteryMenu"));
        assert_eq!(opens("tray:a"), Some("tray:a"));
        assert_eq!(opens("shelf"), None);
    }
}

#[cfg(test)]
mod alerts_key_tests {
    use super::alerts_key;

    #[test]
    fn a_picture_that_comes_in_makes_the_alerts_again() {
        // (the earbuds' connect alert showed its glyph for good: its picture
        // was decoded after the row was made, and the key hadn't changed)
        let alerts = vec!["bt:demo"];
        assert_eq!(alerts_key(true, &alerts, 0), alerts_key(true, &alerts, 0));
        assert_ne!(alerts_key(true, &alerts, 0), alerts_key(true, &alerts, 1));
        assert_ne!(alerts_key(true, &alerts, 0), alerts_key(false, &alerts, 0));
    }
}
