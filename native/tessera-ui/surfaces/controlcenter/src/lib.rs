//! Control Center (rust.surfaces: controlcenter), opened as the QML one is
//! through Panels ("controlCenter": its shortcut, the menu bar, IPC). Glass:
//! the module grid (ControlCenterGlass.qml, ModuleView.qml): 1×1 round
//! buttons, 2×1 pills, 2×2 cards, the capsule sliders, Now Playing, readings,
//! each its own glass chip unless the panel has a background; detail pages
//! that grow out of their control, over the grid; the footer (you, the battery, Settings,
//! Power, Edit controls) and Edit controls with the gallery beside the grid.
//! Material: Quick Settings (QuickSettings.qml, QSTile.qml): the same layout
//! in Android 16's tiles, the tall sliders, the media card, the press bounce
//! (the pressed tile widens, its row-mates give), the tiles rising in one
//! after another as it opens, and pages sliding in inside the panel.
//!
//! What it shows: the layout from config.json (`controlCenter.layout`, defs.rs);
//! the sliders, the Microphone module and the Sound and Microphone pages from
//! the sound server (services::audio) and the backlight (services::brightness);
//! the battery and Wi-Fi's state from services::status, Bluetooth's from
//! services::bluez, Now Playing from services::mpris (as the menu bar). Everything else is
//! still the shell's own state (Focus, Sharing, Night Light, Caffeine,
//! Bluetooth and the Wi-Fi networks, the player…): its RustBridge.qml sends
//! it on stdin while this is open and does what a click asks (bridge.rs).
//! The open page and Edit controls stay in step with Panels.ccPage and
//! Panels.ccEditing both ways, so the menu bar's Focus or Caffeine items still
//! open their pages here.
//!
//! Not like the QML yet: the controls a page dims don't blur (Slint has no
//! blur: they fade further instead); Material draws Material Symbols
//! outlined (Slint can't set the font's FILL axis) and your picture in a
//! circle, not a cookie; the media card shows one player (no carousel), a
//! flat position line (not the wavy one) and only local album art; an app's
//! volume row has no output chooser and a generic icon, and outputs show
//! icons, not their devices' pictures; CPU & Memory's page lists readings,
//! not graphs; Wi-Fi's enterprise sign-in form and the share-network QR card
//! open Settings → Network instead, and its rows don't hold still under the
//! pointer between rescans; Glass's panel doesn't give when pressed and
//! dragged (ElasticGrab) and its motion setting (snappy, expressive) isn't
//! followed; a click on the menu bar strip while it's open reaches the bar
//! (the strip is left out of its input), not "the item under it".

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);
tessera_core::swipe_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod bridge;
pub mod defs;
pub mod icons;
pub mod known;
pub mod live;

use tessera_core::services::appmix;
use tessera_core::services::audio::{self, Cmd, Sound};
use tessera_core::services::bluez::Bluetooth;
use tessera_core::services::brightness::{self, Backlight};
use tessera_core::services::mpris::{self, Players};
use tessera_core::services::hypr::Glass;
use tessera_core::services::status::{Battery, Charge, Wifi};
use tessera_core::shell::{self, Command, Part};
use tessera_core::rows::Rows;
use tessera_core::swipe::{self, Pull, SwipeGlobal};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use bridge::{Block, BlockKind, MenuItem, Page, Said};
use defs::{Entry, Kind, Placed};
use serde_json::{json, Value};
use slint::platform::Key;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const NAME: &str = "controlcenter";
pub const NS: &str = "tessera:controlcenter";
/// Glass: 320 wide, four columns 10 apart; Material: 368, 8 apart, rows 72
const GLASS_W: f32 = 320.0;
const GLASS_GAP: f32 = 10.0;
const M3_W: f32 = 368.0;
const M3_GAP: f32 = 8.0;
const M3_ROW: f32 = 72.0;
const PAD: f32 = 16.0;

enum M {
    Act(i32),
    OpenPage(i32, f32),
    Secondary(i32, f32, f32),
    Remove(i32),
    Resize(i32),
    Drop(i32, f32, f32),
    Slide(i32, f32),
    Press(i32, bool),
    Media(String),
    Add(String),
    Reset,
    ToggleEditing,
    Settings,
    Power,
    Back,
    PageSwitch,
    PageRefresh,
    Block(i32, String, String),
    BlockMenu(i32, f32, f32),
    BlockSlide(i32, f32),
    MenuPick(i32),
    MenuClose,
    Dismissed,
    Key(String, bool),
    Closed,
    /// the album art for this address, read on a thread
    Art(String, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>),
    /// ~/.face (or the account's picture), decoded on a thread
    Avatar(String, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>),
}

/// Whose choices the open menu shows
#[derive(Clone, Debug, PartialEq)]
enum MenuOf {
    Module(String),
    Block(String, String),
}

/// The keyboard's stop once the modules are `now` (they were `before`): it
/// stays on the module it was on, or on the stop after them (the footer)
fn keep_kbd(kbd: i32, before: &[String], now: &[String], extras: i32) -> i32 {
    let (b, n) = (before.len() as i32, now.len() as i32);
    if kbd < 0 || before.is_empty() || now.is_empty() {
        kbd
    } else if kbd >= b {
        n + (kbd - b).min(extras - 1)
    } else {
        now.iter().position(|id| *id == before[kbd as usize]).map_or(kbd.min(n - 1), |k| k as i32)
    }
}

// ── Geometry ─────────────────────────────────────────────────────────────

/// A packed module's place in the grid (x, y, w, h)
pub fn place(p: &Placed, material: bool) -> (f32, f32, f32, f32) {
    let (gap, unit, row) = cell(material);
    let (c, r, w, h) = (p.col as f32, p.row as f32, p.w as f32, p.h as f32);
    (c * (unit + gap), r * (row + gap), w * unit + (w - 1.0) * gap, h * row + (h - 1.0) * gap)
}

/// (gap, column width, row height)
pub fn cell(material: bool) -> (f32, f32, f32) {
    if material {
        (M3_GAP, (M3_W - 3.0 * M3_GAP) / 4.0, M3_ROW)
    } else {
        let u = (GLASS_W - 3.0 * GLASS_GAP) / 4.0;
        (GLASS_GAP, u, u)
    }
}

pub fn grid_height(rows: u8, material: bool) -> f32 {
    let (gap, _, row) = cell(material);
    if rows == 0 {
        0.0
    } else {
        rows as f32 * row + (rows as f32 - 1.0) * gap
    }
}

/// A control's glass behind a page or a menu (`t` 1: right behind it): its
/// lens and bright rim go soft with the picture on it. A sharp rim round a
/// blurred icon looked like a mistake
fn set_back(mut s: theme::GlassShape, t: f32) -> theme::GlassShape {
    let t = t.clamp(0.0, 1.0);
    // (refraction, depth, chroma; the rim; the gloss: theme::glass_shape)
    for (i, by) in [(6, 0.7), (7, 0.7), (10, 1.0), (11, 0.7), (18, 0.7)] {
        s[i] *= 1.0 - by * t;
    }
    s
}

/// How much of a chip's glass shows at `y` (h tall) in the grid's view
/// (`view` tall): whole inside, fading over 16 px as it goes under an edge
pub fn grid_fade(y: f32, h: f32, view: f32) -> f32 {
    let cut = (-y).max(y + h - view).max(0.0);
    (1.0 - cut / 16.0).clamp(0.0, 1.0)
}

/// Glass's chip radius for a module (ModuleView's shapeRadius)
pub fn chip_radius(kind: Kind, cols: u8, rows: u8, w: f32, h: f32) -> f32 {
    let round = cols == 1 && rows == 1 && matches!(kind, Kind::Toggle | Kind::Action);
    let pill = rows == 1 && cols == 2 && matches!(kind, Kind::Toggle | Kind::Action | Kind::Info);
    let unit = (GLASS_W - 3.0 * GLASS_GAP) / 4.0;
    if round || pill || kind == Kind::Slider {
        w.min(h) / 2.0
    } else {
        (unit / 2.0).min(w.min(h) / 2.0)
    }
}

/// Audio.icon's name: muted or silent, then by thirds
pub fn volume_icon(v: f64, muted: bool) -> &'static str {
    if muted || v == 0.0 {
        "speaker-x"
    } else if v < 0.34 {
        "speaker-none"
    } else if v < 0.67 {
        "speaker-low"
    } else {
        "speaker-high"
    }
}

/// Glass's on-white glyph (Theme.accentOnGlyph: the accent when it reads at
/// 3:1 on white, else near-black) and its accent text on the panel
/// (Theme.accentInk: 4.5:1, else near-black / near-white)
pub fn accent_on_white(accent: slint::Color) -> slint::Color {
    if theme::contrast_ratio(accent, slint::Color::from_rgb_u8(255, 255, 255)) >= 3.0 {
        accent
    } else {
        slint::Color::from_rgb_u8(0x1c, 0x1c, 0x1e)
    }
}

pub fn accent_ink(accent: slint::Color, dark: bool) -> slint::Color {
    let bg = if dark { slint::Color::from_rgb_u8(0x1e, 0x1e, 0x21) } else { slint::Color::from_rgb_u8(0xf5, 0xf5, 0xf7) };
    if theme::contrast_ratio(accent, bg) >= 4.5 {
        accent
    } else if dark {
        // (the ramp's nearest lighter shade that reads, approximately)
        let mut c = accent;
        for _ in 0..10 {
            c = c.mix(&slint::Color::from_rgb_u8(255, 255, 255), 0.85);
            if theme::contrast_ratio(c, bg) >= 4.5 {
                return c;
            }
        }
        slint::Color::from_rgb_u8(0xed, 0xed, 0xef)
    } else {
        slint::Color::from_rgb_u8(0x1c, 0x1c, 0x1e)
    }
}

/// The keys it takes (the rest go nowhere)
pub fn handles(text: &str) -> bool {
    let k = |key: Key| text == SharedString::from(key).as_str();
    k(Key::Escape) || k(Key::Tab) || k(Key::Backtab) || k(Key::Return) || k(Key::UpArrow) || k(Key::DownArrow) || k(Key::LeftArrow) || k(Key::RightArrow) || k(Key::Delete) || k(Key::Backspace) || k(Key::PageUp) || k(Key::PageDown) || k(Key::Home) || k(Key::End) || text == " " || k(Key::Menu) || k(Key::F10)
}

// ── The part ─────────────────────────────────────────────────────────────

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::ControlCenter,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    region: (u32, u32),
    /// Glass: where each tile is drawn, in the grid, and its own scale
    /// (x, y, w, h, scale; ui's CcAt): its chip of glass follows
    tiles: Rc<RefCell<Vec<Option<[f32; 5]>>>>,
    /// the menu's items, changed in place (rows.rs)
    menu: Rows<ui::CcMenuItem>,
}

pub struct ControlCenter {
    win: Option<Win>,
    open: bool,
    said: Said,
    /// what this computer could use at the last sure answer (known.rs)
    known: known::Known,
    /// the layout setting the tiles are placed for: while it's the same and
    /// the panel is open, they keep their places (defs::hold)
    placed_for: Vec<String>,
    /// the page open ("" none) and the module that opened it
    page: String,
    from: String,
    /// Glass: the box of the control the page grew out of (x, y, w, h, corners)
    page_from: [f32; 5],
    /// the open page's content from the shell (pages not drawn here)
    shell_page: Page,
    /// what's drawn now (the shell's, or Sound's / Microphone's from here)
    shown_page: Page,
    editing: bool,
    /// a finger is pulling it down or pushing it up (swipe.rs)
    pull: Option<swipe::Held>,
    /// the pull counts as let go when nothing is heard of it (swipe::LOST)
    pull_lost: slint::Timer,
    saved: Vec<String>,
    layout: Vec<Entry>,
    packed: Vec<Placed>,
    model: Rc<VecModel<ui::CcMod>>,
    menu: Option<(MenuOf, Vec<MenuItem>)>,
    kbd: i32,
    /// the page's block the keyboard is on (-1: none, SWITCH_STOP: the
    /// header's switch), and in a row of buttons which one
    pkbd: i32,
    pkbd_sub: i32,
    /// the album art shown, by its address
    art_url: String,
    art: Option<slint::Image>,
    hushed: Option<Instant>,
    /// the open page's rows and the gallery's, changed in place (live.rs)
    blocks: Rows<ui::CcBlock>,
    gallery: Rows<ui::CcGal>,
    /// levels just set with a slider or a key, shown at once (live.rs)
    held: live::Held,
    /// the pointer over the open page's list (told to the host: lists hold still)
    page_hover: bool,
    /// the pointer menu's row the keyboard is on (-1: none)
    menu_kbd: i32,
    /// Sound: the app whose outputs are listed under it ("" none)
    mix_pick: String,
    /// the tour's Control Center task: each module's pulses so far (a
    /// change in it pulses it once)
    cheers: std::collections::HashMap<String, i32>,
}

