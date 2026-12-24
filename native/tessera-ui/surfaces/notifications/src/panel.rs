//! Notification Center's panel (NotificationCenter.qml in Glass,
//! NotificationShade.qml in Material): the list grouped by app with the
//! island's alerts as one more group, Clear all (Material: Manage too), and
//! the Calendar, To-do and Focus widgets. Opened through the shell's Panels
//! as before ("notificationCenter"): services/Notifications.qml forwards each
//! open and close as a command line ({"cmd":"open","surface":"notifications",
//! "screen":…}), and hears this panel's acts as {"src":"ui","kind":"nc",
//! "act":…} lines (close, tab, calendar, todo.*, timer.*, sw.*, island.*,
//! alert.act, manage). The widgets' data stays the shell's (Calendar, Todos,
//! Timers, Island): it sends it as {"to":"notifications","do":"widgets",…}
//! while the panel is open, and the calendar's days on request
//! ({"do":"calendar",…}).
//!
//! The calendar's editor (+, double-clicking a date, clicking an item,
//! dragging one to another date, Delete with Undo) is the shared CalendarTab
//! (core/ui/calendar.slint): this checks what it saves (CalendarWidget's
//! editor.save: a title, times it can read), asks "this or all?" for a
//! repeating event, and sends the writes as acts (cal.save, cal.remove,
//! cal.restore, cal.move); a write the host can't do comes back as
//! {"do":"calendarError","text":…} and reopens the editor with it.
//!
//! The notification digest (host-desktop today/digest.rs) comes as
//! {"do":"digest","state":…,"offer":…,"model":…,"text":…,"lines":[…]}: its
//! card above the list (ui/digest.slint) and Summarise in the header; its
//! buttons go back as acts (digest.run, send, cancel, never, read, close).
//! A line's tap, and {"do":"digestOpen","app":…}, open that app's group.
//!
//! Not like the QML yet: Esc while a field has the keys (it leaves the field
//! first), and Material's Phosphor icons where
//! the QML draws Material Symbols.

use super::center::{self, Alert, Day, Entry, Group, Kind};
use super::stack;
use super::{clock_at, markup, model, now_ms, Notifications, Shown, NAME};
use crate::services::hypr::Glass;
use crate::shell::{tell, Command};
use crate::theme;
use crate::ui;
use crate::wayland::{Spec, State, Surface};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use tessera_core::rows::Rows;
use tessera_core::shell;
use tessera_core::swipe::{self, Pull, SwipeGlobal};

const NS: &str = "tessera:notification-center";

/// The panel's own messages (from its callbacks)
pub enum C {
    Dismissed,
    Closed,
    Activated(i32),
    Close(i32),
    Toggle(String),
    ClearGroup(String),
    Action(i32, String),
    ReplyOpen(i32),
    ReplyCancel(i32),
    ReplySend(i32, String),
    Draft(i32, String),
    Link(String),
    ClearAll,
    Manage,
    Tab(i32),
    CalStep(i32),
    CalWeek(bool),
    CalPick(String),
    TodoAdd(String),
    TodoToggle(String),
    TodoRemove(String),
    TodoRestore,
    TodoRename(String, String),
    CalSave(ui::NcDraft, i32),
    CalRemove(String, i32),
    CalMove(String, String, i32),
    CalRestore,
    FocusMode(i32),
    Act(String),
    Minute,
    /// a group's fold is over (its number): it closes
    Folded(u64),
    /// a digest line tapped (its place)
    DigestLine(i32),
    /// Clear all's cards have gone from view (its number): their rows go
    Swept(u64),
    /// scroll to a group just opened (its key), once its rows are laid out
    ShowGroup(String),
}

/// How long Clear all's cards take to go (Center's `sweep`: the cascade, and a frame)
const SWEEP_MS: u64 = stack::CASCADE_MS + 16;

/// Each row's card as drawn (its place in the list, height, width, its
/// stack's peek, scale, opacity, how far it's swiped), written straight from
/// its row: by message the glass drew a frame behind the card, as a second
/// outline round it (24 Dec)
type Cards = Rc<RefCell<HashMap<i32, [f32; 7]>>>;

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Center,
    /// the list, updated in place and matched by card (a card keeps its
    /// hover, its composer's focus and its swipe while the widgets tick,
    /// and while others arrive or leave)
    rows: Rows<ui::NcRow>,
    /// the widgets' lists, in place too (a to-do being renamed keeps its field)
    days: Rows<ui::NcDay>,
    day_items: Rows<ui::NcItem>,
    todos: Rows<ui::NcTodo>,
    laps: Rows<ui::NcLap>,
    targets: Rows<ui::NcTarget>,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    /// the window's size its input region was set for ((0, 0): closed, none)
    region: (u32, u32),
    /// the week start the header letters were set for (u32::MAX: not yet)
    letters_for: std::cell::Cell<u32>,
}

pub struct Panel {
    win: Option<Win>,
    /// which groups are open, and the one folding back (stack.rs)
    stacks: stack::Groups,
    groups: Vec<Group>,
    rows: Vec<Entry>,
    alerts: Vec<Alert>,
    /// the alerts' row ids, by hid (center::AlertIds)
    alert_ids: center::AlertIds,
    replies: HashMap<u32, Shown>,
    tab: i32,
    focus_mode: i32,
    shown: (i32, u32),
    selected: Day,
    week: bool,
    /// the week's first day, 0 Sunday … 6 Saturday (appearance.weekStart or the language: tessera_core::locale)
    week_start: u32,
    /// what the shell last said: the widgets, the calendar's days
    widgets: Value,
    calendar: Value,
    /// the last it said with today picked, and which day that was: what the
    /// next opening shows till it hears anew (not the day picked last time)
    calendar_today: Option<(Day, Value)>,
    cards: Cards,
    /// a finger is pulling the panel down or pushing it up (swipe.rs)
    pull: Option<swipe::Held>,
    /// the pull counts as let go when nothing is heard of it (swipe::LOST)
    pull_lost: slint::Timer,
    minute: slint::Timer,
    /// small lists inside rows, the same model while the same (stable.rs)
    alert_buttons: super::stable::Stable<ui::NoteButton>,
    day_colors: super::stable::Stable<slint::Color>,
    day_lines: super::stable::Stable<ui::NcItem>,
    /// the picture under it (bare Glass: the title's ink follows it)
    wall: crate::services::wallpaper::Follow,
    /// what the host said of the digest ({"do":"digest",…})
    digest: Value,
    /// a group to open as it opens (the island's digest line)
    digest_open: Option<String>,
    digest_lines: Rows<ui::DigestLine>,
    /// Clear all's cards going (its number): the list is empty already, the
    /// rows stay as drawn until C::Swept
    sweep: Option<u64>,
    sweeps: u64,
}

impl Default for Panel {
    fn default() -> Self {
        let today = today();
        Self {
            win: None,
            stacks: stack::Groups::default(),
            groups: Vec::new(),
            rows: Vec::new(),
            alerts: Vec::new(),
            alert_ids: Default::default(),
            replies: HashMap::new(),
            tab: 0,
            focus_mode: 0,
            shown: (today.0, today.1),
            selected: today,
            week: false,
            week_start: tessera_core::locale::system_week_start(),
            widgets: Value::Null,
            calendar: Value::Null,
            calendar_today: None,
            cards: Cards::default(),
            pull: None,
            pull_lost: slint::Timer::default(),
            minute: slint::Timer::default(),
            alert_buttons: Default::default(),
            day_colors: Default::default(),
            day_lines: Default::default(),
            wall: Default::default(),
            digest: Value::Null,
            digest_open: None,
            digest_lines: Rows::new(),
            sweep: None,
            sweeps: 0,
        }
    }
}

/// Bare Glass: dark ink for the title over a light wallpaper (the bar's
/// reading: wallpaper::WallTop under that rectangle, else its top's)
pub fn title_dark(wall: Option<&crate::services::wallpaper::WallTop>, screen: (f32, f32), rect: (f32, f32, f32, f32)) -> bool {
    wall.is_some_and(|w| w.dark_ink_under(screen, rect).unwrap_or(w.light))
}

impl Panel {
    pub(super) fn output(&self) -> Option<String> {
        self.win.as_ref().map(|w| w.output.clone())
    }

    /// The alerts' pictures: (file, a picture)
    pub(super) fn alert_pictures(&self) -> Vec<(String, bool)> {
        self.alerts.iter().filter(|a| !a.picture.is_empty()).map(|a| (a.picture.trim_start_matches("file://").to_string(), true)).collect()
    }

    pub(super) fn win_a11y(&mut self) -> Option<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut())
    }
}

fn today() -> Day {
    let t = crate::util::now("%Y %m %d");
    let mut it = t.split(' ').filter_map(|x| x.parse::<i64>().ok());
    match (it.next(), it.next(), it.next()) {
        (Some(y), Some(m), Some(d)) => (y as i32, m as u32, d as u32),
        _ => (1970, 1, 1),
    }
}

