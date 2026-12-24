//! The menu bar's status menus (rust.surfaces: statusmenus): Bluetooth,
//! Sound, privacy ("In use"), battery, resources and weather, and Now
//! Playing, each a popover under its menu bar item. Compare
//! shell/modules/menubar/StatusMenus.qml (StatusMenu: a glass Popover with
//! lens 0.35, autoClose 5000, `targetX: Panels.anchorX - 20`, `width_`) and
//! shell/modules/menubar/NowPlaying.qml (320 wide, `Panels.anchorX - 120`).
//! The Wi-Fi menu is the network surface's.
//!
//! One surface, seven panels: Panels names the open one ("bluetoothMenu",
//! "soundMenu", "privacyMenu", "batteryMenu", "resourcesMenu",
//! "weatherMenu", "nowPlaying"); its `open` command carries `panel` and
//! `anchorX` (the host's panels.rs and RustUi.qml's follow), and a click
//! outside, Escape or 5 s without the pointer close it (`closed`).
//!
//! What it shows:
//! - Bluetooth: the Control Center's Bluetooth page (its PageView and
//!   blocks), from services::bluez and the shell's Backends state; a row
//!   connects, disconnects or pairs (bluetoothctl), right-click for its menu.
//! - Sound: the Sound slider, then the Control Center's Sound page without
//!   its title (outputs, the card-switching outputs, apps, the microphone
//!   when Settings says), from services::audio.
//! - Battery: services::status' battery; its health (BatteryHealth), the
//!   energy mode (Power, power-profiles-daemon, or who manages power).
//! - Privacy: Privacy's apps and shared screens; Stop sharing; Stop (an
//!   app's microphone) and Quit (an app on the microphone or camera).
//! - Resources: Resources' CPU, memory and swap.
//! - Weather: services::weather.
//! - Now Playing: services::mpris; the player Media shows (`media.bus`), the
//!   others to switch to.
//! What only the shell knows reaches it as `{"to":"statusmenus", "health":…,
//! "power":…, "privacy":…, "resources":…, "profiles":…, "btPictures":…}`
//! (host/system's StatusMenusFeed; beside the QML shell,
//! modules/menubar/StatusMenusFeed.qml), and what it asks goes there:
//! `shell::ask("statusmenus", [what, …])`: stopSharing, mode <profile>,
//! profile <i> (Sound's card-switching outputs), btFix, pin <bus>.
//!
//! Differences from the QML:
//! - Material's album art rounds into a circle while it plays (Slint can't
//!   clip a picture to the cookie shape); its play button morphs between a
//!   circle and a rounded square without MaterialShape's spring.
//! - Battery health reads only the kernel's numbers (BatteryHealth), not
//!   UPower's health percentage; without a battery the menu says so.
//! - The keyboard: Escape closes (a device's menu first); no Tab chain.
//! - Wrapped text gets an estimated height (Slint measures wrapped text in a
//!   layout as one line); no tabular figures.
//! - Now Playing seeks whenever the track has a length (core's mpris reading
//!   has no CanSeek).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod model;

use model::BtAct;
use serde_json::{json, Value};
use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, SharedString};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::{Any, TypeId};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tessera_controlcenter::bridge::{self, Block, BlockKind, Page, Profile, Tone};
use tessera_controlcenter::live;
use tessera_core::rows::Rows;
use tessera_core::services::appmix;
use tessera_core::services::audio::{self, Cmd, Sound};
use tessera_core::services::bluez::Bluetooth;
use tessera_core::services::bridge::ShellState;
use tessera_core::services::hypr::Glass;
use tessera_core::services::mpris::{self, Player, Players};
use tessera_core::services::status::Battery;
use tessera_core::services::weather::Weather;
use tessera_core::shell::{self, Command, Part};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};

const NAME: &str = "statusmenus";
pub const NS: &str = "tessera:statusmenu";
/// Popover.qml's autoClose for the status menus
const AUTO_CLOSE_MS: u64 = 5000;

enum M {
    Escape,
    Hovered(bool),
    AutoClose,
    Dismissed,
    /// a click on the bar's strip: it goes on to the bar (Popover's barItemAt)
    BarClick(f32, f32),
    Closed,
    PageToggled,
    PageRefreshed,
    PageBlock(i32, String),
    PageMenu(i32, f32, f32),
    SoundBlock(i32, String),
    SoundSlide(i32, f32),
    Volume(f32),
    Mode(i32),
    StopSharing,
    /// the privacy menu's Stop: an app's microphone
    UseStop(String),
    /// the privacy menu's Quit: (resource, app)
    UseQuit(String, String),
    PowerSettings,
    /// the weather menu's "Full forecast…"
    WeatherDetails,
    Np(String),
    Seek(f32),
    Pick(i32),
    MenuPick(i32),
    MenuClose,
    /// a Bluetooth action ended: the device, and why it failed
    BtDone(String, Result<(), String>),
    /// the playing track's position (seconds), read
    Position(String, f64),
    /// a picture for an art address
    Art(String, Option<std::path::PathBuf>),
    Tick,
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::StatusMenus,
    a11y: Option<tessera_core::a11y::A11y>,
    glass_sent: String,
    region: (u32, u32),
}