impl Default for ControlCenter {
    fn default() -> Self {
        Self {
            win: None,
            open: false,
            said: Said::default(),
            known: known::Known::load(),
            placed_for: Vec::new(),
            page: String::new(),
            from: String::new(),
            page_from: [0.0; 5],
            shell_page: Page::default(),
            shown_page: Page::default(),
            editing: false,
            pull: None,
            pull_lost: slint::Timer::default(),
            saved: Vec::new(),
            layout: Vec::new(),
            packed: Vec::new(),
            model: Rc::new(VecModel::default()),
            menu: None,
            kbd: -1,
            pkbd: -1,
            pkbd_sub: 0,
            art_url: String::new(),
            art: None,
            hushed: None,
            blocks: Rows::new(),
            gallery: Rows::new(),
            held: live::Held::default(),
            page_hover: false,
            cheers: Default::default(),
            menu_kbd: -1,
            mix_pick: String::new(),
        }
    }
}

fn ic(name: &str, material: bool) -> ui::CcIc {
    let (t, s) = icons::glyph(name, material);
    ui::CcIc { t: t.into(), s }
}

fn glyphs(material: bool) -> ui::CcGlyphs {
    let i = |n: &str| ic(n, material);
    ui::CcGlyphs {
        back: i("caret-left"),
        refresh: i("arrow-clockwise"),
        plus: i("plus"),
        plus_circle: i("plus-circle"),
        gear: i("gear-six"),
        power: i("power"),
        pencil: i("pencil-simple"),
        prev: i("skip-back"),
        next: i("skip-forward"),
        play: i("play"),
        pause: i("pause"),
        notes: i("music-notes"),
        user: i("user"),
        more: i("sliders-horizontal"),
        check: i("check"),
        cast: i("screencast"),
        caret_right: i("caret-right"),
        caret_down: i("caret-down"),
        spinner: ic("circle-notch", false),
        battery: i("battery-high"),
        battery_charging: i("battery-charging"),
        battery_low: i("battery-low"),
        speaker_x: i("speaker-x"),
        bolt: ic("lightning", false),
        eye: i("eye"),
        eye_slash: i("eye-slash"),
    }
}

/// The battery tile's icon: the bolt only while charging, the plug while
/// plugged in and not (full, or held at a charge limit; #437)
pub fn battery_icon(c: Charge, percent: f64) -> &'static str {
    match c {
        Charge::Charging => "battery-charging",
        Charge::Full | Charge::Held => "plug",
        Charge::OnBattery if percent < 20.0 => "battery-low",
        Charge::OnBattery => "battery-high",
    }
}

/// A picture file as an image (the device drawings, ~/.face, album art), or None
/// (decoded once per path: live::cached)
pub fn picture(path: &str) -> Option<slint::Image> {
    if path.is_empty() {
        return None;
    }
    // (one on a drive that isn't this machine's: its copy, once it's here)
    let file = tessera_core::away::file(std::path::Path::new(path))?;
    let path = file.to_string_lossy();
    let path: &str = &path;
    // (by path and change time: a file written again, a new QR code, is read again)
    let when = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
    live::cached(&format!("{path}@{when}"), || picture_px(path).map(slint::Image::from_rgba8))
}

/// The account picture's cache key: its path and change time, so a new
/// picture written over the same ~/.face shows at the next opening ("" none)
fn avatar_key(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let when = tessera_core::away::stat(std::path::Path::new(path)).and_then(|s| s.modified).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
    format!("{path}@{when}")
}

fn picture_px(path: &str) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    if path.is_empty() || path.contains("://") {
        return None;
    }
    // (the device drawings, shell/assets/devices, are SVG)
    if path.ends_with(".svg") {
        use resvg::{tiny_skia, usvg};
        let tree = usvg::Tree::from_data(&std::fs::read(path).ok()?, &usvg::Options::default()).ok()?;
        let size = 96u32;
        let (w, h) = (tree.size().width(), tree.size().height());
        let k = size as f32 / w.max(h).max(1.0);
        let mut pix = tiny_skia::Pixmap::new(size, size)?;
        resvg::render(&tree, tiny_skia::Transform::from_scale(k, k).post_translate((size as f32 - w * k) / 2.0, (size as f32 - h * k) / 2.0), &mut pix.as_mut());
        let raw: Vec<u8> = pix.pixels().iter().flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        }).collect();
        return Some(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&raw, size, size));
    }
    // (~/.face has no extension: the format from its bytes)
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?.thumbnail(192, 192).to_rgba8();
    let (w, h) = img.dimensions();
    Some(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(img.as_raw(), w, h))
}

impl ControlCenter {
    fn material(st: &State) -> bool {
        st.shell.look.material
    }

    fn usable(&self, id: &str, st: &State) -> bool {
        // (just after a start: as it was last known)
        if let Some(u) = self.known.until_sure(&self.said, id) {
            return u;
        }
        match id {
            // (the shell knows external displays too; until it says: the backlight)
            // (no backlight: only when there's an external display to set,
            // else the slider did nothing; audit #28)
            "display" => {
                let backlight = st.shell.get::<Backlight>().is_some_and(|b| b.present);
                backlight || (!external_displays(st).is_empty() && self.said.modules.get(id).is_none_or(|m| m.usable))
            }
            "micLevel" => st.shell.get::<Sound>().map_or_else(|| self.said.usable(id), |s| !s.sources.is_empty()),
            // (no output at all: the slider had nothing to set; 29 Dec)
            "sound" => self.said.usable(id) && st.shell.get::<Sound>().is_none_or(|s| !s.up || !s.sinks.is_empty()),
            _ => self.said.usable(id),
        }
    }

    /// Keep what's usable now for the next start (once the shell is sure;
    /// the screen and the microphone once they have been read)
    fn remember(&mut self, st: &State) {
        if !self.said.sure {
            return;
        }
        let read = |id: &str| match id {
            "display" => st.shell.get::<Backlight>().is_some(),
            "micLevel" | "sound" => st.shell.get::<Sound>().is_some(),
            _ => true,
        };
        let now: Vec<(String, bool)> = defs::DEFS.iter().filter(|d| read(d.id)).map(|d| (d.id.to_string(), self.usable(d.id, st))).collect();
        if self.known.note(now.into_iter()) {
            self.known.save();
        }
    }