/// Glass's material is solid (Theme.glass.tier): then Notification Center
/// keeps its panel; otherwise, unless Settings asks for the panel
/// (notificationCenter.background), each piece is glass of its own.
/// Material always keeps its panel (NotificationCenter.qml's bare is Glass's
/// alone): see-through, it's the panel that lets the wallpaper through
/// (Theme.panel-alpha), never the clock, the empty state and Manage drawn
/// straight on the wallpaper (1 Dec: "transparent bg")
pub fn bare(cfg: &Value, material: bool, _transparency: f32) -> bool {
    if material {
        return false;
    }
    let a = &cfg["appearance"];
    let solid = a["reduceTransparency"].as_bool().unwrap_or(false)
        || match a["glass"].as_str().unwrap_or("auto") {
            "solid" => true,
            "custom" => a["glassSolid"].as_f64().unwrap_or(0.0) >= 0.97,
            _ => false,
        };
    !solid && !cfg["notificationCenter"]["background"].as_bool().unwrap_or(false)
}

fn nc(act: &str, mut more: Value) {
    let mut v = json!({"act": act});
    if let (Some(o), Some(m)) = (v.as_object_mut(), more.as_object_mut()) {
        o.append(m);
    }
    tell("nc", v);
}

fn color(s: &str) -> slint::Color {
    let h = s.trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255);
    match h.len() {
        8 => slint::Color::from_argb_u8(p(0), p(2), p(4), p(6)),
        6 => slint::Color::from_rgb_u8(p(0), p(2), p(4)),
        _ => slint::Color::from_rgb_u8(0x0a, 0x84, 0xff),
    }
}

/// A red alert colour (the island's is_red): kept red in Material
fn is_red(c: slint::Color) -> bool {
    c.red() as f32 / 255.0 > 0.8 && (c.green() as f32 / 255.0) < 0.45 && (c.blue() as f32 / 255.0) < 0.45
}

/// An alert's glyph: the island sends a Phosphor name ("usb"); one already a
/// glyph (a single private-use character) is kept
pub(crate) fn alert_glyph(name: &str) -> String {
    let mut c = name.chars();
    match (c.next(), c.next()) {
        (Some(ch), None) if ('\u{e000}'..='\u{f8ff}').contains(&ch) => name.to_string(),
        _ => crate::icons::glyph_or(name, "bell").to_string(),
    }
}

/// How a row fans out of its stack (or folds back): the height, scale and
/// opacity it starts at, and its wait (stack.rs). A row not moving: as is
#[derive(Debug, PartialEq)]
struct Fan {
    from: f32,
    shrink: f32,
    dim: f32,
    delay: i32,
}

fn row_fan(e: &Entry, n: usize, material: bool) -> Fan {
    // (the list's width: Center's content-w)
    let w = if material { 360.0 } else { 340.0 };
    match (e.kind, e.fan) {
        (_, 0) => Fan { from: 0.0, shrink: 1.0, dim: 1.0, delay: 0 },
        // the header fades in as it opens above the stack
        (Kind::Header, _) => Fan { from: 0.0, shrink: 1.0, dim: 0.0, delay: 0 },
        (_, k) => {
            let (shrink, dim) = stack::fan_start(w, k);
            Fan { from: stack::fan_from(k), shrink, dim, delay: stack::stagger_ms(k, n, e.fold, material) }
        }
    }
}

/// What an open group's front card has as it folds back, from the start: the
/// gap above it and "2 more" it ends up with, so nothing jumps when the group
/// closes (Glass; Center's row moves both at the fold's pace). Else its own
fn front_as_folded(e: &Entry, i: usize, n: usize, folding: bool, gap: f32) -> (f32, usize) {
    if !e.open {
        return (gap, n.saturating_sub(1));
    }
    if folding && e.fan == 0 {
        // (its header, the row above it, goes: its place in the list is that one's)
        return (if i <= 1 { 0.0 } else { 8.0 }, n.saturating_sub(1));
    }
    (gap, 0)
}

/// The clock's box in the menu bar on `output` (x, y, w, h, corners; its
/// highlight, as the bar draws it), which the panel grows out of when it has a
/// ground. None (no clock, or its bar isn't seen): it pops out under it
fn clock_box(output: &str) -> Option<[f32; 5]> {
    tessera_core::surfaces::anchors::item(output, "notificationCenter").map(|i| [i.x, i.y, i.w, i.h, i.r])
}

/// A card's act, for the timing log (its kind and id only)
fn act_name(c: &C) -> Option<String> {
    Some(match c {
        C::Activated(i) => format!("activate {i}"),
        C::Close(i) => format!("close {i}"),
        C::ClearGroup(_) => "clear-group".into(),
        C::Action(i, _) => format!("action {i}"),
        C::ClearAll => "clear-all".into(),
        C::Toggle(_) => "toggle-group".into(),
        _ => return None,
    })
}