#[derive(Default)]
pub struct StatusMenus {
    win: Option<Win>,
    open: bool,
    /// the open menu (Panels' name)
    panel: String,
    anchor_x: f32,
    hovered: bool,
    /// a device's menu: its address and entries
    menu: Option<(String, Vec<Option<(&'static str, BtAct, bool)>>)>,
    bt_busy: HashSet<String>,
    /// why each device's last action failed (its row says)
    bt_failed: tessera_core::services::bluez::Failures,
    /// the privacy row whose Quit was pressed once (resource, app): it reads
    /// "Quit?" and a second press ends the app (a browser ends whole, with
    /// whatever isn't saved in it); closing the menu forgets it
    quit_armed: Option<(String, String)>,
    /// what the shell's feed said last (health, power, privacy, resources, profiles, btPictures)
    feed: Value,
    shown_bt: Page,
    shown_sound: Page,
    /// Sound: the app whose outputs are listed under it ("" none)
    mix_pick: String,
    /// the Bluetooth and Sound menus' rows, changed in place (a slider being
    /// dragged keeps its row; tessera_controlcenter::live)
    page_rows: Rows<ui::CcBlock>,
    sound_rows: Rows<ui::CcBlock>,
    /// levels just set with a slider, shown at once (live::Held)
    held: live::Held,
    /// Now Playing: the player picked here (until the shell says `media.bus`)
    pinned: String,
    /// the position (seconds) when read, and when
    position: (String, f64, Option<Instant>),
    /// the player Now Playing last saw, whether it played, and its song (a
    /// resume counts on from the resume, not from the reading before the
    /// pause; another song starts at 0: mpris::follow_playhead)
    np_seen: Option<(String, bool, String)>,
    art: (String, Option<slint::Image>),
    /// the art cut into Material's nine-sided cookie (made once per picture)
    cookie: (String, Option<slint::Image>),
    /// Now Playing's other players, changed in place
    others: tessera_core::rows::Rows<SharedString>,
    /// "In use" and Resources' bars, changed in place: a Stop or Quit under
    /// the pointer stays, a bar glides to its new level
    uses: Rows<ui::SmUse>,
    bars: Rows<ui::SmBar>,
    timer: slint::Timer,
    tick: slint::Timer,
    sender: Option<Rc<dyn Fn(Box<dyn Any + Send>)>>,
}

fn ic(name: &str, material: bool) -> ui::CcIc {
    if name.is_empty() {
        return ui::CcIc::default();
    }
    let (t, s) = tessera_controlcenter::icons::glyph(name, material);
    ui::CcIc { t: t.into(), s }
}

/// The Control Center's glyphs, for its page and blocks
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

fn sm_glyphs() -> ui::SmGlyphs {
    let g = |n: &str| SharedString::from(tessera_core::icons::glyph(n));
    ui::SmGlyphs { notes: g("music-notes"), prev: g("skip-back"), next: g("skip-forward"), play: g("play"), pause: g("pause") }
}

/// A Control Center block in this window's Slint (as its lib.rs `block`)
fn block(b: &Block, first: bool, last: bool, material: bool, (caption, small): (f32, f32), width: f32) -> ui::CcBlock {
    let pic = tessera_controlcenter::picture(&b.picture);
    let gap = match b.kind {
        BlockKind::Note => bridge::text_height(&b.title, if b.tone == Tone::Tertiary { caption } else { small }, width - 12.0),
        BlockKind::Notice => bridge::text_height(&b.status, small, width - 12.0),
        _ => b.height,
    };
    let mut options: Vec<SharedString> = b.options.iter().map(|o| o.as_str().into()).collect();
    if b.kind == BlockKind::Notice && !b.action.is_empty() {
        options = vec![b.action.as_str().into()];
    }
    let (graph, graph_fill) = bridge::graph_paths(&b.graph, width);
    ui::CcBlock {
        kind: b.kind.code(),
        id: b.id.as_str().into(),
        icon: ic(&b.icon, material),
        has_pic: pic.is_some(),
        pic: pic.unwrap_or_default(),
        title: b.title.as_str().into(),
        status: b.status.as_str().into(),
        hl: b.highlighted,
        trail: ic(&b.trailing, material),
        busy: b.busy,
        act: if b.kind == BlockKind::Notice { ui::CcIc::default() } else { ic(&b.action, material) },
        dis: b.disabled,
        value: b.value as f32,
        tone: b.tone.code(),
        center: b.center,
        options: tessera_core::rows::shared(options),
        cur: b.current,
        flag: b.flag,
        gap,
        tw: width - 12.0,
        first,
        last,
        graph: graph.into(),
        graph_fill: graph_fill.into(),
        graph_w: width,
    }
}

fn blocks(p: &Page, material: bool, fonts: (f32, f32), width: f32) -> Vec<ui::CcBlock> {
    let groups = bridge::groups(&p.blocks);
    p.blocks.iter().zip(groups).map(|(b, (first, last))| block(b, first, last, material, fonts, width)).collect()
}

/// A menu's blocks into its rows, in place (matched by id)
fn set_blocks(rows: &Rows<ui::CcBlock>, new: Vec<ui::CcBlock>) {
    live::set_blocks_of(rows, new, |b| live::key_of(b.kind, &b.id, &b.title), |b| b.options.clone(), |b, o| b.options = o);
}

fn hex(c: u32) -> slint::Color {
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// (the same model for the same contents: the rows stay as they are)
fn model<T: Clone + PartialEq + 'static>(v: Vec<T>) -> ModelRc<T> {
    tessera_core::rows::shared(v)
}

/// Quit asks twice: the first press arms that row, a second press on the
/// same row confirms (and disarms); a press on another row arms that one
fn quit_confirmed(armed: &mut Option<(String, String)>, res: &str, app: &str) -> bool {
    if armed.as_ref().is_some_and(|(r, a)| r == res && a == app) {
        *armed = None;
        true
    } else {
        *armed = Some((res.to_string(), app.to_string()));
        false
    }
}

impl StatusMenus {
    /// The bar item the panel grows out of, or goes back into (Anchored); None: the plain pop
    fn set_from(ui: &ui::StatusMenus, i: Option<tessera_core::surfaces::anchors::Item>) {
        let i = i.unwrap_or_default();
        ui.set_from_x(i.x);
        ui.set_from_y(i.y);
        ui.set_from_w(i.w);
        ui.set_from_h(i.h);
        ui.set_from_r(i.r);
    }

    fn material(st: &State) -> bool {
        st.shell.look.material
    }

    fn window(&mut self, st: &mut State, output: &str) -> bool {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.win.take().unwrap();
            Glass::clear_now(&w.output, NS);
            // (hidden first: Slint keeps a shown window, and with it the layer, alive)
            let _ = w.ui.hide();
            w.surface.hide();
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
        let ui = ui::StatusMenus::new().expect("StatusMenus");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
        let to = st.shell.sender(NAME);
        {
            let to = to.clone();
            ui.on_key(move |text, _shift| {
                let esc = text == SharedString::from(Key::Escape);
                if esc {
                    to(Box::new(M::Escape));
                }
                esc
            });
        }
        macro_rules! on {
            ($set:ident, |$($a:ident),*| $m:expr) => {{
                let to = to.clone();
                ui.$set(move |$($a),*| to(Box::new($m)));
            }};
        }
        on!(on_hovered, |h| M::Hovered(h));
        on!(on_dismissed, | | M::Dismissed);
        on!(on_bar_click, |x, y| M::BarClick(x, y));
        on!(on_closed, | | M::Closed);
        on!(on_page_toggled, | | M::PageToggled);
        on!(on_page_refreshed, | | M::PageRefreshed);
        on!(on_page_block, |i, w, _t| M::PageBlock(i, w.to_string()));
        on!(on_page_menu, |i, x, y| M::PageMenu(i, x, y));
        on!(on_sound_block, |i, w, _t| M::SoundBlock(i, w.to_string()));
        on!(on_sound_slide, |i, v| M::SoundSlide(i, v));
        on!(on_volume, |v| M::Volume(v));
        ui.set_page_blocks(self.page_rows.model());
        ui.set_sound_blocks(self.sound_rows.model());
        on!(on_mode, |i| M::Mode(i));
        on!(on_stop_sharing, | | M::StopSharing);
        on!(on_use_stop, |a| M::UseStop(a.to_string()));
        on!(on_use_quit, |r, a| M::UseQuit(r.to_string(), a.to_string()));
        on!(on_power_settings, | | M::PowerSettings);
        on!(on_weather_details, | | M::WeatherDetails);
        on!(on_np_do, |w| M::Np(w.to_string()));
        on!(on_np_seek, |v| M::Seek(v));
        on!(on_np_pick, |i| M::Pick(i));
        on!(on_menu_pick, |j| M::MenuPick(j));
        on!(on_menu_close, | | M::MenuClose);
        ui.set_sg(sm_glyphs());
        ui.set_others(self.others.model());
        ui.set_in_use(self.uses.model());
        ui.set_bars(self.bars.model());
        ui.show().expect("show status menu");
        let a11y = tessera_core::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: output.into(), surface, ui, a11y, glass_sent: String::new(), region: (0, 0) });
        self.apply_look(st);
        true
    }