    fn window(&mut self, st: &mut State, output: &str) -> bool {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.win.take().unwrap();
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
        let ui = ui::ControlCenter::new().expect("ControlCenter");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let to = st.shell.sender(NAME);
        ui.on_key(move |text, shift| {
            let ok = handles(&text);
            if ok {
                to(Box::new(M::Key(text.to_string(), shift)));
            }
            ok
        });
        let to = st.shell.sender(NAME);
        macro_rules! on {
            ($set:ident, |$($a:ident),*| $m:expr) => {{
                let to = to.clone();
                ui.$set(move |$($a),*| to(Box::new($m)));
            }};
        }
        on!(on_act, |i| M::Act(i));
        on!(on_open_page, |i, y| M::OpenPage(i, y));
        on!(on_secondary, |i, x, y| M::Secondary(i, x, y));
        on!(on_remove, |i| M::Remove(i));
        on!(on_resize, |i| M::Resize(i));
        on!(on_dropped, |i, x, y| M::Drop(i, x, y));
        on!(on_slide, |i, v| M::Slide(i, v));
        on!(on_press, |i, d| M::Press(i, d));
        on!(on_media_do, |w| M::Media(w.to_string()));
        on!(on_add, |id| M::Add(id.to_string()));
        on!(on_reset_layout, | | M::Reset);
        on!(on_toggle_editing, | | M::ToggleEditing);
        on!(on_settings, | | M::Settings);
        on!(on_power, | | M::Power);
        on!(on_back, | | M::Back);
        on!(on_page_switched, | | M::PageSwitch);
        on!(on_page_refreshed, | | M::PageRefresh);
        on!(on_block, |i, w, t| M::Block(i, w.to_string(), t.to_string()));
        on!(on_block_menu, |i, x, y| M::BlockMenu(i, x, y));
        on!(on_block_slide, |i, v| M::BlockSlide(i, v));
        on!(on_menu_pick, |i| M::MenuPick(i));
        on!(on_menu_close, | | M::MenuClose);
        on!(on_dismissed, | | M::Dismissed);
        on!(on_closed, | | M::Closed);
        let tiles: Rc<RefCell<Vec<Option<[f32; 5]>>>> = Rc::default();
        let at = tiles.clone();
        ui.on_tile_at(move |i, x, y, w, h, s| {
            let Ok(i) = usize::try_from(i) else { return };
            let mut at = at.borrow_mut();
            if at.len() <= i {
                at.resize(i + 1, None);
            }
            at[i] = Some([x, y, w, h, s]);
        });
        ui.global::<ui::Swipe>().bind();
        let weak = ui.as_weak();
        swipe::watch_up(&surface, st.tx.clone(), NAME, move || weak.upgrade().is_some_and(|u| u.get_empty_pressed() && !u.get_menu_open() && !u.get_editing()));
        ui.set_modules(ModelRc::from(self.model.clone()));
        ui.set_blocks(self.blocks.model());
        ui.set_gallery(self.gallery.model());
        let menu = Rows::new();
        ui.set_menu(menu.model());
        ui.show().expect("show controlcenter");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: output.into(), surface, ui, a11y, glass_sent: String::new(), region: (0, 0), tiles, menu });
        self.model.set_vec(Vec::new());
        self.apply_look(st);
        true
    }

    fn apply_look(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let m = Self::material(st);
        ui.set_g(glyphs(m));
        let accent = ui.global::<ui::Theme>().get_accent();
        ui.set_accent_glyph(if m { ui.global::<ui::Theme>().get_m3_on_primary() } else { accent_on_white(accent) });
        ui.set_accent_ink(if m { ui.global::<ui::Theme>().get_m3_primary() } else { accent_ink(accent, st.shell.look.dark) });
        ui.set_bare(!m && defs::bare(&st.shell.cfg));
        ui.set_bounce(m && !st.shell.cfg["appearance"]["reduceMotion"].as_bool().unwrap_or(false));
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        let output = screen.or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        let reopen = self.open && self.win.as_ref().is_some_and(|w| w.output == output);
        if !self.window(st, &output) {
            return;
        }
        for s in ["audio", "brightness", "status", "mpris", "bluez"] {
            st.shell.want(s);
        }
        if reopen {
            return;
        }
        self.open = true;
        self.menu = None;
        self.set_kbd(-1);
        // (what the shell knows now, at once rather than at its next second)
        shell::ask("cc.state", json!([]));
        // (the tiles are kept, as the QML's Loader keeps them: they rise in
        // again from the panel's own stagger, reset once it closed; made
        // afresh when their places changed meanwhile, or they'd glide there
        // as it opens)
        self.placed_for.clear();
        let before = std::mem::take(&mut self.packed);
        self.rebuild(st);
        if !before.is_empty() && before != self.packed {
            self.model.set_vec(Vec::new());
            self.rebuild(st);
        }
        self.push_page(st);
        self.push_avatar(st);
        self.want_art(st);
        self.push_footer(st);
        let w = self.win.as_ref().unwrap();
        // (it grows out of its bar item)
        w.ui.set_anchor_x(tessera_core::surfaces::anchors::place(0.0, &output, "controlCenter"));
        if let Some(p) = &self.pull {
            // (under the finger: no keys till it's let go. Hyprland lets go of
            // the mouse's button when a window that takes keys comes up, which
            // ended the pull)
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.ui.invoke_pull_take(p.shown());
            w.surface.show(0, 0);
        } else {
            w.ui.invoke_pull_over();
            w.surface.layer.set_keyboard_interactivity(tessera_core::outside::POPOVER_KEYS);
            w.surface.show(0, 0);
            w.ui.invoke_focus_keys();
        }
        w.ui.set_shown(true);
    }

    /// A finger pulls it down (from the menu bar, or on the touchpad) or
    /// pushes it back up: it's where the finger has it, and goes on at its
    /// speed once let go (24 Dec)
    fn pulled(&mut self, st: &mut State, p: Pull) {
        match p {
            Pull::Begin { output, open } => {
                let here = self.open && self.win.as_ref().is_some_and(|w| w.output == output);
                if self.pull.is_some() || (!here && !open) {
                    return;
                }
                self.pull = Some(swipe::Held::new(here, swipe::now()));
                if here {
                    if let Some(w) = &self.win {
                        w.ui.invoke_pull_take(1.0);
                    }
                } else {
                    // (the shell opens it, as ever: `open` finds the pull)
                    shell::ask("panels.show", json!(["controlCenter", output]));
                }
            }
            Pull::By(px) => {
                let Some(h) = &mut self.pull else { return };
                let o = h.to(px, swipe::now());
                if let Some(w) = self.win.as_ref().filter(|_| self.open) {
                    w.ui.invoke_pull_take(o);
                }
            }
            Pull::End { cancelled } => {
                self.pull_lost.stop();
                let Some(h) = self.pull.take() else { return };
                let (stays, speed) = h.end(cancelled, swipe::now());
                let Some(w) = self.win.as_ref().filter(|_| self.open) else {
                    // (let go before it came up: not to come, then)
                    if !stays {
                        shell::closed(NAME);
                    }
                    return;
                };
                w.ui.invoke_pull_let_go(stays, speed);
                if !stays {
                    self.close_from(true, true);
                } else if !h.was_open() {
                    w.surface.layer.set_keyboard_interactivity(tessera_core::outside::POPOVER_KEYS);
                    w.surface.layer.commit();
                    w.ui.invoke_focus_keys();
                }
                return;
            }
        }
        let to = st.shell.sender(NAME);
        self.pull_lost.start(slint::TimerMode::SingleShot, swipe::LOST, move || to(Box::new(Pull::End { cancelled: false })));
    }

    fn close(&mut self, tell: bool) {
        self.close_from(tell, false);
    }

    /// (`by_hand`: let go of on its way up; else it closes as ever, and a
    /// finger still on it has lost it)
    fn close_from(&mut self, tell: bool, by_hand: bool) {
        if !self.open {
            return;
        }
        if !by_hand {
            self.pull_lost.stop();
            if let Some(w) = &self.win {
                if self.pull.take().is_some() {
                    w.ui.invoke_pull_let_go(false, 0.0);
                } else {
                    w.ui.invoke_pull_over();
                }
            }
        }
        self.open = false;
        self.menu = None;
        self.page.clear();
        self.from.clear();
        self.editing = false;
        if let Some(w) = &self.win {
            w.ui.set_shown(false);
            w.ui.set_menu_open(false);
            w.ui.set_paging(false);
            w.ui.set_editing(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.layer.commit();
            // (closed before its first frame: it never moved, so nothing will
            // say it's gone, and it stayed, an invisible layer taking every click)
            if w.ui.get_openness() <= 0.001 {
                w.surface.hide();
            }
        }
        if tell {
            shell::closed(NAME);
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
            w.region = (0, 0);
        }
    }

    /// The layout from config.json, packed, into the model (rows kept by
    /// id, so a change glides instead of rebuilding)
    fn rebuild(&mut self, st: &State) {
        if self.saved.is_empty() {
            self.saved = defs::saved(&st.shell.cfg);
        }
        self.layout = {
            let usable = |id: &str| self.usable(id, st);
            defs::layout(&self.saved, &usable)
        };
        // (open: a control that comes or goes moves no other; 24 Dec)
        let same = self.open && !self.editing && self.placed_for == self.saved;
        self.packed = if same { defs::hold(&self.packed, &self.layout, 4) } else { defs::pack(&self.layout, 4) };
        self.placed_for = if self.editing { Vec::new() } else { self.saved.clone() };
        let material = Self::material(st);
        let rows: Vec<ui::CcMod> = self.packed.iter().enumerate().map(|(i, p)| self.module(st, p, i, material)).collect();
        // keep rows whose id stays; drop the gone; add the new at the end
        let keep: Vec<String> = rows.iter().map(|r| r.id.to_string()).collect();
        let before = self.ids();
        let mut i = 0;
        while i < self.model.row_count() {
            if keep.contains(&self.model.row_data(i).unwrap().id.to_string()) {
                i += 1;
            } else {
                self.model.remove(i);
            }
        }
        for mut r in rows {
            match (0..self.model.row_count()).find(|&k| self.model.row_data(k).unwrap().id == r.id) {
                Some(k) => {
                    // (a neighbour is pressed: still squeezed)
                    let old = self.model.row_data(k).unwrap();
                    (r.sq_dx, r.sq_dw) = (old.sq_dx, old.sq_dw);
                    if self.model.row_data(k).as_ref() != Some(&r) {
                        self.model.set_row_data(k, r);
                    }
                }
                None => self.model.push(r),
            }
        }
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        ui.set_grid_height(grid_height(defs::rows_used(&self.packed), material));
        ui.set_editing(self.editing);
        let usable = |id: &str| self.usable(id, st);
        let gal: Vec<ui::CcGal> = defs::gallery(&self.layout, &usable)
            .into_iter()
            .map(|id| {
                let d = defs::def(id).unwrap();
                let m = self.said.modules.get(id);
                let why = if usable(id) { String::new() } else { m.map(|m| m.why.clone()).filter(|w| !w.is_empty()).unwrap_or_else(|| "Not available on this computer".into()) };
                ui::CcGal {
                    id: id.into(),
                    label: m.map(|m| m.label.clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| d.label.into()).into(),
                    icon: ic(m.map(|m| m.icon.as_str()).filter(|l| !l.is_empty()).unwrap_or(d.icon), material),
                    why: why.into(),
                    sizes: d.sizes.iter().map(|(w, h)| format!("{w}×{h}")).collect::<Vec<_>>().join(" · ").into(),
                }
            })
            .collect();
        self.gallery.set(gal);
        self.push_footer(st);
        let kbd = keep_kbd(self.kbd, &before, &self.ids(), self.extras(st));
        if kbd != self.kbd {
            self.set_kbd(kbd);
        }
    }

    /// The modules in the grid, in the keyboard's order
    fn ids(&self) -> Vec<String> {
        self.model.iter().map(|r| r.id.to_string()).collect()
    }

    /// The keyboard's stops after the modules: the footer's (Settings, Power,
    /// Edit), or editing in Material, Done and the controls to add
    fn extras(&self, st: &State) -> i32 {
        if Self::material(st) && self.editing {
            1 + self.gallery.len() as i32
        } else {
            3
        }
    }

    /// One module's row: where it goes and what it says now
    fn module(&self, st: &State, p: &Placed, order: usize, material: bool) -> ui::CcMod {
        let d = defs::def(&p.id).unwrap();
        let said = self.said.modules.get(&p.id).cloned().unwrap_or_default();
        let (x, y, w, h) = place(p, material);
        let mut label = if said.label.is_empty() { d.label.to_string() } else { said.label.clone() };
        let mut icon = if said.icon.is_empty() { d.icon.to_string() } else { said.icon.clone() };
        let mut on = said.on;
        let mut status = said.status.clone();
        let (mut title, mut sub) = (said.title.clone(), said.sub.clone());
        let mut value = 0.0f64;
        let snd = st.shell.get::<Sound>();
        match p.id.as_str() {
            "wifi" => {
                if let Some(wf) = st.shell.get::<Wifi>().filter(|w| w.present) {
                    on = wf.enabled;
                    icon = if wf.enabled { "wifi-high" } else { "wifi-slash" }.into();
                    status = if !wf.enabled { "Off".into() } else if wf.ssid.is_empty() { "Not connected".into() } else { wf.ssid.clone() };
                }
            }
            "bluetooth" => {
                // (BlueZ, the menu bar's service; the shell's own words when
                // Bluetooth doesn't work: blocked, stopped)
                let why = ["Off", "On"].contains(&status.as_str()) || st.shell.get::<Bluetooth>().is_some_and(|b| b.devices.iter().any(|d| d.connected && d.name == status));
                if let Some(b) = st.shell.get::<Bluetooth>().filter(|b| b.present && (why || status.is_empty())) {
                    on = b.powered;
                    status = if !b.powered { "Off".into() } else { b.devices.iter().find(|d| d.connected).map_or_else(|| "On".into(), |d| d.name.clone()) };
                }
            }
            "mic" => {
                if let Some(s) = snd {
                    on = !s.mic_muted();
                    icon = if s.mic_muted() { "microphone-slash" } else { "microphone" }.into();
                    status = if s.mic_muted() { "Muted" } else { "On" }.into();
                }
            }
            "display" => {
                value = match st.shell.get::<Backlight>().filter(|b| b.present) {
                    Some(b) => b.value,
                    // (external displays only: the first one's level)
                    None => external_displays(st).first().map_or(0.0, |d| d.1),
                }
            }
            "sound" => {
                if let Some(s) = snd {
                    value = if s.muted() { 0.0 } else { s.volume() };
                    icon = volume_icon(s.volume(), s.muted()).into();
                }
            }
            "micLevel" => {
                if let Some(s) = snd {
                    value = if s.mic_muted() { 0.0 } else { s.mic_volume() };
                    icon = if s.mic_muted() { "microphone-slash" } else { "microphone" }.into();
                }
            }
            "battery" => {
                if let Some(b) = st.shell.get::<Battery>() {
                    title = format!("{}%", b.percent.round());
                    // (the bar's and the battery menu's words: held at a charge
                    // limit is "Plugged in, not charging", full is not "Charging"; #437)
                    sub = b.charge_words().into();
                    icon = battery_icon(b.charge(), b.percent).into();
                }
            }
            _ => {}
        }
        // (a level just set here shows at once: the server's answer lags the pointer)
        if d.kind == Kind::Slider {
            if let Some(h) = self.held.get(&p.id) {
                value = h as f64;
                if p.id == "sound" {
                    icon = volume_icon(value, false).into();
                }
            }
        }
        if d.kind == Kind::Info && title.is_empty() {
            title = "—".into();
        }
        if label.is_empty() {
            label = p.id.clone();
        }
        ui::CcMod {
            id: p.id.as_str().into(),
            kind: d.kind.code(),
            cols: p.w as i32,
            rows: p.h as i32,
            x,
            y,
            w,
            h,
            sq_dx: 0.0,
            sq_dw: 0.0,
            label: label.into(),
            status: status.into(),
            icon: ic(&icon, material),
            on,
            page: !d.page.is_empty(),
            menu: d.menu && !said.menu.is_empty(),
            value: value as f32,
            title: title.into(),
            sub: sub.into(),
            // (Glass: a row's tiles come together, 24 Dec)
            order: if material { order as i32 } else { p.row as i32 },
            focused: !self.page.is_empty() && self.from == p.id,
            cheer: self.cheers.get(&p.id).copied().unwrap_or(0),
        }
    }

    /// The tour's Control Center task (host shell tour.rs; opening it is the
    /// goal, the panels' state): a module changed meanwhile pulses once
    fn tour_changed(&mut self, st: &State, id: &str) {
        let on = st.shell.get::<tessera_core::services::bridge::ShellState>().is_some_and(|s| s.str("tour.stage") == "task" && s.str("tour.task") == "desk");
        if !on || self.editing {
            return;
        }
        let n = self.cheers.entry(id.to_string()).or_insert(0);
        *n += 1;
        let n = *n;
        for k in 0..self.model.row_count() {
            if let Some(mut r) = self.model.row_data(k) {
                if r.id.as_str() == id {
                    r.cheer = n;
                    self.model.set_row_data(k, r);
                }
            }
        }
    }

    /// Only what the sound server, backlight or battery changed
    fn refresh_levels(&mut self, st: &State) {
        if !self.open {
            return;
        }
        self.held.sweep();
        let material = Self::material(st);
        for k in 0..self.model.row_count() {
            let r = self.model.row_data(k).unwrap();
            let Some((i, p)) = self.packed.iter().enumerate().find(|(_, p)| p.id == r.id.as_str()) else { continue };
            let mut n = self.module(st, p, i, material);
            n.sq_dx = r.sq_dx;
            n.sq_dw = r.sq_dw;
            if n != r {
                self.model.set_row_data(k, n);
            }
        }
        self.push_footer(st);
        if bridge::local(&self.page) {
            self.push_page(st);
        }
    }

    fn push_footer(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        let b = st.shell.get::<Battery>().cloned().unwrap_or_default();
        ui.set_battery(b.present);
        ui.set_battery_level((b.percent / 100.0) as f32);
        ui.set_charging(b.charging);
        ui.set_user(self.said.user.as_str().into());
        let m = &self.said.media;
        let p = st.shell.get::<Players>().and_then(|p| p.chosen());
        let art = self.art.clone();
        ui.set_media(ui::CcMedia {
            has: p.is_some() || m.has,
            identity: p.map_or(m.identity.as_str(), |p| p.identity.as_str()).into(),
            title: p.map_or(m.title.as_str(), |p| p.track.title.as_str()).into(),
            artist: p.map_or(m.artist.as_str(), |p| p.track.artist.as_str()).into(),
            playing: p.map_or(m.playing, |p| p.playing),
            has_art: art.is_some(),
            art: art.unwrap_or_default(),
            prev: p.map_or(m.can_prev, |p| p.can_prev),
            next: p.map_or(m.can_next, |p| p.can_next),
            toggle: p.map_or(m.can_toggle, |p| p.can_play),
            seek: m.can_seek,
            // (a seek shows at once, then the player's answer)
            progress: self.held.or("seek", if m.length > 0.0 { (m.position / m.length).clamp(0.0, 1.0) as f32 } else { 0.0 }),
            timed: m.length > 0.0,
        });
        ui.set_cast(self.said.cast);
        ui.set_casting(self.said.casting);
    }

    /// The album art for the shown player (fetched once into the cache on a
    /// thread when it's on the web: mpris::art_file)
    fn want_art(&mut self, st: &State) {
        let url = st.shell.get::<Players>().and_then(|p| p.chosen()).map(|p| p.track.art_url.clone()).filter(|u| !u.is_empty()).unwrap_or_else(|| self.said.media.art.clone());
        if url == self.art_url {
            return;
        }
        self.art_url = url.clone();
        // (the old art stays until the new one is read: retainWhileLoading)
        if url.is_empty() {
            self.art = None;
            return;
        }
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || {
            let px = if url.contains("://") { mpris::art_file(&url) } else { Some(std::path::PathBuf::from(&url)) }.and_then(|p| picture_px(&p.to_string_lossy()));
            to(Box::new(M::Art(url, px)));
        });
    }

    fn push_avatar(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let path = self.said.avatar.clone();
        match live::cached_hit(&avatar_key(&path)) {
            Some(a) => {
                w.ui.set_has_avatar(a.is_some());
                w.ui.set_avatar_cookie(a.as_ref().and_then(cookie9).unwrap_or_default());
                w.ui.set_avatar(a.unwrap_or_default());
            }
            // (a photo can take a while to decode: on a thread, shown when it's ready)
            None => {
                let to = st.shell.sender(NAME);
                std::thread::spawn(move || {
                    let px = picture_px(&path);
                    to(Box::new(M::Avatar(path, px)));
                });
            }
        }
    }

    /// The open page into the window: Sound and Microphone from here, the
    /// rest as the shell last sent them
    fn push_page(&mut self, st: &State) {
        let page = if self.page == "sound" || self.page == "mic" {
            let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
            let mic_in = st.shell.cfg["controlCenter"]["micInSound"].as_bool().unwrap_or(true);
            if self.page == "sound" {
                // (an app that stopped: its outputs' list goes with it)
                if !self.mix_pick.is_empty() && appmix::find(&snd, &self.mix_pick).is_none() {
                    self.mix_pick.clear();
                }
                bridge::sound_page(&snd, &self.said.profiles, mic_in, &self.mix_pick)
            } else {
                bridge::mic_page(&snd)
            }
        } else if self.shell_page.name == self.page {
            self.shell_page.clone()
        } else {
            Page { name: self.page.clone(), title: page_title(&self.page).into(), ..Default::default() }
        };
        // (back from a page: it slides out with its rows, as QuickSettings'
        // shownPage; the next page replaces them)
        if self.page.is_empty() {
            if let Some(w) = &self.win {
                w.ui.set_paging(false);
            }
            return;
        }
        // (the keyboard's row by its id, not its place: rows come and go
        // with every scan, and Enter must click the row the ring was on)
        let focused = usize::try_from(self.pkbd).ok().and_then(|i| self.shown_page.blocks.get(i)).filter(|b| !b.id.is_empty()).map(|b| (b.id.clone(), b.kind));
        self.shown_page = page;
        if let Some((id, kind)) = focused {
            let at = self.shown_page.blocks.iter().position(|b| b.id == id && b.kind == kind && !b.disabled);
            let sub = at.and_then(|i| self.shown_page.blocks.get(i)).map_or(0, |b| self.pkbd_sub.clamp(0, (b.options.len() as i32 - 1).max(0)));
            self.set_pkbd_at(at.map_or(-1, |i| i as i32), sub);
        } else if self.pkbd == SWITCH_STOP && !self.shown_page.switch {
            self.set_pkbd(-1);
        }
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        let material = Self::material(st);
        let p = &self.shown_page;
        let groups = bridge::groups(&p.blocks);
        let t = ui.global::<ui::Theme>();
        let fonts = (t.get_caption(), t.get_small());
        let mut blocks: Vec<ui::CcBlock> = p.blocks.iter().zip(groups).map(|(b, (first, last))| block(b, first, last, material, fonts)).collect();
        // (a page's slider just dragged keeps the level under the pointer)
        for b in blocks.iter_mut().filter(|b| b.kind == 4) {
            b.value = self.held.or(&format!("block:{}", b.id), b.value);
        }
        // (Wi-Fi's and Bluetooth's lists scroll past 360, as their QML lists)
        ui.set_page_cap(if self.page == "wifi" || self.page == "bluetooth" { 360.0 } else { 4000.0 });
        ui.set_paging(!self.page.is_empty());
        ui.set_page_title(p.title.as_str().into());
        ui.set_page_switch(p.switch);
        ui.set_page_switch_on(p.switch_on);
        ui.set_page_switch_label(p.switch_label.as_str().into());
        ui.set_page_refresh(p.refresh);
        live::set_blocks(&self.blocks, blocks);
        let [x, y, w, h, r] = self.page_from;
        ui.set_from_x(x);
        ui.set_from_y(y);
        ui.set_from_w(w);
        ui.set_from_h(h);
        ui.set_from_r(r);
    }

    fn set_page(&mut self, st: &State, page: &str, from: &str, tell: bool) {
        if self.page == page {
            return;
        }
        self.page = page.to_string();
        self.set_pkbd(-1);
        self.from = if page.is_empty() { String::new() } else if !from.is_empty() { from.to_string() } else { self.layout.iter().find(|e| defs::def(&e.id).is_some_and(|d| d.page == page)).map(|e| e.id.clone()).unwrap_or_default() };
        // (out of the module that opened it, and back into it; opened from
        // elsewhere, the menu bar or IPC: at the panel's top)
        if !page.is_empty() {
            self.page_from = if from.is_empty() { [0.0; 5] } else { self.module_box(st, from) };
        }
        self.menu = None;
        if tell {
            shell::ask("cc.page", json!([page]));
        }
        self.rebuild(st);
        self.push_page(st);
    }

    /// A module's bottom-left on screen (a menu opened from the keyboard)
    fn module_xy_of(&self, st: &State, id: &str) -> (f32, f32) {
        let Some(p) = self.packed.iter().find(|p| p.id == id) else { return (0.0, 0.0) };
        let (x, y, _, h) = place(p, Self::material(st));
        let px = self.win.as_ref().map_or(0.0, |w| w.ui.get_panel_x());
        (px + PAD + x, 34.0 + PAD + y + h)
    }

    /// A module's place on screen and its corners (Glass's page grows out of
    /// it); all 0 when it isn't there, or scrolled out of sight
    fn module_box(&self, st: &State, id: &str) -> [f32; 5] {
        let (Some(p), Some(w)) = (self.packed.iter().find(|p| p.id == id), &self.win) else { return [0.0; 5] };
        let (x, y, tw, th) = place(p, Self::material(st));
        let y = y - w.ui.get_grid_scroll();
        if y + th < 0.0 || y > w.ui.get_grid_view() {
            return [0.0; 5];
        }
        let kind = defs::def(id).map_or(Kind::Action, |d| d.kind);
        [w.ui.get_panel_x() + PAD + x, 34.0 + PAD + y, tw, th, chip_radius(kind, p.w, p.h, tw, th)]
    }


    fn set_editing(&mut self, st: &State, on: bool, tell: bool) {
        if self.editing == on {
            return;
        }
        self.editing = on;
        if on {
            self.set_page(st, "", "", tell);
        }
        if tell {
            shell::ask("cc.editing", json!([on]));
        }
        self.rebuild(st);
    }

    fn save(&mut self, st: &State, entries: Vec<Entry>) {
        let usable = |id: &str| self.usable(id, st);
        self.saved = defs::save(&entries, &self.saved, &usable);
        shell::ask("cc.layout", json!([self.saved]));
        self.rebuild(st);
    }

    fn id_at(&self, i: i32) -> Option<String> {
        (i >= 0).then(|| self.model.row_data(i as usize).map(|r| r.id.to_string())).flatten()
    }

    fn hush(&mut self, st: &mut State, what: &str) {
        let v = json!({"to": "osd", "hush": what});
        // (from inside this part: State::part would reach no other part)
        st.send_part("osd", Box::new(v));
        // (the QML OSD's own quiet window; once a second is enough during a drag)
        if self.hushed.is_none_or(|t| t.elapsed() > Duration::from_millis(600)) {
            shell::ask(if what == "brightness" { "brightness.hush" } else { "audio.hush" }, json!([]));
            self.hushed = Some(Instant::now());
        }
    }

    /// One module's row again (a level just set)
    fn show_level(&mut self, st: &State, id: &str) {
        let material = Self::material(st);
        let Some(k) = (0..self.model.row_count()).find(|&k| self.model.row_data(k).is_some_and(|r| r.id == id)) else { return };
        let Some((i, p)) = self.packed.iter().enumerate().find(|(_, p)| p.id == id) else { return };
        let r = self.model.row_data(k).unwrap();
        let mut n = self.module(st, p, i, material);
        n.sq_dx = r.sq_dx;
        n.sq_dw = r.sq_dw;
        if n != r {
            self.model.set_row_data(k, n);
        }
    }

    fn slide(&mut self, st: &mut State, id: &str, v: f32) {
        let v = v.clamp(0.0, 1.0);
        self.held.set(id, if id == "display" { v.max(0.01) } else { v });
        self.show_level(st, id);
        let v = v as f64;
        let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
        match id {
            "display" => {
                self.hush(st, "brightness");
                if st.shell.get::<Backlight>().is_some_and(|b| b.present) {
                    brightness::set(v);
                } else {
                    // (DDC monitors: each one, as the island's level rows)
                    for (d, _) in external_displays(st) {
                        tessera_core::shell::ask("brightness.setFor", json!([d, v, true]));
                    }
                }
            }
            "sound" => {
                self.hush(st, "sound");
                if let Some(d) = snd.sink() {
                    if d.muted {
                        audio::send(Cmd::SinkMute { index: d.index, muted: false });
                    }
                    audio::send(Cmd::SinkVolume { index: d.index, channels: d.channels, volume: v });
                }
            }
            "micLevel" | "mic" => {
                self.hush(st, "sound");
                if let Some(d) = snd.source() {
                    if d.muted {
                        audio::send(Cmd::SourceMute { index: d.index, muted: false });
                    }
                    audio::send(Cmd::SourceVolume { index: d.index, channels: d.channels, volume: v });
                }
            }
            _ => {}
        }
    }

    /// A module's own action (a toggle switches, an action runs)
    fn act(&mut self, st: &mut State, id: &str) {
        if self.editing {
            let l = defs::cycle(&self.layout, id);
            self.save(st, l);
            return;
        }
        // (QSTile.act: an info tile's own button opens its page)
        if let Some(d) = defs::def(id).filter(|d| d.kind == Kind::Info && !d.page.is_empty()) {
            self.set_page(st, d.page, id, true);
            return;
        }
        match id {
            // (the microphone is the sound server's: here)
            "mic" => {
                let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
                self.hush(st, "sound");
                if let Some(d) = snd.source() {
                    audio::send(Cmd::SourceMute { index: d.index, muted: !d.muted });
                }
            }
            _ => shell::ask("cc.act", json!([id])),
        }
    }

    /// Right-click or press and hold (or a large tile's name): its choices,
    /// else its page (`detail`: else its switch)
    fn secondary(&mut self, st: &mut State, id: &str, x: f32, y: f32, detail: bool) {
        if self.editing {
            return;
        }
        let items = self.said.modules.get(id).map(|m| m.menu.clone()).unwrap_or_default();
        match defs::secondary(id, !items.is_empty(), detail) {
            defs::Secondary::Menu => self.show_menu(st, MenuOf::Module(id.into()), items, x, y),
            defs::Secondary::Page(page) => {
                self.set_page(st, page, id, true);
            }
            defs::Secondary::Act => self.act(st, id),
            defs::Secondary::Nothing => {}
        }
    }

    fn show_menu(&mut self, st: &State, of: MenuOf, items: Vec<MenuItem>, x: f32, y: f32) {
        let Some(w) = &self.win else { return };
        let rows: Vec<ui::CcMenuItem> = items.iter().map(|m| ui::CcMenuItem { text: m.text.as_str().into(), checked: m.checked, sep: m.separator, danger: m.danger }).collect();
        w.menu.set(rows);
        // (a tile's: out of the tile, over it; a page's row's, or a tile not
        // in sight: out of a dot at the pointer)
        let tile = match &of {
            MenuOf::Module(id) => Some(self.module_box(st, id)).filter(|b| b[2] > 0.0 && !Self::material(st)),
            MenuOf::Block(..) => None,
        };
        let [x, y, fw, fh, fr] = tile.unwrap_or([x, y, 28.0, 28.0, 14.0]);
        w.ui.set_menu_x(x);
        w.ui.set_menu_y(y);
        w.ui.set_menu_fw(fw);
        w.ui.set_menu_fh(fh);
        w.ui.set_menu_fr(fr);
        w.ui.set_menu_open(true);
        self.menu = Some((of, items));
        self.set_menu_kbd(-1);
    }

    fn set_menu_kbd(&mut self, k: i32) {
        self.menu_kbd = k;
        if let Some(w) = &self.win {
            w.ui.set_menu_kbd(k);
        }
    }

    fn hide_menu(&mut self) {
        self.menu = None;
        if let Some(w) = &self.win {
            w.ui.set_menu_open(false);
        }
    }

    /// A click in a page's block
    fn block(&mut self, st: &mut State, i: usize, what: &str, text: &str) {
        let Some(b) = self.shown_page.blocks.get(i).cloned() else { return };
        if bridge::local(&self.page) {
            let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
            if b.id == "settings" {
                shell::ask("panels.openSettings", json!(["sound", ""]));
            } else if b.id.starts_with("prof:") {
                shell::ask("cc.block", json!(["sound", b.id, "click", ""]));
            } else if let Some(name) = b.id.strip_prefix("out:") {
                audio::send(Cmd::DefaultSink(name.into()));
            } else if let Some(name) = b.id.strip_prefix("in:") {
                audio::send(Cmd::DefaultSource(name.into()));
            } else if let Some((key, sink)) = bridge::mix_target(&b.id) {
                // (this app to that output; the list closes)
                if let Some(a) = appmix::find(&snd, key) {
                    appmix::send_all(appmix::move_plan(&a, &snd, sink));
                }
                self.mix_pick.clear();
                self.push_page(st);
            } else if let Some(a) = b.id.strip_prefix("app:").and_then(|k| appmix::find(&snd, k)) {
                if what == "mute" {
                    appmix::send_all(appmix::mute_cmds(&a));
                } else if what == "action" {
                    // its output button: its outputs listed under it, or put away
                    self.mix_pick = if self.mix_pick == a.key { String::new() } else { a.key.clone() };
                    self.push_page(st);
                }
            }
            return;
        }
        let page = self.page.clone();
        let what = if what == "seg" { format!("seg:{text}") } else { what.to_string() };
        // (a typed password goes to the shell's Wi-Fi, never anywhere else)
        let text = if what == "commit" || what == "enter" || what == "btn" { text.to_string() } else { String::new() };
        shell::ask("cc.block", json!([page, b.id, what, text]));
    }

    fn block_slide(&mut self, st: &mut State, i: usize, v: f32) {
        let Some(b) = self.shown_page.blocks.get(i).cloned() else { return };
        // (the row follows the pointer at once; the server's answer comes after)
        self.held.set(&format!("block:{}", b.id), v);
        if bridge::local(&self.page) {
            self.push_page(st);
        }
        if b.id == "mic" {
            self.slide(st, "mic", v);
        } else if let Some(k) = b.id.strip_prefix("app:") {
            let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
            if let Some(a) = appmix::find(&snd, k) {
                appmix::send_all(appmix::volume_cmds(&a, v as f64));
            }
        } else {
            shell::ask("cc.block", json!([self.page, b.id, "slide", v]));
        }
    }

    fn rects(&self) -> Vec<(f32, f32, f32, f32)> {
        (0..self.model.row_count()).map(|k| self.model.row_data(k).unwrap()).map(|r| (r.x, r.y, r.w, r.h)).collect()
    }

    fn set_pkbd(&mut self, k: i32) {
        self.set_pkbd_at(k, 0);
    }

    fn set_pkbd_at(&mut self, k: i32, sub: i32) {
        self.pkbd = k;
        self.pkbd_sub = sub;
        if let Some(w) = &self.win {
            w.ui.set_page_kbd(k);
            w.ui.set_page_kbd_sub(sub);
        }
    }

    /// Keys on an open page: Tab or Up/Down go from stop to stop (the
    /// header's switch, rows, segmented controls, sliders, apps, a notice's
    /// fix, each button of a row: `page_stops`), Left/Right change the one
    /// it's on (`page_nudge`), Space or Enter acts, the Menu key opens a
    /// row's menu (ListRow's keys)
    fn page_key(&mut self, st: &mut State, text: &str, shift: bool) {
        let is = |key: Key| text == SharedString::from(key).as_str();
        let stops = page_stops(&self.shown_page);
        if stops.is_empty() {
            return;
        }
        let at = stops.iter().position(|&s| s == (self.pkbd, self.pkbd_sub));
        let step = if is(Key::DownArrow) || (is(Key::Tab) && !shift) {
            1
        } else if is(Key::UpArrow) || is(Key::Backtab) || (is(Key::Tab) && shift) {
            -1
        } else {
            0
        };
        if step != 0 {
            let n = stops.len() as i32;
            let k = match at {
                None => if step > 0 { 0 } else { n - 1 },
                Some(a) => (a as i32 + step).clamp(0, n - 1),
            };
            let (b, s) = stops[k as usize];
            self.set_pkbd_at(b, s);
            return;
        }
        let Some(a) = at else { return };
        let (bi, sub) = stops[a];
        if bi == SWITCH_STOP {
            if text == " " || is(Key::Return) {
                shell::ask("cc.block", json!([self.page, "", "switch", ""]));
            }
            return;
        }
        let i = bi as usize;
        let Some(b) = self.shown_page.blocks.get(i).cloned() else { return };
        if is(Key::LeftArrow) || is(Key::RightArrow) {
            let d = if is(Key::RightArrow) { 1 } else { -1 };
            let level = self.held.or(&format!("block:{}", b.id), b.value as f32);
            match page_nudge(&b, sub, level, d) {
                Some(Nudge::Seg(c)) => self.block(st, i, "seg", &c.to_string()),
                Some(Nudge::Slide(v)) => self.block_slide(st, i, v),
                Some(Nudge::Button(s)) => self.set_pkbd_at(bi, s),
                None => {}
            }
            return;
        }
        if text == " " || is(Key::Return) {
            match b.kind {
                BlockKind::Row => self.block(st, i, "click", ""),
                BlockKind::App => self.block(st, i, "mute", ""),
                BlockKind::Notice if !b.busy => self.block(st, i, "click", ""),
                BlockKind::Buttons if !(b.busy && sub == b.current) => {
                    if let Some(o) = b.options.get(sub.max(0) as usize) {
                        self.block(st, i, "btn", o);
                    }
                }
                _ => {}
            }
        } else if b.kind == BlockKind::Row && (is(Key::Menu) || (shift && is(Key::F10))) {
            let b = self.shown_page.blocks[i].clone();
            if !b.menu.is_empty() {
                let (x, y) = self.win.as_ref().map_or((0.0, 0.0), |w| (w.ui.get_panel_x(), w.ui.get_panel_y() + 100.0));
                self.show_menu(st, MenuOf::Block(self.page.clone(), b.id.clone()), b.menu.clone(), x, y);
            }
        }
    }

    fn set_kbd(&mut self, k: i32) {
        self.kbd = k;
        if let Some(w) = &self.win {
            w.ui.set_kbd(k);
        }
    }

    fn key(&mut self, st: &mut State, text: &str, shift: bool) {
        let is = |key: Key| text == SharedString::from(key).as_str();
        if is(Key::Escape) {
            if self.menu.is_some() {
                self.hide_menu();
            } else if !self.page.is_empty() {
                self.set_page(st, "", "", true);
            } else if self.editing {
                self.set_editing(st, false, true);
            } else {
                self.close(true);
            }
            return;
        }
        if let Some(seps) = self.menu.as_ref().map(|(_, items)| items.iter().map(|m| m.separator).collect::<Vec<bool>>()) {
            // (ContextMenu's keys: Up/Down skip separators, Home/End, Enter/Space pick)
            let n = seps.len() as i32;
            let usable = |k: i32| k >= 0 && k < n && !seps[k as usize];
            let cur = self.menu_kbd;
            let next = |from: i32, d: i32| -> i32 {
                let mut k = from;
                for _ in 0..n {
                    k = (k + d).rem_euclid(n.max(1));
                    if usable(k) {
                        return k;
                    }
                }
                from
            };
            let to = if is(Key::DownArrow) || is(Key::Tab) {
                Some(next(if cur < 0 { -1 } else { cur }, 1))
            } else if is(Key::UpArrow) || is(Key::Backtab) {
                Some(next(if cur < 0 { n } else { cur }, -1))
            } else if is(Key::Home) {
                Some(next(-1, 1))
            } else if is(Key::End) {
                Some(next(n, -1))
            } else {
                None
            };
            if let Some(k) = to {
                self.set_menu_kbd(k);
            } else if (is(Key::Return) || text == " ") && usable(cur) {
                self.message(st, Box::new(M::MenuPick(cur)));
            }
            return;
        }
        if !self.page.is_empty() {
            self.page_key(st, text, shift);
            return;
        }
        let n = self.model.row_count() as i32;
        if n == 0 {
            return;
        }
        let cur = self.kbd;
        // Past the modules, Tab reaches the footer (Settings, Power, Edit)
        // or, editing in Material, Done and the controls to add
        // (ControlCenterFooter's and QuickSettings' activeFocusOnTab)
        let m3_editing = Self::material(st) && self.editing;
        let extras = self.extras(st);
        if is(Key::Tab) || is(Key::Backtab) {
            let step = if shift || is(Key::Backtab) { -1 } else { 1 };
            self.set_kbd(if cur < 0 { 0 } else { (cur + step).rem_euclid(n + extras) });
            return;
        }
        if cur >= n {
            let k = cur - n;
            if text == " " || is(Key::Return) {
                if m3_editing {
                    if k == 0 {
                        self.set_editing(st, false, true);
                    } else if let Some(g) = self.gallery.get((k - 1) as usize).filter(|g| g.why.is_empty()) {
                        let l = defs::add(&self.layout, &g.id);
                        self.save(st, l);
                    }
                } else {
                    match k {
                        0 => self.message(st, Box::new(M::Settings)),
                        1 => self.message(st, Box::new(M::Power)),
                        _ => self.message(st, Box::new(M::ToggleEditing)),
                    }
                }
            } else if is(Key::LeftArrow) || is(Key::UpArrow) {
                self.set_kbd(if k == 0 { n - 1 } else { cur - 1 });
            } else if is(Key::RightArrow) || is(Key::DownArrow) {
                self.set_kbd(if k + 1 >= extras { cur } else { cur + 1 });
            }
            return;
        }
        let id = self.id_at(cur);
        let kind = id.as_deref().and_then(defs::def).map(|d| d.kind);
        if cur < 0 {
            self.set_kbd(0);
            return;
        }
        let id = id.unwrap_or_default();
        // (a slider takes the arrows itself)
        if kind == Some(Kind::Slider) && !self.editing {
            let v = self.model.row_data(cur as usize).map_or(0.0, |r| r.value);
            let nv = if is(Key::LeftArrow) || is(Key::DownArrow) {
                Some(v - 0.05)
            } else if is(Key::RightArrow) || is(Key::UpArrow) {
                Some(v + 0.05)
            } else if is(Key::PageDown) {
                Some(v - 0.2)
            } else if is(Key::PageUp) {
                Some(v + 0.2)
            } else if is(Key::Home) {
                Some(0.0)
            } else if is(Key::End) {
                Some(1.0)
            } else {
                None
            };
            if let Some(nv) = nv {
                // ("louder" never lowers: a sink set past 100 % elsewhere
                // would be clamped down to 100 % by slide())
                let up = is(Key::RightArrow) || is(Key::UpArrow) || is(Key::PageUp) || is(Key::End);
                if !(up && v >= 1.0) {
                    self.slide(st, &id, nv);
                }
                return;
            }
        }
        let (dx, dy) = if is(Key::LeftArrow) {
            (-1, 0)
        } else if is(Key::RightArrow) {
            (1, 0)
        } else if is(Key::UpArrow) {
            (0, -1)
        } else if is(Key::DownArrow) {
            (0, 1)
        } else {
            (0, 0)
        };
        if dx != 0 || dy != 0 {
            if let Some(k) = defs::nearest_toward(&self.rects(), cur as usize, dx, dy) {
                self.set_kbd(k as i32);
            }
            return;
        }
        let page = defs::def(&id).map(|d| d.page).unwrap_or("");
        if id == "nowPlaying" && !self.editing && (text == " " || is(Key::Return)) {
            self.message(st, Box::new(M::Media("toggle".into())));
            return;
        }
        if text == " " {
            if matches!(kind, Some(Kind::Toggle | Kind::Action)) || self.editing {
                self.act(st, &id);
            } else if !page.is_empty() {
                self.set_page(st, page, &id, true);
            }
        } else if is(Key::Return) {
            if self.editing {
                self.act(st, &id);
            } else if !page.is_empty() {
                self.set_page(st, page, &id, true);
            } else {
                self.act(st, &id);
            }
        } else if is(Key::Menu) || (shift && is(Key::F10)) {
            // (ModuleView: the Menu key opens the module's page, level with it;
            // a module with choices only: its menu at the module)
            if !page.is_empty() && !self.editing {
                self.set_page(st, page, &id, true);
            } else {
                let (x, y) = self.module_xy_of(st, &id);
                self.secondary(st, &id, x, y, false);
            }
        } else if self.editing && (is(Key::Delete) || is(Key::Backspace)) {
            let l = defs::remove(&self.layout, &id);
            self.save(st, l);
        }
    }

    fn from_shell(&mut self, st: &mut State, v: &Value) {
        if v.get("state").is_some() {
            let said = Said::from(&v["state"]);
            let avatar = said.avatar != self.said.avatar;
            self.said = said;
            self.remember(st);
            if avatar {
                self.push_avatar(st);
            }
            if self.open {
                self.want_art(st);
            }
            if self.open {
                self.rebuild(st);
                if self.page == "sound" {
                    self.push_page(st);
                }
            }
        }
        if v.get("page").is_some() {
            self.shell_page = Page::from(&v["page"]);
            if self.open && self.shell_page.name == self.page && !bridge::local(&self.page) {
                self.push_page(st);
            }
        }
        if let Some(p) = v["ccPage"].as_str() {
            if self.open {
                self.set_page(st, p, "", false);
            }
        }
        if let Some(e) = v["editing"].as_bool() {
            if self.open {
                self.set_editing(st, e, false);
            }
        }
    }
}