fn escape(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// Material's big time: the chosen clock (the QML's Qt "h:mm" read the
/// hours 0-23 even with the 12-hour clock: the bar beside it said 3:42 PM)
fn clock_short(h24: bool) -> String {
    crate::util::now(if h24 { "%H:%M" } else { "%-I:%M" })
}

impl Notifications {
    pub(super) fn nc_command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.nc_open_on(st, cmd.screen.clone()),
            "close" => self.nc_close(st, false),
            _ => {}
        }
    }

    /// The Notification Center's window, made ahead and left unmapped (Part::prewarm)
    pub(crate) fn nc_prewarm(&mut self, st: &mut State) {
        let Some(out) = st.likely_output() else { return };
        if self.nc.win.is_none() && self.nc_window(st, &out) {
            if let Some(w) = &self.nc.win {
                w.surface.hide();
            }
        }
    }

    fn nc_window(&mut self, st: &mut State, output: &str) -> bool {
        if self.nc.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.nc.win.take().unwrap();
            Glass::clear_now(&w.output, NS);
            st.drop_surface(&w.surface);
        }
        if self.nc.win.is_some() {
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
        let ui = ui::Center::new().expect("Center");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        // (Material: the kit's and the calendar's icons as Material Symbols)
        ui.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
        super::stack_shapes(&ui.global::<ui::StackShape>());
        let to = st.shell.sender(NAME);
        macro_rules! on {
            ($set:ident, |$($a:ident),*| $m:expr) => {{
                let to = to.clone();
                ui.$set(move |$($a),*| to(Box::new($m)));
            }};
        }
        on!(on_dismissed, | | C::Dismissed);
        on!(on_closed, | | C::Closed);
        on!(on_row_activated, |i| C::Activated(i));
        on!(on_row_close, |i| C::Close(i));
        on!(on_alert_close, |i| C::Close(i));
        on!(on_toggle_group, |g| C::Toggle(g.to_string()));
        on!(on_clear_group, |g| C::ClearGroup(g.to_string()));
        on!(on_action, |i, k| C::Action(i, k.to_string()));
        on!(on_reply_open, |i| C::ReplyOpen(i));
        on!(on_reply_cancel, |i| C::ReplyCancel(i));
        on!(on_reply_send, |i, t| C::ReplySend(i, t.to_string()));
        on!(on_draft, |i, t| C::Draft(i, t.to_string()));
        on!(on_link, |u| C::Link(u.to_string()));
        on!(on_clear_all, | | C::ClearAll);
        on!(on_manage, | | C::Manage);
        on!(on_set_tab, |i| C::Tab(i));
        on!(on_cal_step, |n| C::CalStep(n));
        on!(on_cal_week_set, |w| C::CalWeek(w));
        on!(on_cal_pick, |k| C::CalPick(k.to_string()));
        on!(on_todo_add, |t| C::TodoAdd(t.to_string()));
        on!(on_todo_toggle, |k| C::TodoToggle(k.to_string()));
        on!(on_todo_remove, |k| C::TodoRemove(k.to_string()));
        on!(on_todo_restore, | | C::TodoRestore);
        on!(on_todo_rename, |k, t| C::TodoRename(k.to_string(), t.to_string()));
        on!(on_cal_save, |d, every| C::CalSave(d, every));
        on!(on_cal_remove, |k, every| C::CalRemove(k.to_string(), every));
        on!(on_cal_move, |k, d, every| C::CalMove(k.to_string(), d.to_string(), every));
        on!(on_cal_restore, | | C::CalRestore);
        on!(on_focus_mode_set, |i| C::FocusMode(i));
        on!(on_act, |a| C::Act(a.to_string()));
        on!(on_digest_line, |i| C::DigestLine(i));
        let cards = self.nc.cards.clone();
        ui.on_card(move |i, y, h, w, e, s, o, dx| {
            cards.borrow_mut().insert(i, [y, h, w, e, s, o, dx]);
        });
        ui.global::<ui::Swipe>().bind();
        let weak = ui.as_weak();
        swipe::watch_up(&surface, st.tx.clone(), NAME, move || weak.upgrade().is_some_and(|u| u.get_empty_pressed()));
        let weak = ui.as_weak();
        *surface.sideways.borrow_mut() = Some(Box::new(move |x| {
            let Some(u) = weak.upgrade() else { return };
            if let Some(x) = x {
                u.set_side_x(x);
            }
            u.set_side_held(x.is_some());
        }));
        ui.set_outline(crate::surfaces::shapes::outline("cookie9").into());
        let (rows, days, day_items, todos, laps, targets) = (Rows::new(), Rows::new(), Rows::new(), Rows::new(), Rows::new(), Rows::new());
        ui.set_rows(rows.model());
        ui.set_days(days.model());
        ui.set_day_items(day_items.model());
        ui.set_todos(todos.model());
        ui.set_laps(laps.model());
        ui.set_cal_targets(targets.model());
        ui.set_digest_lines(self.nc.digest_lines.model());
        // (a new window's rows say their places as they're made)
        self.nc.cards.borrow_mut().clear();
        ui.show().expect("show notification center");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.nc.sweep = None;
        self.nc.win = Some(Win { output: output.into(), surface, ui, rows, days, day_items, todos, laps, targets, a11y, glass_sent: String::new(), region: (0, 0), letters_for: std::cell::Cell::new(u32::MAX) });
        true
    }

    fn nc_open_on(&mut self, st: &mut State, screen: Option<String>) {
        let output = screen.or_else(|| self.nc.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        let moved = self.nc.win.as_ref().is_some_and(|w| w.output != output);
        if !self.nc_window(st, &output) {
            return;
        }
        let was = self.nc_open;
        self.nc_open = true;
        if !was {
            // (each opening starts on today, as the QML widget's new copy)
            let t = today();
            self.nc.selected = t;
            self.nc.shown = (t.0, t.1);
            self.nc.stacks.reset();
            self.nc_sweep_off();
            // (not the cards' places: the rows stay made while it's closed,
            // so they don't say them again; cleared, the glass under each
            // card was gone after the first opening: 18 Nov)
            // (the QML widgets are made anew: month view, the Focus timer)
            self.nc.week = false;
            self.nc.focus_mode = 0;
            self.nc.week_start = tessera_core::locale::week_start(&st.shell.cfg);
            self.nc.calendar = self.nc.calendar_today.as_ref().filter(|(d, _)| *d == t).map_or(Value::Null, |(_, v)| v.clone());
            self.nc_ask_calendar();
            // (the cards' pictures, all of them: a group fanned out has its own)
            self.warm(st, usize::MAX);
            if let Some(app) = self.nc.digest_open.take() {
                self.nc_open_group(st, &app);
            }
        }
        let w = self.nc.win.as_ref().unwrap();
        let held = self.nc.pull.as_ref().map(|p| p.shown());
        if !was {
            match held {
                // (under the finger: no keys till it's let go, as Control Center)
                Some(o) => w.ui.invoke_pull_take(o),
                None => w.ui.invoke_pull_over(),
            }
        }
        let keys = if held.is_some() && !was { KeyboardInteractivity::None } else { tessera_core::outside::POPOVER_KEYS };
        w.surface.layer.set_keyboard_interactivity(keys);
        w.surface.show(0, 0);
        self.nc_refresh(st);
        self.nc_from();
        let ui = &self.nc.win.as_ref().unwrap().ui;
        ui.set_shown(true);
        if !was {
            if held.is_none() {
                ui.invoke_take_keys();
            }
            self.nc_fine();
        } else if moved {
            // (still open, on another screen: a window of its own, without the keys yet)
            ui.invoke_take_keys();
        }
        let tx = st.tx.clone();
        self.nc.minute.start(slint::TimerMode::Repeated, Duration::from_secs(20), move || {
            let _ = tx.send(crate::Msg::Part(NAME, Box::new(C::Minute)));
        });
        // (the banners hide under it)
        self.refresh(st);
    }

    /// Where its panel grows from, or goes back to (asked anew each time)
    fn nc_from(&self) {
        let Some(w) = &self.nc.win else { return };
        let [x, y, bw, bh, r] = clock_box(&w.output).unwrap_or_default();
        w.ui.set_from_x(x);
        w.ui.set_from_y(y);
        w.ui.set_from_w(bw);
        w.ui.set_from_h(bh);
        w.ui.set_from_r(r);
    }

    /// A finger pulls it down (from the menu bar, or on the touchpad) or
    /// pushes it back up: as Control Center (24 Dec)
    pub(super) fn nc_pulled(&mut self, st: &mut State, p: Pull) {
        match p {
            Pull::Begin { output, open } => {
                let here = self.nc_open && self.nc.win.as_ref().is_some_and(|w| w.output == output);
                if self.nc.pull.is_some() || (!here && !open) {
                    return;
                }
                self.nc.pull = Some(swipe::Held::new(here, swipe::now()));
                if here {
                    if let Some(w) = &self.nc.win {
                        w.ui.invoke_pull_take(1.0);
                    }
                } else {
                    // (the shell opens it, as ever: `nc_open_on` finds the pull)
                    shell::ask("panels.show", json!(["notificationCenter", output]));
                }
            }
            Pull::By(px) => {
                let Some(h) = &mut self.nc.pull else { return };
                let o = h.to(px, swipe::now());
                if let Some(w) = self.nc.win.as_ref().filter(|_| self.nc_open) {
                    w.ui.invoke_pull_take(o);
                }
            }
            Pull::End { cancelled } => {
                self.nc.pull_lost.stop();
                let Some(h) = self.nc.pull.take() else { return };
                let (stays, speed) = h.end(cancelled, swipe::now());
                let Some(w) = self.nc.win.as_ref().filter(|_| self.nc_open) else {
                    // (let go before it came up: not to come, then)
                    if !stays {
                        nc("close", json!({}));
                    }
                    return;
                };
                w.ui.invoke_pull_let_go(stays, speed);
                if !stays {
                    self.nc_close_from(st, true, true);
                } else if !h.was_open() {
                    w.surface.layer.set_keyboard_interactivity(tessera_core::outside::POPOVER_KEYS);
                    w.surface.layer.commit();
                    w.ui.invoke_take_keys();
                }
                return;
            }
        }
        let to = st.shell.sender(NAME);
        self.nc.pull_lost.start(slint::TimerMode::SingleShot, swipe::LOST, move || to(Box::new(Pull::End { cancelled: false })));
    }

    /// Clear all: the cards go one after another (Glass, seen, with motion).
    /// Only the drawing waits: the notifications are dismissed at once by
    /// the caller, so one that comes meanwhile isn't cleared with them
    fn nc_sweep(&mut self, st: &State) {
        if self.nc.sweep.is_some() || !self.nc_open || st.shell.look.material {
            return;
        }
        let Some(w) = &self.nc.win else { return };
        if w.ui.get_rows().row_count() == 0 || w.ui.global::<ui::Theme>().get_still() {
            return;
        }
        w.ui.set_sweeping(true);
        self.nc.sweeps += 1;
        let n = self.nc.sweeps;
        self.nc.sweep = Some(n);
        let to = st.shell.sender(NAME);
        slint::Timer::single_shot(Duration::from_millis(SWEEP_MS), move || to(Box::new(C::Swept(n))));
    }

    fn nc_sweep_off(&mut self) {
        self.nc.sweep = None;
        if let Some(w) = &self.nc.win {
            w.ui.set_sweeping(false);
        }
    }

    fn nc_close(&mut self, st: &mut State, tell_shell: bool) {
        self.nc_close_from(st, tell_shell, false);
    }

    /// (`by_hand`: let go of on its way up; else it closes as ever, and a
    /// finger still on it has lost it)
    fn nc_close_from(&mut self, st: &mut State, tell_shell: bool, by_hand: bool) {
        if !self.nc_open {
            return;
        }
        if !by_hand {
            self.nc.pull_lost.stop();
            if let Some(w) = &self.nc.win {
                if self.nc.pull.take().is_some() {
                    w.ui.invoke_pull_let_go(false, 0.0);
                } else {
                    w.ui.invoke_pull_over();
                }
            }
        }
        self.nc_open = false;
        self.nc.minute.stop();
        self.nc_from();
        if let Some(w) = &self.nc.win {
            w.ui.set_shown(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.layer.commit();
            // (closed before its first frame: it never moved, so no closing
            // animation will call closed(); it stayed mapped, an invisible
            // layer taking every click)
            if w.ui.get_openness() <= 0.001 {
                self.nc_closed(st);
            }
        }
        if tell_shell {
            nc("close", json!({}));
        }
        self.refresh(st);
    }

    fn nc_closed(&mut self, st: &mut State) {
        if self.nc_open {
            return;
        }
        if let Some(w) = &mut self.nc.win {
            w.surface.hide();
            st.shell.glass.set(&w.output, NS, &[]);
            w.glass_sent.clear();
            w.region = (0, 0);
        }
    }

    /// The stopwatch's hundredths tick only while it's shown (FocusWidget's
    /// fineClock)
    fn nc_fine(&self) {
        nc("sw.fine", json!({"on": self.nc_open && self.nc.tab == 2 && self.nc.focus_mode == 1}));
    }

    fn nc_ask_calendar(&self) {
        let p = &self.nc;
        let days = if p.week { center::week_of(p.selected, p.week_start) } else { center::month_grid(p.shown.0, p.shown.1, p.week_start) };
        let (first, last) = (days[0], days[days.len() - 1]);
        nc("calendar", json!({"from": center::key(first), "to": center::key(center::add_days(last, 1)), "day": center::key(p.selected)}));
    }

    /// A row's card
    fn nc_banner(&mut self, st: &State, e: &Entry) -> ui::Banner {
        if self.nc.groups[e.group].island {
            let i = self.nc.alerts.iter().position(|a| a.hid == e.item).unwrap_or(0);
            let a = self.nc.alerts.get(i).cloned().unwrap_or_default();
            let alert_id = self.nc.alert_ids.id(a.hid);
            let h24 = tessera_core::locale::clock24(&st.shell.cfg);
            let pic = if a.picture.is_empty() { None } else { self.image(st, a.picture.trim_start_matches("file://"), true) };
            let kind = if a.kind.is_empty() { "Tessera".to_string() } else { a.kind.clone() };
            return ui::Banner {
                id: alert_id,
                app_upper: kind.to_uppercase().into(),
                app: kind.into(),
                time: model::time_label(a.at, now_ms(), |t| clock_at(t, h24)).into(),
                summary: a.title.clone().into(),
                body: if a.detail.is_empty() { slint::StyledText::default() } else { markup::styled(&escape(&a.detail)) },
                body_plain: a.detail.clone().into(),
                has_icon: pic.is_some(),
                icon: pic.unwrap_or_default(),
                picture: !a.picture.is_empty(),
                buttons: self.nc.alert_buttons.get(&format!("a{}", a.hid), if a.act.is_empty() { vec![] } else { vec![ui::NoteButton { key: "act".into(), text: a.act.clone().into() }] }),
                progress: -1.0,
                history: self.history(&format!("a{}", a.hid), &a.changes, h24),
                alert: true,
                // (the island names its icon, "battery-warning": the card
                // draws the Phosphor glyph, which the name alone left blank)
                glyph: alert_glyph(&a.glyph).into(),
                glyph_color: color(&a.color),
                // (Material: in the scheme's colours, as the island shows it,
                // not the service's orange; a red alert stays red)
                alert_tonal: st.shell.look.material && !is_red(color(&a.color)),
                ..Default::default()
            };
        }
        let n = self.store.get(e.item as u32).cloned().unwrap_or_default();
        let r = self.nc.replies.get(&n.id).map(|s| Shown { id: s.id, entered: true, leaving: false, wait: 0, since: std::time::Instant::now(), deadline: None, replying: s.replying, sent: s.sent, error: s.error.clone(), place: None, ask: Default::default() });
        self.card(st, &n, r.as_ref())
    }

    /// Everything the panel shows, from the state
    pub(super) fn nc_refresh(&mut self, st: &mut State) {
        // (Clear all's cards still going: C::Swept comes back here)
        if self.nc.win.is_none() || self.nc.sweep.is_some() {
            return;
        }
        let material = st.shell.look.material;
        self.nc.groups = center::groups(&self.store.list, &self.nc.alerts);
        // (groups cleared, or dismissed down to one card, aren't left open:
        // new notifications in them came in already fanned out)
        let stackable: Vec<String> = self.nc.groups.iter().filter(|g| g.items.len() > 1).map(|g| g.key()).collect();
        self.nc.stacks.keep(&stackable);
        let hids: Vec<i64> = self.nc.alerts.iter().map(|a| a.hid).collect();
        self.nc.alert_ids.keep(&hids);
        self.nc.rows = center::entries(&self.nc.groups, &self.nc.stacks.open, self.nc.stacks.folding.as_deref());
        let entries = self.nc.rows.clone();
        let mut rows = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            let same = i > 0 && entries[i - 1].group == e.group;
            let gap = match (i, material) {
                (0, _) => 0.0,
                (_, true) => if e.first { 12.0 } else { 2.0 },
                (_, false) => if same { 6.0 } else { 8.0 },
            };
            let app = self.nc.groups[e.group].app.clone();
            let gkey = self.nc.groups[e.group].key();
            let b = self.nc_banner(st, e);
            let size = self.nc.groups[e.group].items.len();
            let f = row_fan(e, size, material);
            let (gap, more) = if material { (gap, 0) } else { front_as_folded(e, i, size, self.nc.stacks.is_folding(&gkey), gap) };
            rows.push(ui::NcRow {
                kind: match e.kind {
                    Kind::Note => 0,
                    Kind::Alert => 1,
                    Kind::Header => 2,
                },
                group: app.into(),
                gkey: gkey.into(),
                count: e.count as i32,
                open: e.open,
                edges: e.edges as i32,
                peek: stack::peek(e.edges),
                more: more as i32,
                fan: e.fan as i32,
                fold: e.fold,
                from: f.from,
                shrink: f.shrink,
                dim: f.dim,
                delay: f.delay,
                first: e.first,
                last: e.last,
                gap,
                b,
            });
        }
        let anything = !rows.is_empty();
        // (places of rows no longer there)
        let n = rows.len() as i32;
        self.nc.cards.borrow_mut().retain(|i, _| *i < n);
        let h24 = tessera_core::locale::clock24(&st.shell.cfg);
        let today = today();
        // (Week starts on changed while it's open: the new days asked for)
        let start = tessera_core::locale::week_start(&st.shell.cfg);
        if start != self.nc.week_start {
            self.nc.week_start = start;
            self.nc_ask_calendar();
        }
        let w = &self.nc.widgets;
        let focus_text = s(&w["focus"]);
        let p = &self.nc;
        // the calendar
        let days = if p.week { center::week_of(p.selected, p.week_start) } else { center::month_grid(p.shown.0, p.shown.1, p.week_start) };
        let marks = &p.calendar["marks"];
        let cal_days: Vec<ui::NcDay> = days
            .iter()
            .map(|&d| {
                let k = center::key(d);
                let m = &marks[&k];
                let lines: Vec<ui::NcItem> = m["lines"].as_array().map(|a| a.iter().map(item).collect()).unwrap_or_default();
                ui::NcDay {
                    label: d.2.to_string().into(),
                    key: k.as_str().into(),
                    today: d == today,
                    selected: d == p.selected,
                    in_month: p.week || d.1 == p.shown.1,
                    colors: p.day_colors.get(&k, m["colors"].as_array().map(|a| a.iter().take(3).map(|c| color(c.as_str().unwrap_or(""))).collect()).unwrap_or_else(Vec::<slint::Color>::new)),
                    todos: m["todos"].as_i64().unwrap_or(0) > 0,
                    name: center::day_name(d, true).into(),
                    lines: p.day_lines.get(&k, lines),
                    more: m["more"].as_i64().unwrap_or(0) as i32,
                    long: center::short_date(d).into(),
                }
            })
            .collect();
        let targets: Vec<ui::NcTarget> = p.calendar["targets"]
            .as_array()
            .map(|a| a.iter().map(|t| ui::NcTarget { value: s(&t["value"]).into(), label: s(&t["label"]).into() }).collect())
            .unwrap_or_else(|| vec![ui::NcTarget { value: "".into(), label: "This computer".into() }]);
        let day_items: Vec<ui::NcItem> = p.calendar["items"].as_array().map(|a| a.iter().take(8).map(item).collect()).unwrap_or_default();
        let todos: Vec<ui::NcTodo> = w["todos"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|t| ui::NcTodo { key: s(&t["key"]).into(), text: s(&t["text"]).into(), done: t["done"].as_bool().unwrap_or(false), due: s(&t["due"]).into(), overdue: t["overdue"].as_bool().unwrap_or(false) })
                    .collect()
            })
            .unwrap_or_default();
        let laps: Vec<ui::NcLap> = w["sw"]["laps"].as_array().map(|a| a.iter().map(|l| ui::NcLap { name: s(&l["name"]).into(), time: s(&l["time"]).into() }).collect()).unwrap_or_default();
        let (track, progress) = center::ring(w["timer"]["progress"].as_f64().unwrap_or(0.0), material);
        let completed = w["timer"]["completed"].as_i64().unwrap_or(0);
        let win = self.nc.win.as_ref().unwrap();
        let ui = &win.ui;
        // (by card: a header by its group, a card by its note or alert)
        // A card that left (dismissed, an action done, Clear all), came or
        // changed: the next frame is drawn and damaged whole. Its partial
        // damage left the laptop's screen as it was (18 Nov: X, Clear all and
        // the actions acted, the list emptied, the cards stayed drawn)
        if win.rows.set_keyed(rows, |r| format!("{}:{}:{}", r.kind, r.gkey, if r.kind == 2 { 0 } else { r.b.id })) {
            win.surface.redraw_all();
        }
        ui.set_anything(anything);
        let (dstate, doffer, dhead, ddetail, dlines) = self.nc_digest();
        ui.set_digest_state(dstate);
        ui.set_digest_offer(doffer);
        ui.set_digest_headline(dhead.into());
        ui.set_digest_detail(ddetail.into());
        self.nc.digest_lines.set(dlines);
        let is_bare = bare(&st.shell.cfg, material, st.shell.look.transparency);
        ui.set_bare(is_bare);
        if is_bare {
            // (the title over the wallpaper: its ink follows what's under it)
            self.nc.wall.check(&st.shell.cfg, material, &st.tx, false);
            let wall = self.nc.wall.top_on(st, &win.output);
            let screen = crate::surfaces::kit::screen_named(st, &win.output).unwrap_or((1920.0, 1080.0));
            let rect = (ui.get_body_x() + 16.0, ui.get_body_y() + 16.0, (ui.get_body_width() - 32.0).max(1.0), 28.0);
            ui.set_title_dark(title_dark(wall.as_ref(), screen, rect));
        }
        let p = &self.nc;
        ui.set_glass_plugin(st.shell.plugin);
        ui.set_focus_text(focus_text.into());
        ui.set_clock(clock_short(h24).into());
        ui.set_date(center::long_date(today).into());
        ui.set_tab(p.tab);
        ui.set_cal_title(center::title(p.shown, if p.week { Some(&days) } else { None }).into());
        ui.set_cal_week(p.week);
        if win.letters_for.replace(p.week_start) != p.week_start {
            ui.set_cal_letters(slint::ModelRc::new(slint::VecModel::from(tessera_core::locale::weekday_letters(p.week_start).into_iter().map(slint::SharedString::from).collect::<Vec<_>>())));
        }
        win.days.set(cal_days);
        ui.set_day_title(center::day_title(p.selected, today).into());
        win.day_items.set_keyed(day_items, |i| i.key.clone());
        ui.set_every_day(s(&p.calendar["everyDay"]).into());
        ui.set_day_key(center::key(p.selected).into());
        ui.set_day_short(center::short_date(p.selected).into());
        win.targets.set(targets);
        ui.set_cal_target(s(&p.calendar["target"]).into());
        ui.set_cal_target_label(p.calendar["targetLabel"].as_str().unwrap_or("This computer").into());
        ui.set_cal_default_alert(p.calendar["defaultAlert"].as_i64().unwrap_or(10) as i32);
        ui.set_cal_h24(h24);
        ui.set_cal_undo(s(&p.calendar["undo"]).into());
        win.todos.set_keyed(todos, |t| t.key.clone());
        ui.set_todo_undo(s(&w["undo"]).into());
        ui.set_focus_mode(p.focus_mode);
        ui.set_remaining(s(&w["timer"]["remaining"]).into());
        ui.set_focus_phase(w["timer"]["phase"].as_str().unwrap_or("focus") == "focus");
        ui.set_running(w["timer"]["running"].as_bool().unwrap_or(false));
        ui.set_sessions(format!("{completed} {} today", if completed == 1 { "session" } else { "sessions" }).into());
        ui.set_ring_track(track.into());
        ui.set_ring_progress(progress.into());
        ui.set_sw(s(&w["sw"]["elapsed"]).into());
        ui.set_sw_running(w["sw"]["running"].as_bool().unwrap_or(false));
        win.laps.set(laps);
        // (an accent that doesn't read on white: near-black, as macOS)
        let accent = ui.global::<ui::Theme>().get_accent();
        ui.set_accent_ink(if theme::contrast_ratio(accent, slint::Color::from_rgb_u8(255, 255, 255)) >= 3.0 { accent } else { slint::Color::from_rgb_u8(0x1d, 0x1d, 0x1f) });
    }

    /// What the shell said for the panel ({"do":"widgets"|"calendar",…})
    pub(super) fn nc_shell(&mut self, st: &mut State, v: &Value) {
        match v["do"].as_str().unwrap_or("") {
            "widgets" => {
                let alerts: Vec<Alert> = serde_json::from_value(v["alerts"].clone()).unwrap_or_default();
                if let Some(t) = v["tab"].as_i64() {
                    self.nc.tab = t as i32;
                }
                let new = self.nc.alerts != alerts;
                self.nc.alerts = alerts;
                self.nc.widgets = v.clone();
                if new {
                    self.warm(st, super::WARM);
                }
            }
            "calendar" => {
                self.nc.calendar = v.clone();
                let t = today();
                if self.nc.selected == t && !self.nc.week && self.nc.shown == (t.0, t.1) {
                    self.nc.calendar_today = Some((t, v.clone()));
                }
            }
            "digest" => self.nc.digest = v.clone(),
            // (the island's line: its group, once the panel opens)
            "digestOpen" => {
                let app = s(&v["app"]);
                if self.nc_open {
                    self.nc_open_group(st, &app);
                } else {
                    self.nc.digest_open = Some(app);
                    return;
                }
            }
            // (a write the host couldn't do: the editor again, saying why)
            "calendarError" => {
                if let Some(w) = &self.nc.win {
                    w.ui.invoke_cal_fail(s(&v["text"]).into());
                }
                return;
            }
            _ => return,
        }
        self.nc_refresh(st);
    }

    /// "Sent" is over: Reply shows again; replies to gone notes forgotten
    pub(super) fn nc_sent_done(&mut self, id: u32) {
        if self.nc.replies.get(&id).is_some_and(|r| !r.replying) {
            self.nc.replies.remove(&id);
        }
        let store = &self.store;
        self.nc.replies.retain(|k, _| store.get(*k).is_some());
    }

    pub(super) fn nc_message(&mut self, st: &mut State, c: C) {
        // (the timing log, TESSERA_WAKES or $XDG_RUNTIME_DIR/tessera-wakes:
        // which act a card's click made, never what the card says)
        if crate::wayland::wakes_on() {
            if let Some(what) = act_name(&c) {
                eprintln!("nc act {what} at {}", crate::util::now_ms());
            }
        }
        let alert = |i: i32| if i < 0 { self.nc.alert_ids.hid(i).filter(|h| self.nc.alerts.iter().any(|a| a.hid == *h)) } else { None };
        match c {
            C::Dismissed => self.nc_close(st, true),
            C::Closed => self.nc_closed(st),
            C::Activated(i) => {
                if i >= 0 {
                    let id = i as u32;
                    if self.store.get(id).is_some_and(|n| n.default_action().is_some()) {
                        if let Some(b) = super::notify::bus() {
                            b.action(id, "default");
                        }
                    }
                    self.dismiss(st, id, super::notify::DISMISSED);
                }
            }
            C::Close(i) => match alert(i) {
                Some(hid) => nc("island.forget", json!({"hid": hid})),
                None if i >= 0 => self.dismiss(st, i as u32, super::notify::DISMISSED),
                None => {}
            },
            C::Toggle(key) => {
                // (Show less folds the cards back into the stack first, then
                // it closes; Reduce motion or battery saver: at once)
                let n = self.nc.groups.iter().find(|x| x.key() == key).map_or(0, |g| g.items.len());
                let still = self.nc.win.as_ref().is_some_and(|w| w.ui.global::<ui::Theme>().get_still());
                if let Some(w) = &self.nc.win {
                    w.ui.invoke_fan();
                }
                if let stack::Toggled::Folding(generation, ms) = self.nc.stacks.toggle(&key, n, still, st.shell.look.material) {
                    let to = st.shell.sender(NAME);
                    slint::Timer::single_shot(Duration::from_millis(ms), move || to(Box::new(C::Folded(generation))));
                }
                self.nc_refresh(st);
            }
            C::Folded(generation) => {
                if self.nc.stacks.folded(generation) {
                    self.nc_refresh(st);
                }
            }
            C::Swept(n) => {
                if self.nc.sweep == Some(n) {
                    self.nc.sweep = None;
                    self.nc_refresh(st);
                    self.nc_sweep_off();
                }
            }
            C::ClearGroup(g) => {
                let Some(group) = self.nc.groups.iter().find(|x| x.key() == g).cloned() else { return };
                self.nc.stacks.clear(&group.key());
                if group.island {
                    nc("island.clear", json!({}));
                } else {
                    for id in group.items {
                        self.dismiss(st, id as u32, super::notify::DISMISSED);
                    }
                }
            }
            C::Action(i, k) => match alert(i) {
                Some(hid) => nc("alert.act", json!({"hid": hid})),
                None if i >= 0 => self.invoke(st, i as u32, &k),
                None => {}
            },
            C::ReplyOpen(i) if i >= 0 => {
                let id = i as u32;
                self.nc.replies.insert(id, Shown { id, entered: true, leaving: false, wait: 0, since: std::time::Instant::now(), deadline: None, replying: true, sent: false, error: String::new(), place: None, ask: Default::default() });
                self.nc_refresh(st);
            }
            C::ReplyCancel(i) => {
                self.nc.replies.remove(&(i.max(0) as u32));
                self.nc_refresh(st);
                // (the panel's keys again: Escape closes it)
                if let Some(w) = &self.nc.win {
                    w.ui.invoke_take_keys();
                }
            }
            C::ReplySend(i, t) if i >= 0 => {
                let id = i as u32;
                let err = self.reply(st, id, &t);
                let ok = err.is_empty();
                if let Some(r) = self.nc.replies.get_mut(&id) {
                    r.replying = !ok;
                    r.sent = ok;
                    r.error = err;
                }
                self.nc_refresh(st);
                if ok {
                    // ("Sent" for 2.5 s, then Reply again: NotificationReply)
                    self.send_later(st, 2500, super::M::SentDone(id));
                    if let Some(w) = &self.nc.win {
                        w.ui.invoke_take_keys();
                    }
                }
            }
            C::Draft(i, t) if i >= 0 => {
                if t.is_empty() {
                    self.drafts.remove(&(i as u32));
                } else {
                    self.drafts.insert(i as u32, t);
                }
            }
            C::Link(u) => super::open_link(&u),
            C::ClearAll => {
                self.nc.stacks.reset();
                self.nc_sweep(st);
                self.clear_all(st);
                nc("island.clear", json!({}));
            }
            C::Manage => {
                self.nc_close(st, true);
                nc("manage", json!({}));
            }
            C::Tab(i) => {
                self.nc.tab = i;
                nc("tab", json!({"tab": i}));
                self.nc_fine();
                self.nc_refresh(st);
            }
            C::CalStep(n) => {
                let p = &mut self.nc;
                if p.week {
                    p.selected = center::add_days(p.selected, 7 * n as i64);
                    p.shown = (p.selected.0, p.selected.1);
                } else {
                    p.shown = center::add_months(p.shown, n);
                }
                self.nc_ask_calendar();
                self.nc_refresh(st);
            }
            C::CalWeek(w) => {
                let p = &mut self.nc;
                p.week = w;
                if !w {
                    p.shown = (p.selected.0, p.selected.1);
                }
                self.nc_ask_calendar();
                self.nc_refresh(st);
            }
            C::CalPick(k) => {
                let mut it = k.split('-').filter_map(|x| x.parse::<i64>().ok());
                if let (Some(y), Some(m), Some(d)) = (it.next(), it.next(), it.next()) {
                    self.nc.selected = (y as i32, m as u32, d as u32);
                    self.nc_ask_calendar();
                    self.nc_refresh(st);
                }
            }
            // (TodoWidget: blanks aren't added)
            C::TodoAdd(t) if t.trim().is_empty() => {}
            C::TodoAdd(t) => nc("todo.add", json!({"text": t.trim()})),
            C::TodoToggle(k) => nc("todo.toggle", json!({"key": k})),
            C::TodoRemove(k) => nc("todo.remove", json!({"key": k})),
            C::TodoRestore => nc("todo.restore", json!({})),
            C::TodoRename(k, t) => nc("todo.rename", json!({"key": k, "text": t})),
            C::CalSave(d, every) => self.nc_cal_save(st, d, every),
            C::CalRemove(key, every) => {
                if self.nc_recurring(&key) && every < 0 {
                    if let Some(w) = &self.nc.win {
                        w.ui.invoke_cal_ask(2, "".into());
                    }
                    return;
                }
                nc("cal.remove", json!({"key": key, "every": every == 1}));
                if let Some(w) = &self.nc.win {
                    w.ui.invoke_cal_close();
                }
            }
            C::CalMove(key, day, every) => {
                let Some(to) = center::parse_key(&day) else { return };
                if self.nc_recurring(&key) && every < 0 {
                    // (this one, or every one? asked in its editor)
                    if let (Some(w), Some(it)) = (&self.nc.win, self.nc_item(&key)) {
                        w.ui.invoke_cal_edit(item(&it));
                        w.ui.invoke_cal_ask(3, day.as_str().into());
                    }
                    return;
                }
                nc("cal.move", json!({"key": key, "day": day, "every": every == 1}));
                if let Some(w) = &self.nc.win {
                    w.ui.invoke_cal_close();
                }
                self.nc.selected = to;
                self.nc_ask_calendar();
                self.nc_refresh(st);
            }
            C::CalRestore => nc("cal.restore", json!({})),
            C::FocusMode(i) => {
                self.nc.focus_mode = i;
                self.nc_fine();
                self.nc_refresh(st);
            }
            C::Act(a) => nc(&a, json!({})),
            C::Minute => self.nc_refresh(st),
            C::DigestLine(i) => {
                let app = self.nc.digest["lines"][i.max(0) as usize]["app"].as_str().unwrap_or("").to_string();
                if !app.is_empty() {
                    self.nc_open_group(st, &app);
                    self.nc_refresh(st);
                }
            }
            C::ShowGroup(key) => {
                let Some(w) = &self.nc.win else { return };
                let rows = w.ui.get_rows();
                let at = (0..rows.row_count()).find(|&i| rows.row_data(i).is_some_and(|r| r.gkey.as_str() == key.as_str()));
                if let Some(y) = at.and_then(|i| self.nc.cards.borrow().get(&(i as i32)).map(|c| c[0])) {
                    // (its header's room above the first card)
                    w.ui.invoke_scroll_list((y - 32.0).max(0.0));
                }
            }
            _ => {}
        }
    }

    /// Open an app's group (fanned out when it's a stack) and scroll to it
    fn nc_open_group(&mut self, st: &mut State, app: &str) {
        let groups = center::groups(&self.store.list, &self.nc.alerts);
        let Some(g) = groups.iter().find(|g| !g.island && g.app == app) else { return };
        let key = g.key();
        if g.items.len() > 1 && !self.nc.stacks.is_open(&key) {
            let still = self.nc.win.as_ref().is_some_and(|w| w.ui.global::<ui::Theme>().get_still());
            if let Some(w) = &self.nc.win {
                w.ui.invoke_fan();
            }
            self.nc.stacks.toggle(&key, g.items.len(), still, st.shell.look.material);
        }
        let to = st.shell.sender(NAME);
        slint::Timer::single_shot(Duration::from_millis(80), move || to(Box::new(C::ShowGroup(key))));
    }

    /// The digest's card, from what the host said: its state (0 none, 1
    /// summing up, 2 asking, 3 the lines, 4 failed), headline and detail
    fn nc_digest(&self) -> (i32, bool, String, String, Vec<ui::DigestLine>) {
        let d = &self.nc.digest;
        let model = s(&d["model"]);
        let offer = d["offer"].as_bool().unwrap_or(false);
        let lines: Vec<ui::DigestLine> = d["lines"]
            .as_array()
            .map(|a| a.iter().map(|l| ui::DigestLine { text: s(&l["text"]).into(), count: l["n"].as_i64().unwrap_or(0) as i32 }).collect())
            .unwrap_or_default();
        let (state, headline, detail) = digest_text(&s(&d["state"]), &model, &s(&d["text"]));
        (state, offer, headline, detail, lines)
    }

    /// An item of the chosen day, as the host sent it
    fn nc_item(&self, key: &str) -> Option<Value> {
        self.nc.calendar["items"].as_array()?.iter().find(|i| i["key"].as_str() == Some(key)).cloned()
    }

    fn nc_recurring(&self, key: &str) -> bool {
        self.nc_item(key).is_some_and(|i| i["recurring"].as_bool().unwrap_or(false))
    }

    /// The editor's Save (CalendarWidget editor.save): a title, times it can
    /// read; a repeating event asks "this or all?" first
    fn nc_cal_save(&mut self, st: &mut State, d: ui::NcDraft, every: i32) {
        let Some(w) = &self.nc.win else { return };
        let fail = |t: &str| w.ui.set_cal_error(t.into());
        let name = d.title.trim().to_string();
        if name.is_empty() {
            return fail("Give it a title.");
        }
        let Some(day) = center::parse_key(&d.day) else { return };
        let (start, end) = if d.todo {
            let blank = d.start.trim().is_empty();
            let t = if blank { -1 } else { center::minutes(&d.start) };
            if !blank && t < 0 {
                return fail("Use a time like 9:30 or 5pm, or leave it empty.");
            }
            (t, -1)
        } else if d.all_day {
            (0, 0)
        } else {
            let (a, b) = (center::minutes(&d.start), center::minutes(&d.end));
            if a < 0 || b < 0 {
                return fail("Use times like 9:30 or 5pm.");
            }
            // (not saved as a zero-length event with the typed end dropped)
            if b < a {
                return fail("The end is before the start.");
            }
            (a, b)
        };
        if !d.todo && !d.key.is_empty() && self.nc_recurring(&d.key) && every < 0 {
            w.ui.invoke_cal_ask(1, "".into());
            return;
        }
        w.ui.set_cal_error("".into());
        nc(
            "cal.save",
            json!({"key": d.key.as_str(), "todo": d.todo, "day": d.day.as_str(), "title": name, "allDay": d.all_day, "start": start, "end": end,
                   "alert": d.alert, "notes": d.notes.as_str(), "location": d.location.as_str(), "target": d.target.as_str(), "every": every == 1}),
        );
        w.ui.invoke_cal_close();
        // (the day it's on is the chosen one)
        self.nc.selected = day;
        if !self.nc.week {
            self.nc.shown = (day.0, day.1);
        }
        self.nc_ask_calendar();
        self.nc_refresh(st);
    }

    /// The glass under it (Glass): the panel's, or (no panel) each card's
    /// and the widgets' card, following the list's scroll; accessibility
    pub(super) fn nc_after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let cards = self.nc.cards.clone();
        let Some(w) = &mut self.nc.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !w.surface.mapped.get() {
            return;
        }
        // (all but the menu bar's strip, as Control Center: a click on another
        // item there opens it, where it only closed this; nothing while it
        // fades out: 24 Dec)
        let size = w.surface.logical_size();
        if self.nc_open && size != w.region && size.0 > 0 {
            st.set_input_region(&w.surface, Some(&[(0, 30, size.0 as i32, size.1 as i32 - 30)]));
            w.region = size;
        } else if !self.nc_open && w.region != (0, 0) {
            st.set_input_region(&w.surface, Some(&[]));
            w.region = (0, 0);
        }
        if !st.shell.plugin || st.shell.look.material {
            return;
        }
        let ui = &w.ui;
        let look = &st.shell.look;
        let o = ui.get_body_opacity();
        let (bx, by, bw, bh) = (ui.get_body_x(), ui.get_body_y(), ui.get_body_width(), ui.get_body_height());
        let mut shapes = Vec::new();
        if o > 0.002 {
            if !ui.get_bare() {
                // (as the panel: its own rectangle and corners on the way out of
                // the clock's box, or grown about the clock)
                let s = ui.get_body_scale();
                let (x, y, w, h) = theme::grown(bx, by, bw, bh, s, ui.get_body_ox(), 0.0);
                shapes.push(theme::glass_shape(look, x, y, w, h, ui.get_body_radius() * s, o, 1.0));
            } else {
                let pad = 16.0;
                let x = bx + pad;
                if ui.get_anything() {
                    let (top, scroll, lh) = (ui.get_list_top(), ui.get_list_scroll(), ui.get_list_height());
                    // what the list shows: its own clip, inside the panel's
                    // (the column scrolls too)
                    let (lo, hi) = (top.max(by + pad), (top + lh).min(by + bh - pad));
                    let rows = ui.get_rows();
                    // (bottom row first: the plugin draws each shape over the
                    // ones before, all from one copy of what's behind, so a
                    // card coming out from under the one above it, or a card
                    // peeking out of a stack, is covered where that one is)
                    for i in (0..rows.row_count()).rev() {
                        let Some(r) = rows.row_data(i) else { continue };
                        if r.kind == 2 {
                            continue;
                        }
                        let Some([y, h, cw, peek, sc, op, dx]) = cards.borrow().get(&(i as i32)).copied() else { continue };
                        // (8 px of room above the list for the close badges)
                        let v = 8.0 + y - scroll;
                        if op <= 0.002 || top + v > hi || top + v + h + peek < lo {
                            continue;
                        }
                        // (its turn as the panel opens; going with Clear all,
                        // the card and its stack about their middle)
                        let (dy, cs, cf) = (ui.invoke_row_y(i as i32), ui.invoke_row_scale(i as i32), ui.invoke_row_fade(i as i32));
                        if cf <= 0.002 {
                            continue;
                        }
                        // (swiped: with the card, fading as it, and cut at the
                        // panel's edge as the card is)
                        let cf = cf * (1.0 - 0.6 * (dx.abs() / cw.max(1.0)).min(1.0));
                        let edges = (bx, bx + bw);
                        let x = x + dx;
                        let front = stack::RBox::new(x, top + v + dy, cw, h, 18.0);
                        let (mx, my) = (x + cw / 2.0, front.y + (h + peek) / 2.0);
                        // the cards peeking out (no shadow: it fell over the
                        // front card's glass), then the card; each cut to
                        // what the list shows of it
                        for d in (1..=r.edges.max(0) as usize).rev() {
                            let Some((b, fade)) = stack::behind(front, d).scaled(cs, mx, my).between(edges.0, edges.1).and_then(|b| b.clipped(lo, hi)) else { continue };
                            let g = theme::glass_shape(look, b.x, b.y, b.w, b.h, b.r, o * fade * cf * stack::fade(d), 1.0);
                            shapes.push(theme::shadow_margin(g, 0.0));
                        }
                        // (fanning out: scaled about its foot, fading in)
                        let (sw, sh) = (cw * sc, h * sc);
                        let Some((b, fade)) = stack::RBox::new(x + (cw - sw) / 2.0, front.y + h - sh, sw, sh, 18.0 * sc).scaled(cs, mx, my).between(edges.0, edges.1).and_then(|b| b.clipped(lo, hi)) else { continue };
                        shapes.push(theme::glass_shape(look, b.x, b.y, b.w, b.h, b.r, o * fade * op * cf, 1.0));
                    }
                } else {
                    // (the empty card: the piece before the widgets')
                    let n = ui.get_widgets_piece() - 1;
                    let b = stack::RBox::new(x, ui.get_list_top() + ui.invoke_piece_y(n), bw - 2.0 * pad, 84.0, 18.0);
                    if let Some((b, fade)) = b.clipped(by + pad, by + bh - pad) {
                        shapes.push(theme::glass_shape(look, b.x, b.y, b.w, b.h, b.r, o * fade * ui.invoke_piece_fade(n), 1.0));
                    }
                }
                // the digest's card, and Summarise's chip beside Clear all
                // (cut to the panel's own clip, as the rows: on a short screen
                // the column scrolls, and empty glass stuck out of it; 24 Dec)
                let (lo, hi) = (by + pad, by + bh - pad);
                if ui.get_digest_shown() && ui.get_digest_h() > 0.0 {
                    let card = stack::RBox::new(x, ui.get_col_top() + ui.get_digest_y() + ui.invoke_digest_rise(), bw - 2.0 * pad, ui.get_digest_h(), 18.0);
                    if let Some((b, fade)) = card.clipped(lo, hi) {
                        shapes.push(theme::glass_shape(look, b.x, b.y, b.w, b.h, b.r, o * fade * ui.invoke_digest_fade(), 1.0));
                    }
                }
                // (the chips come with the title: clear-top has its rise)
                let title = o * ui.invoke_piece_fade(0);
                if ui.get_anything() && ui.get_digest_offer() {
                    let (cy, sw) = (ui.get_clear_top(), ui.get_summ_w());
                    let fade = ((cy - (by + pad) + 26.0) / 26.0).clamp(0.0, 1.0);
                    if fade > 0.0 {
                        shapes.push(theme::glass_shape(look, ui.get_summ_left(), cy, sw, 26.0, 13.0, title * fade, 1.0));
                    }
                }
                // Clear all's chip (fading as the list scrolls it away under the top)
                if ui.get_anything() {
                    let (cx, cy, cw) = (ui.get_clear_left(), ui.get_clear_top(), ui.get_clear_w());
                    let fade = ((cy - (by + pad) + 26.0) / 26.0).clamp(0.0, 1.0);
                    if fade > 0.0 {
                        shapes.push(theme::glass_shape(look, cx, cy, cw, 26.0, 13.0, title * fade, 1.0));
                    }
                }
                let (wy, ww, wh) = (ui.get_widgets_y(), bw - 2.0 * pad, ui.get_widgets_h());
                if wh > 0.0 {
                    let n = ui.get_widgets_piece();
                    let card = stack::RBox::new(x, by + wy, ww, wh, 36f32.min(ww.min(wh) / 2.0));
                    if let Some((b, fade)) = card.clipped(lo, hi) {
                        shapes.push(theme::glass_shape(look, b.x, b.y, b.w, b.h, b.r, o * fade * ui.invoke_piece_fade(n), 1.0));
                    }
                }
            }
        }
        let key = tessera_core::theme::glass_key(&shapes);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, &shapes);
            w.glass_sent = key;
        }
    }

    pub(super) fn nc_keyboard_left(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.nc_open && self.nc.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.nc_close(st, true);
        }
    }

    pub(super) fn nc_output_removed(&mut self, st: &mut State, name: &str) {
        if self.nc.win.as_ref().is_some_and(|w| w.output == name) {
            let was = self.nc_open;
            self.nc_close(st, was);
            let w = self.nc.win.take().unwrap();
            st.drop_surface(&w.surface);
        }
    }

    pub(super) fn nc_owns(&self, s: &Rc<Surface>) -> bool {
        self.nc.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s))
    }

    pub(super) fn nc_theme(&mut self, st: &mut State) {
        if let Some(w) = &mut self.nc.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            st.shell.glass.set(&w.output, NS, &[]);
            w.glass_sent.clear();
        }
        self.nc_sweep_off();
        // (the cards' places stay: a row that moves says its new one)
        self.nc_refresh(st);
    }

    pub(super) fn nc_quit(&self) {
        if let Some(w) = &self.nc.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

/// A calendar line from the shell: an event or a to-do
/// The digest card's state number, headline and detail, from the host's
/// state name, the model's name and what went wrong
pub(crate) fn digest_text(state: &str, model: &str, note: &str) -> (i32, String, String) {
    match state {
        "busy" if model.is_empty() => (1, "Summing up…".into(), String::new()),
        "busy" => (1, format!("Summing up with {model}…"), String::new()),
        "ask" => (2, tessera_core::services::ai::cloud_ask::question(model), "Only app names, titles and text are sent. Never pictures, buttons or private apps.".into()),
        "ready" => (3, String::new(), String::new()),
        "error" => (4, if note.is_empty() { "Couldn't sum up your notifications.".to_string() } else { note.to_string() }, String::new()),
        _ => (0, String::new(), String::new()),
    }
}

fn item(v: &Value) -> ui::NcItem {
    let b = |k: &str| v[k].as_bool().unwrap_or(false);
    ui::NcItem {
        event: v["kind"].as_str() != Some("todo"),
        title: s(&v["title"]).into(),
        sub: s(&v["sub"]).into(),
        color: color(v["color"].as_str().unwrap_or("#0a84ff")),
        done: b("done"),
        key: s(&v["key"]).into(),
        day: s(&v["day"]).into(),
        all_day: b("allDay"),
        start: s(&v["start"]).into(),
        end: s(&v["end"]).into(),
        location: s(&v["location"]).into(),
        notes: s(&v["notes"]).into(),
        alert: v["alert"].as_i64().unwrap_or(10) as i32,
        editable: b("editable"),
        movable: b("movable"),
        recurring: b("recurring"),
        account: b("account"),
        info: s(&v["info"]).into(),
        cal_line: s(&v["calLine"]).into(),
        link: s(&v["link"]).into(),
        service: s(&v["service"]).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bare_title_reads_on_a_light_wallpaper() {
        use crate::services::wallpaper::{WallTop, GRID};
        let light = WallTop::from_grid("/w.jpg", 16.0 / 9.0, vec![0.92; GRID * GRID]);
        let dark = WallTop::from_grid("/w.jpg", 16.0 / 9.0, vec![0.08; GRID * GRID]);
        let rect = (1500.0, 40.0, 340.0, 28.0);
        assert!(title_dark(Some(&light), (1920.0, 1080.0), rect));
        assert!(!title_dark(Some(&dark), (1920.0, 1080.0), rect));
        // (not measured yet: white, as before)
        assert!(!title_dark(None, (1920.0, 1080.0), rect));
    }

    #[test]
    fn rows_fan_out_from_where_the_stack_was() {
        let e = |kind, fan, fold| Entry { kind, group: 0, item: 0, count: 1, open: true, edges: 0, fan, fold, first: false, last: false };
        // the front card and other rows: as they are
        assert_eq!(row_fan(&e(Kind::Note, 0, false), 4, false), Fan { from: 0.0, shrink: 1.0, dim: 1.0, delay: 0 });
        // the header fades in from nothing
        assert_eq!(row_fan(&e(Kind::Header, 1, false), 4, true), Fan { from: 0.0, shrink: 1.0, dim: 0.0, delay: 0 });
        // each card starts as it peeked out: 8 px, then 6, then nothing;
        // 8 px narrower a side a step; fainter; one after another
        let c: Vec<Fan> = (1..4).map(|k| row_fan(&e(Kind::Note, k, false), 4, false)).collect();
        assert_eq!(c.iter().map(|f| f.from).collect::<Vec<_>>(), vec![8.0, 6.0, 0.0]);
        assert!((340.0 * c[0].shrink - 324.0).abs() < 1e-3 && (340.0 * c[1].shrink - 308.0).abs() < 1e-3);
        assert_eq!(c.iter().map(|f| f.dim).collect::<Vec<_>>(), vec![0.8, 0.6, 0.6]);
        assert_eq!(c.iter().map(|f| f.delay).collect::<Vec<_>>(), vec![0, 24, 48]);
        // Material's list is 360 wide; folding, the last card goes first
        assert!((360.0 * row_fan(&e(Kind::Alert, 1, false), 4, true).shrink - 344.0).abs() < 1e-3);
        let f: Vec<i32> = (1..4).map(|k| row_fan(&e(Kind::Note, k, true), 4, false).delay).collect();
        assert_eq!(f, vec![48, 24, 0]);
        // (Material's own)
        let f: Vec<i32> = (1..4).map(|k| row_fan(&e(Kind::Note, k, true), 4, true).delay).collect();
        assert_eq!(f, vec![40, 20, 0]);
    }

    #[test]
    fn the_front_card_folds_to_where_it_ends_up() {
        let e = |open, fan| Entry { kind: Kind::Note, group: 0, item: 0, count: if open { 1 } else { 4 }, open, edges: 0, fan, fold: false, first: false, last: false };
        // folded: the count, its own gap; open: neither
        assert_eq!(front_as_folded(&e(false, 0), 2, 4, false, 8.0), (8.0, 3));
        assert_eq!(front_as_folded(&e(true, 0), 3, 4, false, 6.0), (6.0, 0));
        // folding: as it will be, the list's first card with no gap
        assert_eq!(front_as_folded(&e(true, 0), 3, 4, true, 6.0), (8.0, 3));
        assert_eq!(front_as_folded(&e(true, 0), 1, 4, true, 6.0), (0.0, 3));
        // the cards behind it go into the stack with their own
        assert_eq!(front_as_folded(&e(true, 2), 5, 4, true, 6.0), (6.0, 0));
    }

    #[test]
    fn its_own_panel_only_when_solid_or_asked() {
        assert!(bare(&json!({}), false, 0.0));
        assert!(!bare(&json!({"notificationCenter": {"background": true}}), false, 0.0));
        assert!(!bare(&json!({"appearance": {"glass": "solid"}}), false, 0.0));
        assert!(!bare(&json!({"appearance": {"reduceTransparency": true}}), false, 0.0));
        assert!(!bare(&json!({"appearance": {"glass": "custom", "glassSolid": 1.0}}), false, 0.0));
        // Material: always its panel, however see-through
        assert!(!bare(&json!({}), true, 0.0));
        assert!(!bare(&json!({}), true, 0.5));
        assert!(!bare(&json!({}), true, 1.0));
    }

    /// The island sends an icon's name; the card draws its glyph (the name
    /// itself drew as an empty badge)
    #[test]
    fn alert_glyphs_from_names() {
        let usb = alert_glyph("usb");
        assert_eq!(usb, crate::icons::glyph("usb"));
        assert_eq!(usb.chars().count(), 1);
        assert!(('\u{e000}'..='\u{f8ff}').contains(&usb.chars().next().unwrap()));
        // already a glyph: kept; unknown or empty: the bell
        assert_eq!(alert_glyph(&usb), usb);
        assert_eq!(alert_glyph("no-such-icon"), crate::icons::glyph("bell"));
        assert_eq!(alert_glyph(""), crate::icons::glyph("bell"));
    }

    /// The timing log names a card's act by kind and id, never its text
    #[test]
    fn card_acts_in_the_log() {
        assert_eq!(act_name(&C::Close(3)).as_deref(), Some("close 3"));
        assert_eq!(act_name(&C::Action(-2, "secret-key".into())).as_deref(), Some("action -2"));
        assert_eq!(act_name(&C::ClearAll).as_deref(), Some("clear-all"));
        assert_eq!(act_name(&C::ClearGroup("Ann's app".into())).as_deref(), Some("clear-group"));
        assert!(act_name(&C::Minute).is_none());
    }

    #[test]
    fn the_digest_card_says_what_it_does() {
        assert_eq!(digest_text("idle", "", "").0, 0);
        assert_eq!(digest_text("busy", "", "").1, "Summing up…");
        assert_eq!(digest_text("busy", "llama3.2", "").1, "Summing up with llama3.2…");
        let (n, head, detail) = digest_text("ask", "Claude", "");
        assert_eq!((n, head.as_str()), (2, "Send to Claude?"));
        assert!(detail.contains("Never pictures"));
        assert_eq!(digest_text("ready", "x", "").0, 3);
        assert_eq!(digest_text("error", "", "Rate limited").1, "Rate limited");
        assert_eq!(digest_text("error", "", "").1, "Couldn't sum up your notifications.");
    }

    #[test]
    fn colours_from_the_shell() {
        assert_eq!(color("#ff0000"), slint::Color::from_rgb_u8(255, 0, 0));
        assert_eq!(color("#80ff0000"), slint::Color::from_argb_u8(0x80, 255, 0, 0));
        assert_eq!(color(""), slint::Color::from_rgb_u8(0x0a, 0x84, 0xff));
        assert_eq!(escape("a<b>&"), "a&lt;b&gt;&amp;");
    }
}