    fn apply_look(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let m = Self::material(st);
        ui.set_g(glyphs(m));
        let t = ui.global::<ui::Theme>();
        ui.set_accent_glyph(if m { t.get_m3_on_primary() } else { tessera_controlcenter::accent_on_white(t.get_accent()) });
    }

    fn open(&mut self, st: &mut State, screen: Option<String>, args: &Value) {
        // Which menu, and under which item (said with the command; else the shell's state)
        let state = st.shell.get::<ShellState>().cloned().unwrap_or_default();
        let panel = args["panel"].as_str().map(str::to_string).unwrap_or_else(|| state.str("open").to_string());
        let Some((panel, cw, off)) = model::panel(&panel) else { return };
        let given = args["anchorX"].as_f64().or_else(|| state.get("panels.anchorX").as_f64()).unwrap_or(0.0) as f32;
        let output = screen.filter(|s| !s.is_empty()).or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        // (no x, by a shortcut or a command: under its own bar item, else
        // right-aligned under the status area; it was the top-left corner)
        self.anchor_x = tessera_core::surfaces::anchors::place(given, &output, panel);
        let again = self.open && self.panel == panel && self.win.as_ref().is_some_and(|w| w.output == output);
        if !self.window(st, &output) {
            return;
        }
        for s in ["audio", "status", "bluez", "mpris", "weather"] {
            st.shell.want(s);
        }
        if again {
            return;
        }
        let first = !self.open;
        self.open = true;
        self.panel = panel.to_string();
        self.menu = None;
        if first {
            self.hovered = false;
        }
        if panel == "bluetoothMenu" && st.shell.get::<Bluetooth>().is_some_and(|b| b.powered) {
            // (scanning while it shows, as BluetoothPage does; none while a
            // device pairs or connects: bluez::busy)
            tessera_core::services::bluez::scan("statusmenus", 8);
        }
        if panel == "nowPlaying" {
            self.position.2 = None;
            self.read_position(st);
        }
        let w = self.win.as_mut().unwrap();
        w.region = (0, 0);
        w.ui.set_panel(panel.into());
        w.ui.set_cw(cw);
        w.ui.set_off(off);
        w.ui.set_anchor_x(self.anchor_x);
        Self::set_from(&w.ui, tessera_core::surfaces::anchors::clicked(given, &output, panel));
        w.ui.set_menu_open(false);
        // (open on another item: the panel moves over to this one, its rows new)
        if !first || w.ui.get_openness() > 0.5 {
            w.ui.set_swapped(true);
            w.ui.set_rising(false);
            // (read, or it never was at 0)
            let _ = w.ui.get_clock();
            w.ui.set_rising(true);
        }
        self.push(st);
        let w = self.win.as_ref().unwrap();
        if first {
            w.surface.layer.set_keyboard_interactivity(tessera_core::outside::POPOVER_KEYS);
            w.surface.show(0, 0);
            w.ui.invoke_focus_keys();
            // (read once while still closed, or a window just made has nothing to grow from)
            let _ = w.ui.get_openness();
            w.ui.set_shown(true);
        }
        if let Some(tx) = self.sender.clone() {
            self.tick.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || tx(Box::new(M::Tick)));
        }
        // (another menu: its own 5 s, as each QML popover has its own timer)
        self.timer.stop();
        self.hold();
    }

    fn close(&mut self, st: &mut State, tell: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        self.quit_armed = None;
        self.menu = None;
        self.timer.stop();
        self.tick.stop();
        if let Some(w) = &self.win {
            // (into its item where that is now; on its way out still: where it came from)
            if w.ui.get_from_w() > 0.0 && w.ui.get_openness() > 0.98 {
                Self::set_from(&w.ui, tessera_core::surfaces::anchors::item(&w.output, &self.panel));
            }
            w.ui.set_shown(false);
            w.ui.set_menu_open(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.layer.commit();
            // (input passes through while it fades, as the QML's mask)
            st.set_input_region(&w.surface, Some(&[]));
        }
        // (closed before its first frame: it never moved, so nothing will say
        // it's gone, and it stayed, an invisible layer)
        if self.win.as_ref().is_some_and(|w| w.ui.get_openness() <= 0.001) {
            self.closed(st);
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
            w.ui.set_gliding(false);
            w.ui.set_swapped(false);
            st.shell.glass.set(&w.output, NS, &[]);
            w.glass_sent.clear();
            w.region = (0, 0);
        }
    }

    /// The menu closes itself 5 s after the pointer left (or never came),
    /// unless a device's menu is open
    fn hold(&mut self) {
        if self.open && !self.hovered && self.menu.is_none() {
            if let (false, Some(tx)) = (self.timer.running(), self.sender.clone()) {
                self.timer.start(slint::TimerMode::SingleShot, Duration::from_millis(AUTO_CLOSE_MS), move || tx(Box::new(M::AutoClose)));
            }
        } else {
            self.timer.stop();
        }
    }

    /// The open menu's content, from the readings
    fn push(&mut self, st: &State) {
        if !self.open || self.win.is_none() {
            return;
        }
        match self.panel.as_str() {
            "bluetoothMenu" => self.push_bt(st),
            "soundMenu" => self.push_sound(st),
            "privacyMenu" => self.push_privacy(st),
            "batteryMenu" => self.push_battery(st),
            "resourcesMenu" => self.push_resources(),
            "weatherMenu" => self.push_weather(st),
            "nowPlaying" => self.push_np(st),
            _ => {}
        }
    }

    fn fonts(&self) -> (f32, f32) {
        self.win.as_ref().map(|w| {
            let t = w.ui.global::<ui::Theme>();
            (t.get_caption(), t.get_small())
        }).unwrap_or((11.0, 12.0))
    }

    fn small(&self) -> f32 {
        self.fonts().1
    }

    fn push_bt(&mut self, st: &State) {
        let bt = st.shell.get::<Bluetooth>().cloned().unwrap_or_default();
        let state = st.shell.get::<ShellState>().cloned().unwrap_or_default();
        let mut page = model::bt_page(&bt, state.get("backends"), &self.bt_busy, &self.feed["btPictures"]);
        // (why a device's last action failed, in place of its status)
        for b in page.blocks.iter_mut().filter(|b| !b.busy) {
            if let Some(why) = b.id.strip_prefix("d:").and_then(|a| bt.devices.iter().find(|d| d.address == a)).and_then(|d| self.bt_failed.of(d)) {
                b.status = why.to_string();
            }
        }
        let fonts = self.fonts();
        let Some(w) = &self.win else { return };
        let m = Self::material(st);
        w.ui.set_page_title(page.title.as_str().into());
        w.ui.set_page_switch(page.switch);
        w.ui.set_page_switch_on(page.switch_on);
        w.ui.set_page_switch_label(page.switch_label.as_str().into());
        w.ui.set_page_refresh(page.refresh);
        if page != self.shown_bt {
            set_blocks(&self.page_rows, blocks(&page, m, fonts, 300.0));
        }
        self.shown_bt = page;
    }

    fn profiles(&self) -> Vec<Profile> {
        self.feed["profiles"]
            .as_array()
            .map(|a| a.iter().map(|p| Profile { name: p["name"].as_str().unwrap_or("").into(), kind: p["kind"].as_str().unwrap_or("").into(), busy: p["busy"].as_bool().unwrap_or(false), id: p["id"].as_str().unwrap_or("").into() }).collect())
            .unwrap_or_default()
    }

    fn push_sound(&mut self, st: &State) {
        let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
        let mic_in = st.shell.cfg["controlCenter"]["micInSound"].as_bool().unwrap_or(true);
        if !self.mix_pick.is_empty() && appmix::find(&snd, &self.mix_pick).is_none() {
            self.mix_pick.clear();
        }
        let page = bridge::sound_page(&snd, &self.profiles(), mic_in, &self.mix_pick);
        let fonts = self.fonts();
        let m = Self::material(st);
        self.held.sweep();
        let Some(w) = &self.win else { return };
        // (a level just set shows at once: the server's answer lags the pointer)
        let (v, muted) = match self.held.get("volume") {
            Some(h) => (h as f64, false),
            None => (snd.volume(), snd.muted()),
        };
        let vol = Block { kind: BlockKind::Slider, id: "volume".into(), icon: tessera_controlcenter::volume_icon(v, muted).into(), value: if muted { 0.0 } else { v }, ..Default::default() };
        w.ui.set_volume_block(block(&vol, true, true, m, fonts, 300.0));
        let mut rows = blocks(&page, m, fonts, 300.0);
        for b in rows.iter_mut().filter(|b| b.kind == 4) {
            b.value = self.held.or(&format!("block:{}", b.id), b.value);
        }
        set_blocks(&self.sound_rows, rows);
        self.shown_sound = page;
    }

    fn push_privacy(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let p = &self.feed["privacy"];
        let rows: Vec<ui::SmUse> = model::in_use(p)
            .into_iter()
            .map(|u| {
                let armed = self.quit_armed.as_ref().is_some_and(|(r, a)| r == u.res && *a == u.app);
                ui::SmUse { app: u.app.into(), what: u.what.into(), icon: tessera_core::icons::glyph(u.icon).into(), tint: hex(u.color), res: u.res.into(), stop: u.stop, quit: u.quit, armed }
            })
            .collect();
        let small = self.small();
        self.uses.set_keyed(rows, |u| (u.res.clone(), u.app.clone(), u.what.clone()));
        w.ui.set_nothing_h(bridge::text_height("Nothing is using your microphone, camera, location or screen.", small, model::W));
        w.ui.set_sharing(p["screenShared"].as_bool().unwrap_or(false));
        w.ui.set_stopping(p["stopping"].as_bool().unwrap_or(false));
        let failed = model::stop_failed(p);
        w.ui.set_stop_failed_h(bridge::text_height(&failed, small, model::W));
        w.ui.set_stop_failed(failed.into());
        let _ = st;
    }

    fn push_battery(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let b = st.shell.get::<Battery>().cloned().unwrap_or_default();
        let state = st.shell.get::<ShellState>().cloned().unwrap_or_default();
        let health = &self.feed["health"];
        let power = &self.feed["power"];
        let small = self.small();
        let level = model::level(&b);
        w.ui.set_bat_present(b.present);
        w.ui.set_bat_pct(format!("{}%", (level * 100.0).round()).into());
        w.ui.set_bat_level(level as f32);
        w.ui.set_bat_low(level <= 0.2 && !model::charging(&b));
        let status = model::battery_status(&b);
        w.ui.set_bat_status_h(bridge::text_height(&status, small, model::W));
        w.ui.set_bat_status(status.into());
        w.ui.set_bat_watts(model::watts_line(&b, health).into());
        let rows: Vec<ui::SmPair> = if b.present { model::health_rows(health) } else { vec![] }
            .into_iter()
            .map(|(l, v)| ui::SmPair { warn: v == "Service recommended", label: l.into(), value: v.into() })
            .collect();
        w.ui.set_health(model(rows));
        // power-profiles-daemon: the shell's Backends (state `backends`, or the feed's)
        let ppd = power["ppd"].as_bool().or_else(|| state.get("power.ppd").as_bool()).or_else(|| state.get("backends.ppd").as_bool()).unwrap_or(false);
        let short = power["short"].as_str().filter(|s| !s.is_empty()).unwrap_or(state.str("backends.powerShort")).to_string();
        let short = if short.is_empty() { "Energy modes need power-profiles-daemon".to_string() } else { short };
        let perf = power["hasPerformance"].as_bool().unwrap_or(state.bool("power.performance"));
        let profile = power["profile"].as_str().filter(|s| !s.is_empty()).unwrap_or(state.str("power.profile")).to_string();
        w.ui.set_ppd(ppd);
        w.ui.set_power_short_h(bridge::text_height(&short, small, model::W));
        w.ui.set_power_short(short.into());
        let (opts, cur) = model::energy_modes(perf, &profile);
        let seg = Block { kind: BlockKind::Seg, id: "mode".into(), options: opts.iter().map(|o| o.to_string()).collect(), current: cur, ..Default::default() };
        w.ui.set_modes(block(&seg, true, true, Self::material(st), self.fonts(), model::W));
    }

    fn push_resources(&self) {
        let rows: Vec<ui::SmBar> = model::resource_rows(&self.feed["resources"]).into_iter().map(|(l, v, d)| ui::SmBar { label: l.into(), detail: d.into(), value: v as f32 }).collect();
        self.bars.set(rows);
    }

    fn push_weather(&self, st: &State) {
        let Some(w) = &self.win else { return };
        let wx = st.shell.get::<Weather>().cloned().unwrap_or_default();
        let h24 = tessera_core::locale::clock24(&st.shell.cfg);
        w.ui.set_wx_note(model::weather_note(wx.ready, &wx.error).into());
        w.ui.set_wx_place(if wx.place.is_empty() { "Weather".into() } else { wx.place.as_str().into() });
        w.ui.set_wx_icon(tessera_core::icons::glyph(if wx.icon.is_empty() { "cloud" } else { wx.icon }).into());
        w.ui.set_wx_temp(format!("{}°", wx.temp).into());
        w.ui.set_wx_cond(wx.condition.as_str().into());
        w.ui.set_wx_feels(format!("Feels like {}° · H:{}° L:{}°", wx.feels_like, wx.high, wx.low).into());
        let hours: Vec<ui::SmHour> = wx.hourly.iter().take(5).map(|h| ui::SmHour { time: model::hour(h.hour, h24).into(), icon: tessera_core::icons::glyph(h.icon).into(), temp: format!("{}°", h.temp).into() }).collect();
        w.ui.set_hours(model(hours));
    }

    /// The player Now Playing shows: the one picked here, else the shell's
    /// (Media.player: `media.bus`), else the newest playing
    fn player(&self, st: &State) -> (Option<Player>, Vec<Player>) {
        let ps = st.shell.get::<Players>().cloned().unwrap_or_default();
        let shell_bus = st.shell.get::<ShellState>().map(|s| s.str("media.bus").to_string()).unwrap_or_default();
        let chosen = [self.pinned.as_str(), shell_bus.as_str()]
            .iter()
            .filter(|b| !b.is_empty())
            .find_map(|b| ps.list.iter().find(|p| p.bus == *b))
            .or_else(|| ps.chosen())
            .cloned();
        let others = ps.list.iter().filter(|p| chosen.as_ref().is_none_or(|c| c.bus != p.bus)).cloned().collect();
        (chosen, others)
    }

    /// The position now: as last read, moving on while it plays
    fn position_now(&self, p: &Player) -> f64 {
        let (bus, pos, at) = &self.position;
        if *bus != p.bus {
            return 0.0;
        }
        let since = if p.playing { at.map_or(0.0, |t| t.elapsed().as_secs_f64()) } else { 0.0 };
        pos + since
    }

    /// Ask the player where it is (a thread; the answer is M::Position)
    fn read_position(&self, st: &State) {
        let (Some(p), _) = self.player(st) else { return };
        Self::read_position_for(st, &p.bus);
    }

    fn read_position_for(st: &State, bus: &str) {
        let to = st.shell.sender(NAME);
        let bus = bus.to_string();
        std::thread::spawn(move || {
            if let Some(us) = tessera_core::services::mpris::number(&bus, "Position") {
                to(Box::new(M::Position(bus, us / 1e6)));
            }
        });
    }

    /// The art: a local picture for its address (fetched once into the cache)
    fn load_art(&mut self, st: &State, p: Option<&Player>) {
        let url = p.map(|p| p.track.art_url.clone()).unwrap_or_default();
        if url != self.art.0 {
            // (another song: the picture before stays until this one's is
            // here, M::Art; the note blinked between the two)
            self.art.0 = url.clone();
            if url.is_empty() {
                self.art.1 = None;
            } else {
                let to = st.shell.sender(NAME);
                std::thread::spawn(move || {
                    let file = mpris::art_file(&url);
                    to(Box::new(M::Art(url, file)));
                });
            }
        }
    }

    fn push_np(&mut self, st: &State) {
        let (p, others) = self.player(st);
        if let Some(p) = &p {
            if mpris::follow_playhead(&mut self.position, &mut self.np_seen, p, Instant::now()) {
                Self::read_position_for(st, &p.bus);
            }
        }
        self.load_art(st, p.as_ref());
        if self.cookie.0 != self.art.0 || (self.cookie.1.is_none() && self.art.1.is_some()) {
            self.cookie = (self.art.0.clone(), self.art.1.as_ref().and_then(tessera_controlcenter::cookie9));
        }
        let Some(w) = &self.win else { return };
        let np = match &p {
            Some(p) => {
                let len = p.track.length as f64 / 1e6;
                let pos = self.position_now(p).min(len.max(0.0));
                ui::SmPlayer {
                    title: if p.track.title.is_empty() { "Nothing playing".into() } else { p.track.title.as_str().into() },
                    byline: model::byline(&p.track.artist, &p.track.album).into(),
                    identity: p.identity.as_str().into(),
                    has_art: self.art.1.is_some(),
                    cookie: self.cookie.1.clone().unwrap_or_default(),
                    art: self.art.1.clone().unwrap_or_default(),
                    playing: p.playing,
                    prev: p.can_prev,
                    next: p.can_next,
                    toggle: p.can_play,
                    timed: len > 0.0,
                    progress: if len > 0.0 { (pos / len) as f32 } else { 0.0 },
                    pos: model::mmss(pos).into(),
                    rem: model::mmss(len - pos).into(),
                }
            }
            None => ui::SmPlayer { title: "Nothing playing".into(), ..Default::default() },
        };
        w.ui.set_np(np);
        let rows: Vec<SharedString> = others.iter().map(|o| format!("{}{}", o.identity, if o.track.title.is_empty() { String::new() } else { format!(" · {}", o.track.title) }).into()).collect();
        self.others.set(rows);
    }

    fn np_do(&mut self, st: &State, what: &str) {
        let (Some(p), _) = self.player(st) else { return };
        let method = match what {
            "previous" => "Previous",
            "next" => "Next",
            _ => "PlayPause",
        };
        mpris::control(&p.bus, method);
        if what != "toggle" {
            self.position = (p.bus.clone(), 0.0, Some(Instant::now()));
        }
    }

    fn seek(&mut self, st: &State, frac: f32) {
        let (Some(p), _) = self.player(st) else { return };
        if p.track.length <= 0 {
            return;
        }
        let target = (frac.clamp(0.0, 1.0) as f64 * p.track.length as f64) as i64;
        // (a relative seek needs where it really is: a reading of this bus
        // within the last second, else mpris::seek reads it first)
        let fresh = self.position.0 == p.bus && self.position.2.is_some_and(|t| t.elapsed().as_secs_f64() < 1.0);
        let now = if fresh { (self.position_now(&p) * 1e6) as i64 } else { -1 };
        tessera_core::services::mpris::seek(&p.bus, &p.track, target, now);
        self.position = (p.bus.clone(), target as f64 / 1e6, Some(Instant::now()));
        self.push_np(st);
    }

    fn pick(&mut self, st: &State, i: i32) {
        let (_, others) = self.player(st);
        let Some(o) = others.get(i.max(0) as usize) else { return };
        self.pinned = o.bus.clone();
        // (Media.pinned: the menu bar and the widgets follow)
        shell::ask("statusmenus", json!(["pin", o.bus]));
        self.position = (o.bus.clone(), 0.0, None);
        self.push_np(st);
        Self::read_position_for(st, &o.bus);
    }

    // ── Bluetooth ──

    fn device(&self, st: &State, id: &str) -> Option<tessera_core::services::bluez::Device> {
        let addr = id.strip_prefix("d:")?;
        let bt = st.shell.get::<Bluetooth>()?;
        model::bt_devices(bt).into_iter().find(|d| d.address == addr)
    }

    fn bt_ctl(&mut self, st: &mut State, verb: &'static str, addr: String) {
        self.bt_busy.insert(addr.clone());
        self.bt_failed.clear(&addr);
        let to = st.shell.sender(NAME);
        std::thread::spawn(move || {
            // (BlueZ's answer read: a failure says why on the row)
            let r = tessera_core::services::bluez::act(verb, &addr);
            to(Box::new(M::BtDone(addr, r)));
        });
        self.push_bt(st);
    }

    fn page_block(&mut self, st: &mut State, i: i32, what: &str) {
        let Some(b) = self.shown_bt.blocks.get(i.max(0) as usize).cloned() else { return };
        if b.id == "fix" {
            shell::ask("statusmenus", json!(["btFix"]));
            return;
        }
        if what != "click" {
            return;
        }
        if let Some(d) = self.device(st, &b.id) {
            // (already pairing or connecting: a second click starts no second run)
            if self.bt_busy.contains(&d.address) {
                return;
            }
            let verb = model::bt_click(&d);
            self.bt_ctl(st, verb, d.address);
        }
    }

    fn page_menu(&mut self, st: &State, i: i32, x: f32, y: f32) {
        let Some(b) = self.shown_bt.blocks.get(i.max(0) as usize).cloned() else { return };
        let Some(d) = self.device(st, &b.id) else { return };
        let entries = model::bt_menu(&d, self.bt_busy.contains(&d.address));
        let Some(w) = &self.win else { return };
        let items: Vec<ui::CcMenuItem> = model::menu_items(&entries).into_iter().map(|m| ui::CcMenuItem { text: m.text.into(), checked: m.checked, sep: m.separator, danger: m.danger }).collect();
        w.ui.set_menu_items(model(items));
        let (sw, sh) = w.surface.logical_size();
        let (mw, mh) = (w.ui.get_menu_w(), w.ui.get_menu_h());
        w.ui.set_menu_x(x.min(sw as f32 - mw - 8.0).max(8.0));
        w.ui.set_menu_y(y.min(sh as f32 - mh - 8.0).max(34.0));
        w.ui.set_menu_px(x);
        w.ui.set_menu_py(y);
        w.ui.set_menu_open(true);
        self.menu = Some((d.address, entries));
        self.hold();
    }

    fn close_menu(&mut self) {
        if self.menu.take().is_some() {
            if let Some(w) = &self.win {
                w.ui.set_menu_open(false);
            }
            self.hold();
        }
    }

    fn menu_pick(&mut self, st: &mut State, j: i32) {
        let Some((addr, entries)) = self.menu.clone() else { return };
        let Some(Some((_, act, _))) = entries.get(j.max(0) as usize).cloned() else { return };
        self.close_menu();
        match act {
            BtAct::Ctl(verb) => self.bt_ctl(st, verb, addr),
            BtAct::Copy => tessera_core::services::bridge::run(&["wl-copy", "--", &addr]),
            BtAct::Settings => shell::ask("panels.openSettings", json!(["network", "Bluetooth"])),
        }
    }

    // ── Sound ──

    fn hush(&mut self, st: &mut State) {
        let v = json!({"to": "osd", "hush": "sound"});
        // (from inside this part: State::part would reach no other part)
        st.send_part("osd", Box::new(v));
        shell::ask("audio.hush", json!([]));
    }

    fn volume(&mut self, st: &mut State, v: f32) {
        let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
        self.hush(st);
        self.held.set("volume", v);
        self.push_sound(st);
        if let Some(d) = snd.sink() {
            if d.muted {
                audio::send(Cmd::SinkMute { index: d.index, muted: false });
            }
            audio::send(Cmd::SinkVolume { index: d.index, channels: d.channels, volume: v.clamp(0.0, 1.0) as f64 });
        }
    }

    fn sound_block(&mut self, st: &mut State, i: i32, what: &str) {
        let Some(b) = self.shown_sound.blocks.get(i.max(0) as usize).cloned() else { return };
        let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
        // ("Sound settings…": it did nothing here; audit #39)
        if b.id == "settings" {
            shell::ask("panels.openSettings", json!(["sound", ""]));
            self.close(st, true);
            return;
        }
        if let Some(id) = b.id.strip_prefix("prof:") {
            shell::ask("statusmenus", json!(["profile", id]));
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
            self.push_sound(st);
        } else if let Some(a) = b.id.strip_prefix("app:").and_then(|k| appmix::find(&snd, k)) {
            if what == "mute" {
                appmix::send_all(appmix::mute_cmds(&a));
            } else if what == "action" {
                // its output button: its outputs listed under it, or put away
                self.mix_pick = if self.mix_pick == a.key { String::new() } else { a.key.clone() };
                self.push_sound(st);
            }
        }
    }

    fn sound_slide(&mut self, st: &mut State, i: i32, v: f32) {
        let Some(b) = self.shown_sound.blocks.get(i.max(0) as usize).cloned() else { return };
        self.held.set(&format!("block:{}", b.id), v);
        self.push_sound(st);
        let snd = st.shell.get::<Sound>().cloned().unwrap_or_default();
        let v = v.clamp(0.0, 1.0) as f64;
        if b.id == "mic" {
            self.hush(st);
            if let Some(d) = snd.source() {
                if d.muted {
                    audio::send(Cmd::SourceMute { index: d.index, muted: false });
                }
                audio::send(Cmd::SourceVolume { index: d.index, channels: d.channels, volume: v });
            }
        } else if let Some(a) = b.id.strip_prefix("app:").and_then(|k| appmix::find(&snd, k)) {
            appmix::send_all(appmix::volume_cmds(&a, v));
        }
    }
}