/// A page's name until the shell says
fn page_title(page: &str) -> &'static str {
    match page {
        "wifi" => "Wi-Fi",
        "bluetooth" => "Bluetooth",
        "sound" => "Sound",
        "mic" => "Microphone",
        "focus" => "Focus",
        "caffeine" => "Caffeine",
        "resources" => "CPU & memory",
        "sharing" => "Sharing",
        "mirroring" => "Screen mirroring",
        "cast" => "Cast",
        _ => "",
    }
}

fn block(b: &Block, first: bool, last: bool, material: bool, (caption, small): (f32, f32)) -> ui::CcBlock {
    let pic = picture(&b.picture);
    let width = if material { M3_W } else { GLASS_W } - 12.0;
    let gap = match b.kind {
        BlockKind::Note => bridge::text_height(&b.title, if b.tone == bridge::Tone::Tertiary { caption } else { small }, width),
        BlockKind::Notice => bridge::text_height(&b.status, small, width),
        _ => b.height,
    };
    let i = |n: &str| if n.is_empty() { ui::CcIc::default() } else { ic(n, material) };
    let mut options: Vec<SharedString> = b.options.iter().map(|o| o.as_str().into()).collect();
    if b.kind == BlockKind::Notice && !b.action.is_empty() {
        options = vec![b.action.as_str().into()];
    }
    let graph_w = width + 12.0;
    let (graph, graph_fill) = bridge::graph_paths(&b.graph, graph_w);
    ui::CcBlock {
        kind: b.kind.code(),
        id: b.id.as_str().into(),
        icon: i(&b.icon),
        has_pic: pic.is_some(),
        pic: pic.unwrap_or_default(),
        title: b.title.as_str().into(),
        status: b.status.as_str().into(),
        hl: b.highlighted,
        trail: i(&b.trailing),
        busy: b.busy,
        act: if b.kind == BlockKind::Notice { ui::CcIc::default() } else { i(&b.action) },
        dis: b.disabled,
        value: b.value as f32,
        tone: b.tone.code(),
        center: b.center,
        options: ModelRc::new(VecModel::from(options)),
        cur: b.current,
        flag: b.flag,
        gap,
        tw: width,
        first,
        last,
        graph: graph.into(),
        graph_fill: graph_fill.into(),
        graph_w,
    }
}

impl Part for ControlCenter {
    // (the window it keeps while closed, made ahead and left unmapped)
    fn prewarm(&mut self, st: &mut State) {
        // (asked and read before the first opening, so its tiles are in their
        // final places from the first frame; 24 Dec)
        for s in ["audio", "brightness"] {
            st.shell.want(s);
        }
        shell::ask("cc.state", json!([]));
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

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.open(st, cmd.screen.clone()),
            "close" => self.close(false),
            _ => {}
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        self.saved = defs::saved(&st.shell.cfg);
        if self.win.is_some() {
            if look {
                // (Glass and Material place the tiles apart: made again there,
                // not glided. Any other change of look keeps them)
                let was = self.win.as_ref().is_some_and(|w| w.ui.global::<ui::Theme>().get_material());
                if was != Self::material(st) {
                    self.model.set_vec(Vec::new());
                }
                if let Some(w) = &mut self.win {
                    w.glass_sent.clear();
                }
            }
            self.apply_look(st);
        }
        if self.open {
            self.rebuild(st);
            self.push_page(st);
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            w.glass_sent.clear();
        }
        self.apply_look(st);
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        if what == TypeId::of::<Players>() && self.open {
            self.want_art(st);
            self.push_footer(st);
            return;
        }
        if what == TypeId::of::<Sound>() || what == TypeId::of::<Backlight>() || what == TypeId::of::<Battery>() || what == TypeId::of::<Wifi>() || what == TypeId::of::<Bluetooth>() {
            // (a slider or the microphone may have just become usable)
            if what == TypeId::of::<Sound>() || what == TypeId::of::<Backlight>() {
                self.remember(st);
            }
            if self.open {
                let usable = |id: &str| self.usable(id, st);
                if defs::layout(&self.saved, &usable) != self.layout {
                    self.rebuild(st);
                }
            }
            self.refresh_levels(st);
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Value>() {
            Ok(v) => return self.from_shell(st, &v),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Pull>() {
            Ok(p) => return self.pulled(st, *p),
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Act(i) => {
                if let Some(id) = self.id_at(i) {
                    self.act(st, &id);
                    self.tour_changed(st, &id);
                }
            }
            M::OpenPage(i, _) => {
                if let Some(id) = self.id_at(i) {
                    if let Some(p) = defs::def(&id).map(|d| d.page).filter(|p| !p.is_empty()) {
                        self.set_page(st, p, &id, true);
                    }
                }
            }
            M::Secondary(i, x, y) => {
                if let Some(id) = self.id_at(i) {
                    // (a large tile's name: x comes negated)
                    let detail = x < 0.0;
                    self.secondary(st, &id, if detail { -x - 1.0 } else { x }, y, detail);
                }
            }
            M::Remove(i) => {
                if let Some(id) = self.id_at(i) {
                    let l = defs::remove(&self.layout, &id);
                    self.save(st, l);
                }
            }
            M::Resize(i) => {
                if let Some(id) = self.id_at(i) {
                    let l = defs::cycle(&self.layout, &id);
                    self.save(st, l);
                }
            }
            M::Drop(i, cx, cy) => {
                if let Some(id) = self.id_at(i) {
                    let (gap, cw, ch) = cell(Self::material(st));
                    if let Some(best) = defs::nearest_slot(&self.packed, cx, cy, cw, ch, gap) {
                        let target = self.packed[best].id.clone();
                        if target != id {
                            let to = self.layout.iter().position(|e| e.id == target).unwrap_or(best);
                            let l = defs::move_to(&self.layout, &id, to);
                            self.save(st, l);
                        }
                    }
                    self.rebuild(st);
                }
            }
            M::Slide(i, v) => {
                if let Some(id) = self.id_at(i) {
                    self.slide(st, &id, v);
                    self.tour_changed(st, &id);
                }
            }
            M::Press(i, down) => {
                if let (Some(id), Some(w)) = (self.id_at(i), &self.win) {
                    if down {
                        let sq = defs::squeeze(&self.packed, &id, 14.0);
                        for k in 0..self.model.row_count() {
                            let mut r = self.model.row_data(k).unwrap();
                            let (dx, dw) = self.packed.iter().position(|p| p.id == r.id.as_str()).map_or((0.0, 0.0), |p| sq[p]);
                            if (r.sq_dx, r.sq_dw) != (dx, dw) {
                                r.sq_dx = dx;
                                r.sq_dw = dw;
                                self.model.set_row_data(k, r);
                            }
                        }
                    }
                    w.ui.set_press_now(down);
                }
            }
            M::Media(w) => {
                if let Some(f) = w.strip_prefix("seek:").and_then(|f| f.parse::<f32>().ok()) {
                    self.held.set("seek", f);
                    self.push_footer(st);
                }
                let bus = st.shell.get::<Players>().and_then(|p| p.chosen()).map(|p| p.bus.clone());
                let method = match w.as_str() {
                    "previous" => Some("Previous"),
                    "next" => Some("Next"),
                    "toggle" => Some("PlayPause"),
                    _ => None,
                };
                if w == "cast" {
                    self.set_page(st, "cast", "nowPlaying", true);
                } else if let (Some(bus), Some(m)) = (bus, method) {
                    mpris::control(&bus, m);
                } else {
                    // (seeking: the shell's player knows the position)
                    shell::ask("cc.media", json!([w]));
                }
            }
            M::Avatar(path, px) => {
                let a = live::cached(&avatar_key(&path), || px.map(slint::Image::from_rgba8));
                if path == self.said.avatar {
                    if let Some(w) = &self.win {
                        w.ui.set_has_avatar(a.is_some());
                        w.ui.set_avatar_cookie(a.as_ref().and_then(cookie9).unwrap_or_default());
                        w.ui.set_avatar(a.unwrap_or_default());
                    }
                }
            }
            M::Art(url, px) => {
                if url == self.art_url {
                    self.art = px.map(slint::Image::from_rgba8);
                    self.push_footer(st);
                }
            }
            M::Add(id) => {
                let l = defs::add(&self.layout, &id);
                self.save(st, l);
            }
            M::Reset => {
                self.saved.clear();
                shell::ask("cc.layout", json!([[]]));
                self.saved = defs::DEFAULT_LAYOUT.iter().map(|s| s.to_string()).collect();
                self.rebuild(st);
            }
            M::ToggleEditing => {
                let on = !self.editing;
                self.set_editing(st, on, true);
            }
            M::Settings => {
                self.close(false);
                shell::ask("panels.openSettings", json!([]));
            }
            M::Power => {
                let out = self.win.as_ref().map(|w| w.output.clone()).unwrap_or_default();
                shell::ask("panels.show", json!(["session", out]));
            }
            M::Back => self.set_page(st, "", "", true),
            M::PageSwitch => shell::ask("cc.block", json!([self.page, "", "switch", ""])),
            M::PageRefresh => shell::ask("cc.block", json!([self.page, "", "refresh", ""])),
            M::Block(i, w, t) => self.block(st, i.max(0) as usize, &w, &t),
            M::BlockMenu(i, x, y) => {
                if let Some(b) = self.shown_page.blocks.get(i.max(0) as usize).cloned() {
                    if !b.menu.is_empty() {
                        self.show_menu(st, MenuOf::Block(self.page.clone(), b.id.clone()), b.menu.clone(), x, y);
                    }
                }
            }
            M::BlockSlide(i, v) => self.block_slide(st, i.max(0) as usize, v),
            M::MenuPick(i) => {
                if let Some((of, items)) = self.menu.take() {
                    // (its words too: the shell's menu may have changed since)
                    if let Some(m) = items.get(i.max(0) as usize).filter(|m| !m.separator) {
                        match of {
                            MenuOf::Module(id) => shell::ask("cc.pick", json!(["", id, i, m.text])),
                            MenuOf::Block(page, id) => shell::ask("cc.pick", json!([page, id, i, m.text])),
                        }
                    }
                }
                self.hide_menu();
            }
            M::MenuClose => self.hide_menu(),
            M::Dismissed => self.close(true),
            M::Key(t, shift) => self.key(st, &t, shift),
            M::Closed => self.closed(st),
        }
    }

    fn keyboard_left(&mut self, _st: &mut State, s: &Rc<Surface>) {
        if self.open && self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.close(true);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let was = self.open;
            self.close(was);
            let w = self.win.take().unwrap();
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            let name = s.output.clone();
            self.output_removed(st, &name);
        }
    }

    /// The menu bar strip stays the bar's; Glass's shapes (the panel, or
    /// each control's chip; the page's popover); the accessibility tree
    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let material = Self::material(st);
        let bare = !material && defs::bare(&st.shell.cfg);
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !w.surface.mapped.get() {
            return;
        }
        let hover = self.open && w.ui.get_page_hover();
        if hover != self.page_hover {
            self.page_hover = hover;
            shell::ask("cc.hover", json!([hover]));
        }
        let size = w.surface.logical_size();
        if self.open && size != w.region && size.0 > 0 {
            st.set_input_region(&w.surface, Some(&[(0, 30, size.0 as i32, size.1 as i32 - 30)]));
            w.region = size;
        } else if !self.open && w.region != (0, 0) {
            // (input passes through while it fades, as the QML's mask; 24 Dec)
            st.set_input_region(&w.surface, Some(&[]));
            w.region = (0, 0);
        }
        if !st.shell.plugin || material {
            return;
        }
        let ui = &w.ui;
        let look = &st.shell.look;
        let whole = ui.get_panel_opacity();
        // (the controls: they stay behind a page or a menu, whole, their edges
        // softer as the picture over them blurs)
        let o = whole;
        let behind = ui.get_behind();
        let (px, py, pw, ph) = (ui.get_panel_x(), ui.get_panel_y(), ui.get_panel_w(), ui.get_panel_h());
        // (it grows out of its bar item: everything on it scales about that
        // point; first a piece's own part in the stagger (`coming`), about a point
        // `rise` under its middle, as in the ui)
        let (s, ox) = (ui.get_panel_scale(), ui.get_panel_ox());
        let on_panel = |x: f32, y: f32, w: f32, h: f32| theme::grown(x, y, w, h, s, px + ox - x, py - y);
        let t = ui.global::<ui::Theme>();
        let (from, clock) = (t.get_cascade_from(), ui.get_clock());
        let rise = t.get_cascade_rise() / (1.0 - from);
        let coming = |n: usize| from + (1.0 - from) * t.invoke_cascade(clock, n as i32);
        let mut shapes = Vec::new();
        if o > 0.002 {
            if !bare {
                let (x, y, w, h) = on_panel(px, py, pw, ph);
                shapes.push(theme::glass_shape(look, x, y, w, h, (36.0 + PAD) * s, o, 1.0));
            } else {
                let editing = ui.get_editing();
                let gx = px + PAD + if editing { 260.0 + 16.0 + 2.0 * PAD } else { 0.0 };
                let gy = py + PAD;
                // (the grid scrolls on a short screen: each chip where it's drawn,
                // fading out as it goes under the view's edges; #359)
                let (scroll, view) = (ui.get_grid_scroll(), ui.get_grid_view());
                let tiles = w.tiles.borrow();
                for k in 0..self.model.row_count() {
                    let r = self.model.row_data(k).unwrap();
                    let kind = defs::def(&r.id).map_or(Kind::Action, |d| d.kind);
                    // (where it's drawn now: dragged, gliding to its place, pressed)
                    let [tx, ty, tw, th, own] = tiles.get(k).copied().flatten().unwrap_or([r.x, r.y, r.w, r.h, 1.0]);
                    let rad = chip_radius(kind, r.cols as u8, r.rows as u8, tw, th);
                    let y = ty - scroll;
                    let fade = grid_fade(y, th, view);
                    if fade <= 0.0 {
                        continue;
                    }
                    // (while a page is open the other controls fade, but their
                    // glass stays whole: at 40% it lost its blur and what's
                    // behind showed through sharp)
                    let c = coming(r.order as usize);
                    let (x, y, w, h) = theme::grown(gx + tx, gy + y, tw, th, own, tw / 2.0, th / 2.0);
                    let (x, y, w, h) = theme::grown(x, y, w, h, c, w / 2.0, h / 2.0 + rise);
                    let (x, y, w, h) = on_panel(x, y, w, h);
                    shapes.push(set_back(theme::shadow_margin(theme::glass_shape(look, x, y, w, h, rad * own * c * s, o * fade, 1.0), 12.0), behind));
                }
                let fy = gy + ui.get_footer_y();
                // (the footer comes in as one piece, last)
                let c = coming(self.model.row_count());
                let foot = |x: f32, w: f32| {
                    let (x, y, w, h) = theme::grown(x, fy, w, 40.0, c, gx + GLASS_W / 2.0 - x, 20.0 + 0.5 * rise);
                    let (x, y, w, h) = on_panel(x, y, w, h);
                    set_back(theme::shadow_margin(theme::glass_shape(look, x, y, w, h, 20.0 * c * s, o, 1.0), 12.0), behind)
                };
                // (the battery first: no picture of you there since 16 Nov)
                if ui.get_battery() {
                    shapes.push(foot(gx, ui.get_battery_w()));
                }
                // (as wide as it's drawn: a guess put the glass 12 px beside
                // the buttons while editing)
                let done = ui.get_done_w();
                let mut x = gx + GLASS_W - done;
                shapes.push(foot(x, done));
                for _ in 0..2 {
                    x -= 48.0;
                    shapes.push(foot(x, 40.0));
                }
                if editing {
                    let (x, y, w, h) = on_panel(px, py, 260.0 + 2.0 * PAD, ui.get_gallery_h() + 2.0 * PAD);
                    shapes.push(theme::shadow_margin(theme::glass_shape(look, x, y, w, h, (36.0 + PAD) * s, o, 1.0), 16.0));
                }
            }
        }
        // (the page, on its way out of its control or back into it)
        if whole > 0.002 && ui.get_sub_shown() > 0.01 {
            shapes.push(theme::glass_shape(look, ui.get_sub_dx(), ui.get_sub_dy(), ui.get_sub_dw(), ui.get_sub_dh(), ui.get_sub_dr(), ui.get_sub_opacity(), 1.0));
        }
        // a control's menu (the Sharing tile's, a device's…): glass too
        if whole > 0.002 && ui.get_menu_go() > 0.01 && ui.get_menu_gw() > 0.0 {
            let (x, y, w, h) = (ui.get_menu_gx(), ui.get_menu_gy(), ui.get_menu_gw(), ui.get_menu_gh());
            shapes.push(theme::shadow_margin(theme::glass_shape(look, x, y, w, h, ui.get_menu_gr() + 2.0, whole * ui.get_menu_go(), 0.35), 16.0));
        }
        let key = tessera_core::theme::glass_key(&shapes);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, &shapes);
            w.glass_sent = key;
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    fn stats(&self) {
        if let Some(w) = &self.win {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report(NAME));
        }
    }

    fn quit(&mut self, _: &mut State) {
        if let Some(w) = &self.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

/// The page's header switch as a keyboard stop (`pkbd`)
const SWITCH_STOP: i32 = -2;

/// Where the keys stop on a page (#351): the header's switch, then each
/// row, segmented control, slider, app (its mute button) and notice with a
/// fix that isn't disabled, and each button of a row of buttons; as
/// (block, button), block SWITCH_STOP for the switch
fn page_stops(p: &Page) -> Vec<(i32, i32)> {
    let mut v = Vec::new();
    if p.switch {
        v.push((SWITCH_STOP, 0));
    }
    for (i, b) in p.blocks.iter().enumerate().filter(|(_, b)| !b.disabled) {
        match b.kind {
            BlockKind::Row | BlockKind::Seg | BlockKind::Slider | BlockKind::App => v.push((i as i32, 0)),
            BlockKind::Notice if !b.action.is_empty() => v.push((i as i32, 0)),
            BlockKind::Buttons => v.extend((0..b.options.len() as i32).map(|k| (i as i32, k))),
            _ => {}
        }
    }
    v
}

/// What Left/Right (`d` -1 or 1) do on a page's stop
#[derive(Debug, PartialEq)]
enum Nudge {
    /// a segmented control: choose this one
    Seg(i32),
    /// a slider: this level (5 % on from `level`)
    Slide(f32),
    /// a row of buttons: the keyboard on this one
    Button(i32),
}

fn page_nudge(b: &Block, sub: i32, level: f32, d: i32) -> Option<Nudge> {
    match b.kind {
        BlockKind::Seg => {
            let c = (b.current + d).clamp(0, (b.options.len() as i32 - 1).max(0));
            (!b.options.is_empty() && c != b.current).then_some(Nudge::Seg(c))
        }
        BlockKind::Slider => {
            let v = ((level + 0.05 * d as f32) * 100.0).round() / 100.0;
            let v = v.clamp(0.0, 1.0);
            ((v - level).abs() > 1e-4).then_some(Nudge::Slide(v))
        }
        BlockKind::Buttons => {
            let s = (sub + d).clamp(0, (b.options.len() as i32 - 1).max(0));
            (s != sub).then_some(Nudge::Button(s))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_stays_on_its_control_when_others_come_and_go() {
        let ids = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        // (one above it went, one came at the end)
        assert_eq!(keep_kbd(2, &ids("abc"), &ids("bc"), 3), 1);
        assert_eq!(keep_kbd(0, &ids("abc"), &ids("abcd"), 3), 0);
        // (its own went: the one in its place)
        assert_eq!(keep_kbd(2, &ids("abc"), &ids("ab"), 3), 1);
        // (Power, in the footer)
        assert_eq!(keep_kbd(4, &ids("abc"), &ids("ab"), 3), 3);
        assert_eq!(keep_kbd(5, &ids("abc"), &ids("abcd"), 1), 4);
        // (nowhere yet)
        assert_eq!(keep_kbd(-1, &ids("abc"), &ids("ab"), 3), -1);
    }

    #[test]
    fn a_control_behind_a_page_keeps_its_glass_and_loses_its_sharp_edge() {
        let one = [1.0; 21];
        assert_eq!(super::set_back(one, 0.0), one);
        let back = super::set_back(one, 1.0);
        // (where it is, its corner, frost, tint and opacity stay)
        for i in [0, 1, 2, 3, 4, 9, 12, 15, 17] {
            assert_eq!(back[i], 1.0, "{i}");
        }
        assert!(back[11] < 0.4 && back[6] < 0.4 && back[10] == 0.0);
        // (a spring's overshoot changes nothing more)
        assert_eq!(super::set_back(one, 1.2), back);
    }

    #[test]
    fn a_page_s_keys_stop_on_its_switch_sliders_choices_and_buttons() {
        let blk = |kind: BlockKind| Block { kind, ..Default::default() };
        let page = Page {
            switch: true,
            blocks: vec![
                blk(BlockKind::Head),
                blk(BlockKind::Row),
                Block { disabled: true, ..blk(BlockKind::Row) },
                blk(BlockKind::Slider),
                Block { options: vec!["Off".into(), "On".into()], ..blk(BlockKind::Seg) },
                blk(BlockKind::Note),
                blk(BlockKind::App),
                blk(BlockKind::Notice),
                Block { action: "Fix".into(), ..blk(BlockKind::Notice) },
                Block { options: vec!["Cancel".into(), "Join".into()], ..blk(BlockKind::Buttons) },
            ],
            ..Default::default()
        };
        assert_eq!(page_stops(&page), vec![(SWITCH_STOP, 0), (1, 0), (3, 0), (4, 0), (6, 0), (8, 0), (9, 0), (9, 1)]);
        assert!(page_stops(&Page::default()).is_empty());
    }

    #[test]
    fn left_and_right_change_the_stop_the_keyboard_is_on() {
        let seg = Block { kind: BlockKind::Seg, options: vec!["A".into(), "B".into(), "C".into()], current: 1, ..Default::default() };
        assert_eq!(page_nudge(&seg, 0, 0.0, 1), Some(Nudge::Seg(2)));
        assert_eq!(page_nudge(&seg, 0, 0.0, -1), Some(Nudge::Seg(0)));
        let last = Block { current: 2, ..seg.clone() };
        assert_eq!(page_nudge(&last, 0, 0.0, 1), None);
        let slider = Block { kind: BlockKind::Slider, ..Default::default() };
        assert_eq!(page_nudge(&slider, 0, 0.5, 1), Some(Nudge::Slide(0.55)));
        assert_eq!(page_nudge(&slider, 0, 0.5, -1), Some(Nudge::Slide(0.45)));
        assert_eq!(page_nudge(&slider, 0, 0.98, 1), Some(Nudge::Slide(1.0)));
        assert_eq!(page_nudge(&slider, 0, 1.0, 1), None);
        assert_eq!(page_nudge(&slider, 0, 0.0, -1), None);
        let btns = Block { kind: BlockKind::Buttons, options: vec!["Cancel".into(), "Join".into()], ..Default::default() };
        assert_eq!(page_nudge(&btns, 0, 0.0, 1), Some(Nudge::Button(1)));
        assert_eq!(page_nudge(&btns, 1, 0.0, 1), None);
        assert_eq!(page_nudge(&Block::default(), 0, 0.0, 1), None);
    }

    #[test]
    fn a_scrolled_grids_chips_fade_at_its_edges() {
        assert_eq!(grid_fade(0.0, 70.0, 300.0), 1.0);
        assert_eq!(grid_fade(230.0, 70.0, 300.0), 1.0);
        // half of 16 px under the top, or the foot: half
        assert_eq!(grid_fade(-8.0, 70.0, 300.0), 0.5);
        assert_eq!(grid_fade(238.0, 70.0, 300.0), 0.5);
        // scrolled away: none
        assert_eq!(grid_fade(-80.0, 70.0, 300.0), 0.0);
        assert_eq!(grid_fade(310.0, 70.0, 300.0), 0.0);
    }

    #[test]
    fn the_battery_tile_says_held_at_the_limit() {
        let b = Battery { present: true, percent: 80.0, charging: true, state: 5, time_to_empty: 0, time_to_full: 0, plugged: true, limit: Some(80) };
        assert_eq!((b.charge_words(), battery_icon(b.charge(), b.percent)), ("Plugged in, not charging", "plug"));
        let full = Battery { state: 4, percent: 100.0, limit: None, ..b.clone() };
        assert_eq!((full.charge_words(), battery_icon(full.charge(), full.percent)), ("Fully charged", "plug"));
        let ch = Battery { state: 1, percent: 50.0, ..b.clone() };
        assert_eq!((ch.charge_words(), battery_icon(ch.charge(), ch.percent)), ("Charging", "battery-charging"));
        let off = Battery { state: 2, percent: 15.0, plugged: false, charging: false, ..b.clone() };
        assert_eq!((off.charge_words(), battery_icon(off.charge(), off.percent)), ("On battery", "battery-low"));
        // every icon is one the glyph map knows
        for n in ["battery-charging", "plug", "battery-low", "battery-high"] {
            assert!(!tessera_core::icons::glyph(n).is_empty(), "{n}");
        }
    }

    #[test]
    fn a_new_account_picture_over_the_same_file_is_a_new_key() {
        assert_eq!(avatar_key(""), "");
        let dir = std::env::temp_dir().join(format!("tessera-cc-avatar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let face = dir.join("face");
        std::fs::write(&face, b"one").unwrap();
        let f = std::fs::File::options().write(true).open(&face).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000)).unwrap();
        let p = face.to_string_lossy().to_string();
        let a = avatar_key(&p);
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_000)).unwrap();
        drop(f);
        let b = avatar_key(&p);
        assert!(a.starts_with(&p) && b.starts_with(&p));
        assert_ne!(a, b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn places_in_both_looks() {
        let p = Placed { id: "wifi".into(), w: 2, h: 1, col: 0, row: 0 };
        assert_eq!(place(&p, false), (0.0, 0.0, 155.0, 72.5));
        assert_eq!(place(&p, true), (0.0, 0.0, 180.0, 72.0));
        let p = Placed { id: "display".into(), w: 1, h: 2, col: 3, row: 1 };
        assert_eq!(place(&p, false), (247.5, 82.5, 72.5, 155.0));
        assert_eq!(place(&p, true), (282.0, 80.0, 86.0, 152.0));
        assert_eq!(grid_height(7, false), 7.0 * 72.5 + 60.0);
        assert_eq!(grid_height(0, true), 0.0);
    }

    #[test]
    fn chips_round_as_the_modules() {
        assert_eq!(chip_radius(Kind::Toggle, 1, 1, 72.5, 72.5), 36.25);
        assert_eq!(chip_radius(Kind::Toggle, 2, 1, 155.0, 72.5), 36.25);
        assert_eq!(chip_radius(Kind::Media, 2, 2, 155.0, 155.0), 36.25);
        assert_eq!(chip_radius(Kind::Slider, 4, 1, 320.0, 72.5), 36.25);
        assert_eq!(chip_radius(Kind::Info, 2, 2, 155.0, 155.0), 36.25);
    }

    #[test]
    fn accents_on_white_and_on_the_panel() {
        let blue = slint::Color::from_rgb_u8(0x0a, 0x84, 0xff);
        assert_eq!(accent_on_white(blue), blue);
        let yellow = slint::Color::from_rgb_u8(0xff, 0xd6, 0x0a);
        assert_eq!(accent_on_white(yellow), slint::Color::from_rgb_u8(0x1c, 0x1c, 0x1e));
        assert_eq!(accent_ink(yellow, false), slint::Color::from_rgb_u8(0x1c, 0x1c, 0x1e));
        let deep = slint::Color::from_rgb_u8(0x30, 0x30, 0xa0);
        assert!(theme::contrast_ratio(accent_ink(deep, true), slint::Color::from_rgb_u8(0x1e, 0x1e, 0x21)) >= 4.5);
    }

    #[test]
    fn keys_and_volume_icons() {
        let k = |key: Key| SharedString::from(key).to_string();
        assert!(handles(&k(Key::Escape)) && handles(" ") && handles(&k(Key::Tab)));
        assert!(!handles("a"));
        assert_eq!(volume_icon(0.5, true), "speaker-x");
        assert_eq!(volume_icon(0.2, false), "speaker-none");
        assert_eq!(volume_icon(0.9, false), "speaker-high");
    }
}

/// The art cut into Material's nine-sided cookie (MaterialShape "cookie9"):
/// 144 px, centre-cropped, the edge r(θ) = R (0.92 + 0.08 cos 9θ), smoothed
/// over a pixel; transparent outside
pub fn cookie9(img: &slint::Image) -> Option<slint::Image> {
    let src = img.to_rgba8()?;
    let (w, h) = (src.width() as f32, src.height() as f32);
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let n = 144usize;
    let side = w.min(h);
    let (ox, oy) = ((w - side) / 2.0, (h - side) / 2.0);
    let px = src.as_slice();
    let sw = src.width() as usize;
    let mut out = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(n as u32, n as u32);
    let o = out.make_mut_slice();
    let c = n as f32 / 2.0;
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let r = (dx * dx + dy * dy).sqrt();
            let edge = c * (0.92 + 0.08 * (9.0 * dy.atan2(dx)).cos());
            let a = (edge - r + 0.5).clamp(0.0, 1.0);
            let sx = (ox + (x as f32 + 0.5) / n as f32 * side) as usize;
            let sy = (oy + (y as f32 + 0.5) / n as f32 * side) as usize;
            let mut p = px[sy.min(src.height() as usize - 1) * sw + sx.min(sw - 1)];
            p.a = (p.a as f32 * a) as u8;
            o[y * n + x] = p;
        }
    }
    Some(slint::Image::from_rgba8(out))
}

/// The displays the shell can set the brightness of (DDC monitors): id and
/// level, from its displays list
fn external_displays(st: &State) -> Vec<(String, f64)> {
    let shell = st.shell.get::<tessera_core::services::bridge::ShellState>().cloned().unwrap_or_default();
    shell
        .get("displays")
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|d| !d["builtIn"].as_bool().unwrap_or(false))
                .filter_map(|d| Some((d["id"].as_str().filter(|i| !i.is_empty())?.to_string(), d["value"].as_f64().unwrap_or(0.5))))
                .collect()
        })
        .unwrap_or_default()
}