impl Part for StatusMenus {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        let to: Rc<dyn Fn(Box<dyn Any + Send>)> = Rc::new(st.shell.sender(NAME));
        self.sender = Some(to);
    }

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.open(st, cmd.screen.clone(), &cmd.args),
            "close" => self.close(st, false),
            "toggle" => {
                if self.open {
                    self.close(st, true)
                } else {
                    self.open(st, cmd.screen.clone(), &cmd.args)
                }
            }
            _ => {}
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        if look {
            if let Some(w) = &mut self.win {
                w.glass_sent.clear();
            }
            self.shown_bt = Page::default();
            self.shown_sound = Page::default();
            self.apply_look(st);
        }
        self.push(st);
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            w.glass_sent.clear();
        }
        self.apply_look(st);
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        if !self.open {
            // (the song's picture ready before its menu opens, while the bar
            // has the item: it came in after the menu had, 24 Dec)
            if (what == TypeId::of::<Players>() || what == TypeId::of::<ShellState>()) && tessera_core::surfaces::anchors::any("nowPlaying") {
                let (p, _) = self.player(st);
                self.load_art(st, p.as_ref());
            }
            return;
        }
        let wanted = match self.panel.as_str() {
            "bluetoothMenu" => what == TypeId::of::<Bluetooth>() || what == TypeId::of::<ShellState>(),
            "soundMenu" => what == TypeId::of::<Sound>(),
            "batteryMenu" => what == TypeId::of::<Battery>() || what == TypeId::of::<ShellState>(),
            "weatherMenu" => what == TypeId::of::<Weather>(),
            "nowPlaying" => what == TypeId::of::<Players>() || what == TypeId::of::<ShellState>(),
            _ => false,
        };
        if wanted {
            self.push(st);
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // The shell's feed (host/system's StatusMenusFeed, or StatusMenusFeed.qml)
        let msg = match msg.downcast::<Value>() {
            Ok(v) => {
                for k in ["health", "power", "privacy", "resources", "profiles", "btPictures"] {
                    if let Some(x) = v.get(k) {
                        self.feed[k] = x.clone();
                    }
                }
                if !self.feed.is_object() {
                    self.feed = json!({});
                }
                if self.panel == "soundMenu" {
                    self.shown_sound = Page::default();
                }
                self.push(st);
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Escape => {
                if self.menu.is_some() {
                    self.close_menu();
                } else {
                    self.close(st, true);
                }
            }
            M::Hovered(h) => {
                self.hovered = h;
                self.hold();
            }
            M::AutoClose => {
                if self.open && !self.hovered && self.menu.is_none() {
                    self.close(st, true);
                }
            }
            M::Dismissed => self.close(st, true),
            M::BarClick(x, y) => {
                let screen = self.win.as_ref().map(|w| w.output.clone()).unwrap_or_default();
                let _ = st.tx.send(tessera_core::Msg::Part("menubar", Box::new(json!({"barClick": true, "x": x, "y": y, "screen": screen}))));
            }
            M::Closed => self.closed(st),
            M::PageToggled => {
                let on = st.shell.get::<Bluetooth>().is_some_and(|b| b.powered);
                // (the answer read: blocked by rfkill, it says why)
                tessera_core::services::radio::toggle(tessera_core::services::radio::Radio::Bluetooth, !on);
            }
            M::PageRefreshed => {
                tessera_core::services::bluez::scan("statusmenus", 8);
            }
            M::PageBlock(i, w) => self.page_block(st, i, &w),
            M::PageMenu(i, x, y) => self.page_menu(st, i, x, y),
            M::SoundBlock(i, w) => self.sound_block(st, i, &w),
            M::SoundSlide(i, v) => self.sound_slide(st, i, v),
            M::Volume(v) => self.volume(st, v),
            M::Mode(i) => {
                if let Some(m) = model::MODES.get(i.max(0) as usize) {
                    shell::ask("statusmenus", json!(["mode", m]));
                }
            }
            M::StopSharing => shell::ask("statusmenus", json!(["stopSharing"])),
            M::UseStop(app) => shell::ask("statusmenus", json!(["stopMic", app])),
            // (its row goes by itself once the app has ended)
            M::UseQuit(res, app) => {
                if quit_confirmed(&mut self.quit_armed, &res, &app) {
                    shell::ask("statusmenus", json!(["quitApp", res, app]));
                }
                self.push_privacy(st);
            }
            M::PowerSettings => {
                shell::ask("panels.openSettings", json!(["power", ""]));
                self.close(st, true);
            }
            M::WeatherDetails => {
                let (place, metric) = tessera_core::services::weather::settings(&st.shell.cfg);
                // (where Settings says links open: tessera-web or your browser)
                shell::ask("launch.openLink", json!([model::forecast_url(&place, metric)]));
                self.close(st, true);
            }
            M::Np(w) => self.np_do(st, &w),
            M::Seek(v) => self.seek(st, v),
            M::Pick(i) => self.pick(st, i),
            M::MenuPick(j) => self.menu_pick(st, j),
            M::MenuClose => self.close_menu(),
            M::BtDone(addr, r) => {
                self.bt_busy.remove(&addr);
                self.bt_failed.note(&addr, r, st.shell.get::<Bluetooth>());
                if self.open && self.panel == "bluetoothMenu" {
                    self.push_bt(st);
                }
            }
            // (a late answer from the player shown before this one)
            M::Position(bus, _) if self.np_seen.as_ref().is_some_and(|s| s.0 != bus) => {}
            M::Position(bus, secs) => {
                self.position = (bus, secs, Some(Instant::now()));
                if self.open && self.panel == "nowPlaying" {
                    self.push_np(st);
                }
            }
            M::Art(url, file) => {
                if url == self.art.0 {
                    self.art.1 = file.and_then(|f| tessera_controlcenter::picture(&f.to_string_lossy()));
                    // (its cookie is cut again: it was cut from the picture before)
                    self.cookie = Default::default();
                    if self.open && self.panel == "nowPlaying" {
                        self.push_np(st);
                    }
                }
            }
            M::Tick => {
                // (the Bluetooth menu looks for devices while it shows, not
                // just its first 8 s)
                if self.open && self.panel == "bluetoothMenu" && st.shell.get::<Bluetooth>().is_some_and(|b| b.powered) && !tessera_core::services::bluez::scanning("statusmenus") {
                    tessera_core::services::bluez::scan("statusmenus", 8);
                }
                if self.open && self.panel == "nowPlaying" {
                    // (the position, once a second while it plays: Popover's Timer)
                    if self.player(st).0.is_some_and(|p| p.playing) {
                        self.read_position(st);
                    }
                    self.push_np(st);
                }
            }
        }
    }

    // (no keyboard_left: Popover.qml stays open when the keyboard goes
    // elsewhere; outside clicks and Escape close it, as the Wi-Fi menu)

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let was = self.open;
            self.close(st, was);
            let w = self.win.take().unwrap();
            Glass::clear_now(&w.output, NS);
            // (hidden first: Slint keeps a shown window, and with it the layer, alive)
            let _ = w.ui.hide();
            w.surface.hide();
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            let name = s.output.clone();
            self.output_removed(st, &name);
        }
    }

    /// The menu bar strip stays the bar's; the popover's glass (Glass), and
    /// a device menu's; the accessibility tree
    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let open = self.open;
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !w.surface.mapped.get() {
            return;
        }
        // (seen open: from now on it moves to a new place or size, a list
        // that came in for one, before it is just there)
        if open && w.ui.get_openness() > 0.0 {
            w.ui.set_gliding(true);
        }
        let size = w.surface.logical_size();
        if open && size != w.region && size.0 > 0 {
            // (all of it: a click on the bar's strip is passed on to the bar)
            st.set_input_region(&w.surface, Some(&[(0, 0, size.0 as i32, size.1 as i32)]));
            w.region = size;
        }
        if !st.shell.plugin || st.shell.look.material {
            return;
        }
        let ui = &w.ui;
        let o = ui.get_panel_opacity();
        let mut shapes = Vec::new();
        if o > 0.002 {
            // (as drawn: out of its bar item and back, a row's menu out of the pointer: Anchored)
            shapes.push(theme::glass_shape(&st.shell.look, ui.get_panel_x(), ui.get_panel_y(), ui.get_panel_w(), ui.get_panel_h(), ui.get_panel_radius(), o, 0.35));
            let go = o * ui.get_menu_go();
            if go > 0.002 {
                shapes.push(theme::glass_shape(&st.shell.look, ui.get_menu_dx(), ui.get_menu_dy(), ui.get_menu_dw(), ui.get_menu_dh(), ui.get_menu_dr(), go, 0.35));
            }
        }
        let key = theme::glass_key(&shapes);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, &shapes);
            w.glass_sent = key;
        }
    }

    fn a11y(&mut self) -> Vec<&mut tessera_core::a11y::A11y> {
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

#[cfg(test)]
mod quit_tests {
    use super::quit_confirmed;

    #[test]
    fn quit_asks_twice_on_the_same_row() {
        let mut armed = None;
        assert!(!quit_confirmed(&mut armed, "mic", "Recorder"));
        // (another row: that one is armed instead, nothing ends)
        assert!(!quit_confirmed(&mut armed, "camera", "Video call"));
        assert!(quit_confirmed(&mut armed, "camera", "Video call"));
        assert!(armed.is_none());
        assert!(!quit_confirmed(&mut armed, "camera", "Video call"));
    }
}
