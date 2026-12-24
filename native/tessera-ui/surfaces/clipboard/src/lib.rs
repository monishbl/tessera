//! The clipboard history (rust.surfaces: clipboard), Super+V: search, pins,
//! picture previews. Enter pastes into the window you were in, Shift+Enter
//! only copies, Alt+Enter pastes as plain text, Ctrl+P pins, Delete removes,
//! Tab switches All / Text / Images. Entries are grouped by when they were
//! copied; Images is a two-column grid. Compare
//! shell/modules/clipboard/ClipboardPanel.qml, shell/services/Clipboard.qml
//! and shell/glass/Dialog.qml.
//!
//! It opens as the QML one did, through Panels ("clipboard"): RustUi.qml
//! forwards the open and close (src/shell.rs). The history comes from the
//! clipboard service (src/services/clipboard.rs); pins are the shell's
//! (state.json), changed through it (`shell::ask("clipboard.pin", …)`).
//!
//! Differences from the QML: Material draws its own tonal surface (no glass),
//! as the menu bar does; the dialog doesn't stretch when dragged (Dialog's
//! ElasticGrab); Material's empty-state shape is an outline
//! (src/surfaces/shapes.rs).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

use tessera_core::services::clipboard::{self as clip, Filter, History, Pin, Previews, Row};
use tessera_core::services::hypr::Glass;
use tessera_core::shell::{Command, Part};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use slint::platform::Key;
use slint::{ComponentHandle, SharedString};
use tessera_core::rows::Rows;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::{Any, TypeId};
use std::rc::Rc;
use std::time::Duration;

const NAME: &str = "clipboard";
pub const NS: &str = "tessera:clipboard";
/// how long it stays closed before its window goes (made again on opening):
/// five minutes, as the emoji picker's, so reopening within them is quick (a
/// new window took ~40 ms to make and ~30 ms more to draw its first frame)
const RETIRE_SECS: u64 = 300;
const WIDTH: f32 = 560.0;
const KINDS: [Filter; 3] = [Filter::All, Filter::Text, Filter::Images];

enum M {
    Key(String, bool, bool, bool),
    Edited(String),
    Hovered(i32),
    Activate(i32, bool, bool),
    Pin(i32),
    Remove(i32),
    SetKind(i32),
    ClearClicked,
    ClearLeft,
    Scrolled(f32),
    /// 900 ms without the list moving: the scroll indicator may go
    ScrollIdle,
    /// closed long enough (its opening's number): the window goes
    Retire(u32),
    Dismissed,
    Closed,
    /// waited long enough for the history and its first pictures: open
    ShowAnyway(u32),
}

// ── Layout ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Heading,
    Row,
    Tile,
}

/// One thing in the scrolled area, placed
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub kind: ItemKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// its row (for a heading, the first row under it)
    pub row: usize,
    pub first: bool,
    pub last: bool,
}

/// The sections: (title, first row, how many)
pub fn groups(rows: &[Row]) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        match out.last_mut() {
            Some(g) if g.0 == r.section => g.2 += 1,
            _ => out.push((r.section.clone(), i, 1)),
        }
    }
    out
}

/// Grid tiles: two a row
pub fn cell(width: f32) -> (f32, f32) {
    let w = ((width - 8.0) / 2.0).floor();
    (w, (w * 0.72).round())
}

/// Where everything goes: the list (a heading where the section changes,
/// rows 44 px, pictures 168, 2 apart), or the grid (a heading, then two
/// tiles a row, 8 apart). Headings: Material 16 above / 8 below a 16 px
/// line, Glass 12 / 4 round 14 (none above the first)
pub fn layout(rows: &[Row], grid: bool, width: f32, material: bool) -> (Vec<Placed>, f32) {
    let mut out = Vec::new();
    let mut y = 0.0;
    let heading = |first: bool| (if first { 0.0 } else if material { 16.0 } else { 12.0 }) + if material { 16.0 + 8.0 } else { 14.0 + 4.0 };
    let gs = groups(rows);
    if grid {
        let (cw, ch) = cell(width);
        for (gi, (_, start, n)) in gs.iter().enumerate() {
            let h = heading(gi == 0);
            out.push(Placed { kind: ItemKind::Heading, x: 0.0, y, w: width, h, row: *start, first: true, last: false });
            y += h;
            for k in 0..*n {
                let (c, r) = (k % 2, k / 2);
                out.push(Placed { kind: ItemKind::Tile, x: c as f32 * (cw + 8.0), y: y + r as f32 * (ch + 8.0), w: cw, h: ch, row: start + k, first: k < 2, last: k + 2 >= *n });
            }
            let lines = n.div_ceil(2);
            y += lines as f32 * ch + (lines.max(1) - 1) as f32 * 8.0;
        }
        return (out, y);
    }
    for (i, r) in rows.iter().enumerate() {
        let first = i == 0 || rows[i - 1].section != r.section;
        let last = i + 1 == rows.len() || rows[i + 1].section != r.section;
        if first {
            let h = heading(i == 0);
            out.push(Placed { kind: ItemKind::Heading, x: 0.0, y, w: width, h, row: i, first, last: false });
            y += h;
        }
        let h = if r.image.is_some() { 168.0 } else { 44.0 };
        out.push(Placed { kind: ItemKind::Row, x: 0.0, y, w: width, h, row: i, first, last });
        y += h + 2.0;
    }
    (out, (y - 2.0).max(0.0))
}

/// Arrow keys: up and down the list; in the grid also left and right, and
/// up and down a row (into the section above or below), as the QML's move()
pub fn step(rows: &[Row], sel: usize, dx: i32, dy: i32, grid: bool) -> usize {
    if rows.is_empty() {
        return 0;
    }
    let last = rows.len() as i64 - 1;
    let sel = sel.min(rows.len() - 1);
    if !grid {
        return (sel as i64 + dy as i64).clamp(0, last) as usize;
    }
    if dx != 0 {
        return (sel as i64 + dx as i64).clamp(0, last) as usize;
    }
    let gs = groups(rows);
    let Some(gi) = gs.iter().position(|g| sel >= g.1 && sel < g.1 + g.2) else { return sel };
    let (_, start, n) = gs[gi];
    let col = (sel - start) % 2;
    if dy > 0 {
        if sel + 2 < start + n {
            sel + 2
        } else if (sel - start) / 2 < (n - 1) / 2 {
            start + n - 1 // the shorter last row
        } else if let Some(next) = gs.get(gi + 1) {
            next.1 + col.min(next.2 - 1)
        } else {
            sel
        }
    } else if sel >= start + 2 {
        sel - 2
    } else if gi > 0 {
        let p = &gs[gi - 1];
        let last_row = p.1 + (p.2 - 1) / 2 * 2;
        (last_row + col).min(p.1 + p.2 - 1)
    } else {
        sel
    }
}

/// The scroll that shows the chosen row: just enough (the list), or with
/// 24 px above it (the grid); `bottom`: room the toolbar takes
pub fn reveal(items: &[Placed], sel: usize, scroll: f32, height: f32, bottom: f32, grid: bool, total: f32) -> f32 {
    let Some(it) = items.iter().find(|p| p.kind != ItemKind::Heading && p.row == sel) else { return scroll };
    // (a section's first row brings its title along)
    let top = items.iter().find(|p| p.kind == ItemKind::Heading && p.row == sel && !grid).map_or(it.y, |h| h.y);
    let s = if top < scroll {
        if grid { (it.y - 24.0).max(0.0) } else { top }
    } else if it.y + it.h > scroll + height - bottom {
        it.y + it.h - height + bottom + if grid { 8.0 } else { 0.0 }
    } else {
        scroll
    };
    s.clamp(0.0, (total + bottom - height).max(0.0))
}

/// The keys it takes from the field (the rest edit the search): Left and
/// Right only in the grid (in the list they move the cursor); Delete only
/// as `delete_removes` says
pub fn handles(text: &str, ctrl: bool, grid: bool) -> bool {
    let k = |key: Key| text == SharedString::from(key).as_str();
    k(Key::Escape) || k(Key::Return) || k(Key::UpArrow) || k(Key::DownArrow) || k(Key::Tab) || (grid && (k(Key::LeftArrow) || k(Key::RightArrow))) || (ctrl && text.eq_ignore_ascii_case("p"))
}

/// Does Delete remove the selected entry (#1035)? Shift+Delete always; plain
/// Delete only with nothing in the search or the caret at its end with no
/// text selected, where it would delete nothing: else it edits the search
/// (it removed the entry, with no undo, while a typo was being fixed)
pub fn delete_removes(shift: bool, search: &str, caret: i32, anchor: i32) -> bool {
    shift || search.is_empty() || (caret == anchor && usize::try_from(caret).is_ok_and(|c| c >= search.len()))
}

// ── The part ─────────────────────────────────────────────────────────────

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::ClipboardPanel,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    /// the list's items, handed to the window once (changed in place)
    items: Rows<ui::CItem>,
}

#[derive(Default)]
pub struct Clipboard {
    win: Option<Win>,
    open: bool,
    /// the history as last read, with what was changed here since
    history: History,
    previews: Previews,
    kind: usize,
    query: String,
    sel: usize,
    confirm: bool,
    rows: Vec<Row>,
    items: Vec<Placed>,
    total: f32,
    scroll: f32,
    later: slint::Timer,
    /// opened, waiting to show until the history and the pictures of its
    /// first rows are here (so glass, rows and pictures come in together)
    waiting: bool,
    opening: u32,
    show_timer: slint::Timer,
    /// the frame that first draws it opening: its glass waits until that
    /// one is on screen (the glass never shows empty)
    glass_from: u32,
    /// the pictures as Slint images, kept from open to open (their
    /// textures stay uploaded)
    images: std::collections::HashMap<std::path::PathBuf, slint::Image>,
    retire_timer: slint::Timer,
    /// the scroll indicator shows for 900 ms after the list moves
    /// (ScrollIndicator.qml's idle timer)
    scroll_timer: slint::Timer,
}

impl Clipboard {
    fn grid(&self) -> bool {
        KINDS[self.kind] == Filter::Images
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
        let ui = ui::ClipboardPanel::new().expect("ClipboardPanel");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        // (Material: the kit's icons as Material Symbols)
        ui.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
        let to = st.shell.sender(NAME);
        {
            let (to, weak) = (to.clone(), ui.as_weak());
            ui.on_key(move |text, shift, alt, ctrl, search, caret, anchor| {
                let grid = weak.upgrade().is_some_and(|u| u.get_grid());
                let ok = if text == SharedString::from(Key::Delete) { delete_removes(shift, &search, caret, anchor) } else { handles(&text, ctrl, grid) };
                if ok {
                    to(Box::new(M::Key(text.to_string(), shift, alt, ctrl)));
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
        on!(on_activate, |i, p, c| M::Activate(i, p, c));
        on!(on_pin, |i| M::Pin(i));
        on!(on_remove, |i| M::Remove(i));
        on!(on_set_kind, |i| M::SetKind(i));
        on!(on_clear_clicked, | | M::ClearClicked);
        on!(on_clear_left, | | M::ClearLeft);
        on!(on_scrolled, |y| M::Scrolled(y));
        on!(on_dismissed, | | M::Dismissed);
        on!(on_closed, | | M::Closed);
        ui.set_empty_outline(crate::surfaces::shapes::outline("cookie9").into());
        let items = Rows::new();
        ui.set_items(items.model());
        ui.show().expect("show clipboard");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: output.into(), surface, ui, a11y, glass_sent: String::new(), items });
        true
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        let output = screen.or_else(|| self.win.as_ref().map(|w| w.output.clone())).or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        if !crate::perf::time(|| "clip open window".into(), || self.window(st, &output)) {
            return;
        }
        st.shell.want("clipboard");
        // (its pictures are decoded now, and only while it's open: #844)
        crate::perf::time(|| "clip open refresh".into(), || clip::panel_open(true));
        // (the shell's Clipboard stamps new entries with the time they came)
        crate::shell::ask("clipboard.refresh", serde_json::json!([]));
        if let Some(h) = st.shell.get::<History>() {
            self.history = h.clone();
        }
        if let Some(p) = st.shell.get::<Previews>() {
            self.previews = p.clone();
        }
        crate::perf::time(|| "clip open images".into(), || self.keep_images());
        self.open = true;
        self.kind = 0;
        self.query.clear();
        self.sel = 0;
        self.confirm = false;
        self.scroll = 0.0;
        let w = self.win.as_ref().unwrap();
        w.ui.invoke_open();
        w.ui.set_list_y(0.0);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        crate::perf::time(|| "clip open show".into(), || w.surface.show(0, 0));
        crate::perf::time(|| "clip open rebuild".into(), || self.rebuild(st));
        self.waiting = true;
        self.opening = self.opening.wrapping_add(1);
        let (to, n) = (st.shell.sender(NAME), self.opening);
        self.show_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(250), move || to(Box::new(M::ShowAnyway(n))));
        self.show_when_ready(st, false);
    }

    /// Show it once what its first screen shows is here: the history, and
    /// the pictures of the rows in view (or when waiting ran out)
    fn show_when_ready(&mut self, st: &State, anyway: bool) {
        if !self.waiting || !self.open {
            return;
        }
        let rows_here = st.shell.get::<History>().is_some();
        let pictures_here = self.items.iter().filter(|p| p.y < 480.0).all(|p| self.rows[p.row].image.as_ref().map_or(true, |i| self.previews.0.contains_key(i)));
        if !anyway && !(rows_here && pictures_here) {
            return;
        }
        self.waiting = false;
        self.show_timer.stop();
        if let Some(w) = &self.win {
            self.glass_from = w.surface.rendered.get().wrapping_add(1);
            w.ui.set_shown(true);
        }
    }

    fn close(&mut self, tell: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        // (its pictures go a while after: clip::KEEP_AFTER_CLOSE)
        clip::panel_open(false);
        // (closed before it showed: no closing animation will ever call
        // closed(), so it's hidden here; it stayed mapped, an invisible layer
        // taking every click; audit #136)
        let mut never_shown = std::mem::take(&mut self.waiting);
        self.show_timer.stop();
        if let Some(w) = &self.win {
            w.ui.set_shown(false);
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.layer.commit();
            // (or told to show, and closed before its first frame: it never moved)
            never_shown |= w.ui.get_openness() <= 0.001;
            if never_shown {
                w.surface.hide();
            }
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
        // (a hidden layer stays in Hyprland's list: closed for a while, the
        // window goes, and is made again at the next open)
        let (to, n) = (st.shell.sender(NAME), self.opening);
        self.retire_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(RETIRE_SECS), move || to(Box::new(M::Retire(n))));
    }

    /// Still closed since then: the window goes
    fn retire(&mut self, st: &mut State, n: u32) {
        if self.open || n != self.opening {
            return;
        }
        if let Some(w) = self.win.take() {
            st.shell.glass.set(&w.output, NS, &[]);
            st.drop_surface(&w.surface);
        }
    }

    /// The rows for the search and filter, laid out, into the window
    fn rebuild(&mut self, st: &State) {
        self.rows = clip::filtered(&self.history, &self.query, KINDS[self.kind], crate::util::now_ms());
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
        let grid = self.grid();
        let (items, total) = layout(&self.rows, grid, WIDTH, st.shell.look.material);
        self.items = items;
        self.total = total;
        self.push_items();
        self.push(st);
    }

    /// A Slint image for each picture (made once: the same image keeps its
    /// texture), the ones no longer listed forgotten
    fn keep_images(&mut self) {
        let p = &self.previews.0;
        self.images.retain(|k, _| p.contains_key(k));
        for (k, px) in p {
            self.images.entry(k.clone()).or_insert_with(|| slint::Image::from_rgba8(px.clone()));
        }
    }

    fn push_items(&self) {
        let Some(w) = &self.win else { return };
        let now = crate::util::now_ms();
        let items: Vec<ui::CItem> = self
            .items
            .iter()
            .map(|p| {
                let r = &self.rows[p.row];
                let (image, has_image, aspect) = match r.image.as_ref().and_then(|i| self.previews.0.get(i).map(|px| (i, px))) {
                    Some((i, px)) => (self.images.get(i).cloned().unwrap_or_else(|| slint::Image::from_rgba8(px.clone())), true, px.width() as f32 / px.height().max(1) as f32),
                    None => (slint::Image::default(), false, 0.0),
                };
                let text = clip::norm(&r.text);
                // a picture's type, size and time, beside it (and the only
                // thing shown for one that can't be decoded)
                let detail = match &r.image {
                    Some(path) => {
                        let when = match &r.pin {
                            Some(pin) => pin.source.as_ref().and_then(|s| self.history.stamps.get(s)).copied().filter(|t| *t > 0).map(|t| clip::section_for(t, now)).unwrap_or_default(),
                            None => r.section.clone(),
                        };
                        // (a pin has no cliphist label: its file's size)
                        let bytes = if r.pin.is_some() { std::fs::metadata(path).ok().map(|m| m.len()) } else { None };
                        picture_detail(&text, Some(path.as_path()), bytes, &when)
                    }
                    None => String::new(),
                };
                let is_color = r.image.is_none() && clip::is_color(&r.text);
                let swatch = if is_color { u32::from_str_radix(&text.trim()[1..], 16).map(|v| slint::Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)).unwrap_or_default() } else { Default::default() };
                ui::CItem {
                    kind: match p.kind {
                        ItemKind::Heading => 0,
                        ItemKind::Row => 1,
                        ItemKind::Tile => 2,
                    },
                    x: p.x,
                    y: p.y,
                    w: p.w,
                    h: p.h,
                    index: p.row as i32,
                    title: r.section.as_str().into(),
                    icon: if clip::is_link(&r.text) { "\u{e2e2}" } else { "\u{e484}" }.into(),
                    text: text.into(),
                    is_color,
                    swatch,
                    image,
                    has_image,
                    picture: r.image.is_some(),
                    detail: detail.into(),
                    aspect,
                    pinned: r.pinned(),
                    first: p.first,
                    last: p.last,
                }
            })
            .collect();
        w.items.set(items);
        w.ui.set_items_height(self.total);
    }

    fn push(&self, _st: &State) {
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        ui.set_sel(self.sel as i32);
        ui.set_count(self.rows.len() as i32);
        ui.set_kind(self.kind as i32);
        ui.set_grid(self.grid());
        ui.set_history_count(self.history.entries.len() as i32);
        // only pins listed: a line under them says nothing has been copied
        ui.set_history_empty(history_empty(&self.rows, &self.query));
        ui.set_confirm_clear(self.confirm);
        ui.set_query(self.query.trim().into());
        let r = self.rows.get(self.sel);
        ui.set_sel_image(r.is_some_and(|r| r.image.is_some()));
        ui.set_sel_pinned(r.is_some_and(|r| r.pinned()));
        ui.set_empty_outline(crate::surfaces::shapes::outline(if self.query.trim().is_empty() { "cookie9" } else { "clover4" }).into());
    }

    fn reveal(&mut self) {
        let Some(w) = &self.win else { return };
        let h = w.ui.get_list_height();
        let bottom = if w.ui.get_count() > 0 && material(w) { 64.0 + 12.0 } else { 0.0 };
        let s = reveal(&self.items, self.sel, self.scroll, h, bottom, self.grid(), self.total);
        if s != self.scroll {
            self.scroll = s;
            w.ui.set_list_y(-s);
        }
    }

    fn select(&mut self, st: &State, i: usize) {
        self.sel = i.min(self.rows.len().saturating_sub(1));
        self.push(st);
        self.reveal();
    }

    /// Enter pastes into the app; Shift only copies; Alt pastes plain text
    fn activate(&mut self, i: usize, plain: bool, copy_only: bool) {
        let Some(r) = self.rows.get(i).cloned() else { return };
        self.close(true);
        std::thread::spawn(move || {
            let asked = std::time::Instant::now();
            // (the paste waits for the copy: a picture decoded from the
            // history can take longer than the panel's 180 ms, and the paste
            // then put in what was on the clipboard before)
            if !copy_blocking(&r, plain) || copy_only {
                return;
            }
            std::thread::sleep(Duration::from_millis(180).saturating_sub(asked.elapsed())); // (the panel lets go of the keyboard first)
            tessera_core::util::paste_shortcut(&tessera_core::util::active_class());
        });
    }

    fn toggle_pin(&mut self, st: &State, i: usize) {
        let Some(r) = self.rows.get(i).cloned() else { return };
        match (&r.pin, &r.entry) {
            (Some(p), _) => {
                crate::shell::ask("clipboard.unpin", serde_json::json!([pin_json(p)]));
                self.history.pins.retain(|x| x != p);
            }
            (None, Some(e)) => {
                let image = e.image.as_ref().map(|p| p.to_string_lossy().into_owned());
                crate::shell::ask("clipboard.pin", serde_json::json!([{"id": e.id, "text": e.text, "image": image.clone().unwrap_or_default()}]));
                // (until the shell has it: the shell keeps the whole text and a copy of the picture)
                self.history.pins.insert(0, Pin { text: image.is_none().then(|| e.text.clone()), image, source: Some(e.id.clone()) });
            }
            _ => return,
        }
        self.reread_soon(st);
        self.rebuild(st);
    }

    fn remove(&mut self, st: &State, i: usize) {
        let Some(r) = self.rows.get(i).cloned() else { return };
        if let Some(p) = &r.pin {
            crate::shell::ask("clipboard.unpin", serde_json::json!([pin_json(p)]));
            self.history.pins.retain(|x| x != p);
        } else if let Some(e) = &r.entry {
            crate::util::pipe_to(&["cliphist", "-db-path", &clip::db_path(), "delete"], format!("{}\t{}\n", e.id, e.text).into_bytes());
            if let Some(img) = &e.image {
                let _ = std::fs::remove_file(img);
            }
            self.history.entries.retain(|x| x.id != e.id);
        }
        self.reread_soon(st);
        self.rebuild(st);
    }

    fn clear(&mut self, st: &State) {
        let _ = std::process::Command::new("cliphist").args(["-db-path", &clip::db_path(), "wipe"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|mut c| std::thread::spawn(move || c.wait()));
        if let Ok(rd) = std::fs::read_dir(clip::preview_dir()) {
            for e in rd.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        self.history.entries.clear();
        self.confirm = false;
        self.rebuild(st);
    }

    /// The shell writes pins a moment later: read the history again then
    fn reread_soon(&mut self, _st: &State) {
        self.later.start(slint::TimerMode::SingleShot, Duration::from_millis(1500), clip::refresh);
    }

    fn key(&mut self, st: &State, text: &str, shift: bool, alt: bool, ctrl: bool) {
        let is = |key: Key| text == SharedString::from(key).as_str();
        if is(Key::Escape) {
            self.close(true);
        } else if is(Key::Tab) {
            self.set_kind(st, (self.kind + 1) % KINDS.len());
        } else if is(Key::UpArrow) || is(Key::DownArrow) {
            let s = step(&self.rows, self.sel, 0, if is(Key::UpArrow) { -1 } else { 1 }, self.grid());
            self.select(st, s);
        } else if is(Key::LeftArrow) || is(Key::RightArrow) {
            let s = step(&self.rows, self.sel, if is(Key::LeftArrow) { -1 } else { 1 }, 0, self.grid());
            self.select(st, s);
        } else if is(Key::Return) {
            self.activate(self.sel, alt, shift);
        } else if is(Key::Delete) {
            self.remove(st, self.sel);
        } else if ctrl && text.eq_ignore_ascii_case("p") {
            self.toggle_pin(st, self.sel);
        }
    }

    /// All / Text / Images (the choice stays where it was, within the new
    /// rows, as the QML's)
    fn set_kind(&mut self, st: &State, k: usize) {
        self.kind = k.min(KINDS.len() - 1);
        self.scroll = 0.0;
        if let Some(w) = &self.win {
            w.ui.set_list_y(0.0);
        }
        self.rebuild(st);
        self.reveal();
    }
}

fn material(w: &Win) -> bool {
    w.ui.global::<ui::Theme>().get_material()
}

/// A pin as the shell keeps it (Clipboard.unpin finds it by its text or picture)
fn pin_json(p: &Pin) -> serde_json::Value {
    let mut v = serde_json::Map::new();
    if let Some(t) = &p.text {
        v.insert("text".into(), t.clone().into());
    }
    if let Some(i) = &p.image {
        v.insert("image".into(), i.clone().into());
    }
    if let Some(s) = &p.source {
        v.insert("source".into(), s.clone().into());
    }
    v.into()
}

/// Onto the clipboard: a history entry decoded from cliphist (plain: as text
/// only), a pinned picture's file, or a pinned text (through wl-copy's input,
/// never its command line); here until wl-copy has it, true when it did (on
/// a thread)
fn copy_blocking(r: &Row, plain: bool) -> bool {
    use std::process::{Command, Stdio};
    if let Some(e) = &r.entry {
        let (id, db, text) = (e.id.clone(), clip::db_path(), e.image.is_none());
        let Ok(mut dec) = Command::new("cliphist").args(["-db-path", &db, "decode", &id]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return false };
        let mut args = vec![];
        if plain && text {
            args = vec!["--type", "text/plain"];
        }
        let copied = dec.stdout.take().is_some_and(|out| Command::new("wl-copy").args(&args).stdin(Stdio::from(out)).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()));
        dec.wait().is_ok_and(|s| s.success()) && copied
    } else if let Some(img) = &r.image {
        // (the file is wl-copy's input as it is: never read whole on the UI thread)
        let Ok(f) = std::fs::File::open(img) else { return false };
        // (its type said: guessing it needs xdg-mime, without which a picture went as text)
        let mut cmd = Command::new("wl-copy");
        if let Some(t) = image_type(&img.to_string_lossy()) {
            cmd.args(["--type", t]);
        }
        cmd.stdin(Stdio::from(f)).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    } else {
        tessera_core::util::pipe_to_wait(&["wl-copy", "--type", "text/plain"], r.text.as_bytes())
    }
}

/// A size as the panel says it: "512 B", "31 KiB", "2.4 MiB"
pub fn human_size(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    if b < K {
        format!("{bytes} B")
    } else if b < K * K {
        format!("{} KiB", (b / K).round() as u64)
    } else if b < K * K * K {
        format!("{:.1} MiB", b / (K * K))
    } else {
        format!("{:.1} GiB", b / (K * K * K))
    }
}

/// What a picture row says beside (or, undecoded, instead of) its preview:
/// its type, size in pixels and bytes and when it was copied, as much as is
/// known: "PNG · 640×480 · 31 KiB · 2 hours ago". `label` is cliphist's
/// "[[ binary data 31 KiB png 640x480 ]]" (a history entry), `path` the
/// picture's file (its type by name when the label has none), `bytes` the
/// file's size (a pin: no label), `when` its section ("Earlier": no time)
pub fn picture_detail(label: &str, path: Option<&std::path::Path>, bytes: Option<u64>, when: &str) -> String {
    let (mut kind, mut dims, mut size) = (None::<String>, None::<String>, None::<String>);
    if let Some(rest) = label.trim().strip_prefix("[[ binary data ") {
        let words: Vec<&str> = rest.trim_end_matches("]]").split_whitespace().collect();
        let mut i = 0;
        while i < words.len() {
            let w = words[i];
            let unit = words.get(i + 1).copied().filter(|u| matches!(*u, "B" | "KiB" | "MiB" | "GiB" | "KB" | "MB" | "GB"));
            if let (Some(u), true) = (unit, w.parse::<f64>().is_ok()) {
                size = Some(format!("{w} {u}"));
                i += 2;
                continue;
            }
            if let Some((a, b)) = w.split_once('x') {
                if !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit()) {
                    dims = Some(format!("{a}\u{d7}{b}"));
                    i += 1;
                    continue;
                }
            }
            if kind.is_none() {
                let t = w.rsplit('/').next().unwrap_or(w);
                if t.bytes().next().is_some_and(|c| c.is_ascii_alphabetic()) && t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'+') {
                    kind = Some(t.to_ascii_uppercase());
                }
            }
            i += 1;
        }
    }
    if kind.is_none() {
        kind = path.and_then(|p| p.to_str()).and_then(image_type).map(|t| t.trim_start_matches("image/").to_ascii_uppercase());
    }
    if size.is_none() {
        size = bytes.map(human_size);
    }
    let when = (!when.is_empty() && when != "Earlier").then(|| when.to_string());
    [kind, dims, size, when].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ")
}

/// A picture's type by its name ("a.png": image/png); None: unknown
pub fn image_type(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// Pins listed but nothing copied (without a search: a search's misses are
/// its own message)
pub fn history_empty(rows: &[Row], query: &str) -> bool {
    query.trim().is_empty() && !rows.is_empty() && rows.iter().all(|r| r.pinned())
}

impl Part for Clipboard {
    fn name(&self) -> &'static str {
        NAME
    }

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.open(st, cmd.screen.clone()),
            "close" => self.close(false),
            "toggle" => {
                if self.open {
                    self.close(true)
                } else {
                    self.open(st, cmd.screen.clone())
                }
            }
            _ => {}
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        if look {
            if let Some(w) = &mut self.win {
                st.shell.apply_theme(&w.ui.global::<ui::Theme>());
                w.glass_sent.clear();
            }
            if self.open {
                self.rebuild(st);
            }
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.glass_sent.clear();
        }
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        if what == TypeId::of::<History>() {
            if let Some(h) = st.shell.get::<History>() {
                self.history = h.clone();
            }
            if self.open {
                // (a copy just made comes in at the top: the chosen row stays
                // the chosen one, Enter pasted the one above it)
                let chosen = self.rows.get(self.sel).cloned().filter(|_| self.sel > 0);
                let was = self.sel;
                self.rebuild(st);
                if let Some(i) = chosen.and_then(|c| row_of(&self.rows, &c)).filter(|i| *i != was) {
                    self.select(st, i);
                }
            }
        } else if what == TypeId::of::<Previews>() {
            if let Some(p) = st.shell.get::<Previews>() {
                self.previews = p.clone();
            }
            self.keep_images();
            if self.open {
                self.push_items();
            }
        }
        self.show_when_ready(st, false);
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Key(t, shift, alt, ctrl) => self.key(st, &t, shift, alt, ctrl),
            M::Edited(t) => {
                self.query = t;
                self.sel = 0;
                self.scroll = 0.0;
                if let Some(w) = &self.win {
                    w.ui.set_list_y(0.0);
                }
                self.rebuild(st);
            }
            M::Hovered(i) => {
                // (the QML's ListView follows its currentIndex and the grid
                // reveals its chosen tile, so a row half under an edge that
                // the pointer chooses scrolls into view)
                if i >= 0 && i as usize != self.sel {
                    self.select(st, i as usize);
                }
            }
            M::Activate(i, p, c) => self.activate(i.max(0) as usize, p, c),
            M::Pin(i) => self.toggle_pin(st, i.max(0) as usize),
            M::Remove(i) => self.remove(st, i.max(0) as usize),
            M::SetKind(k) => self.set_kind(st, k.max(0) as usize),
            M::ClearClicked => {
                if self.confirm {
                    self.clear(st);
                } else {
                    self.confirm = true;
                    self.push(st);
                }
            }
            M::ClearLeft => {
                if self.confirm {
                    self.confirm = false;
                    self.push(st);
                }
            }
            M::Scrolled(y) => {
                self.scroll = -y;
                if let Some(w) = &self.win {
                    w.ui.set_scrolling(true);
                }
                let to = st.shell.sender(NAME);
                self.scroll_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(900), move || to(Box::new(M::ScrollIdle)));
            }
            M::ScrollIdle => {
                if let Some(w) = &self.win {
                    w.ui.set_scrolling(false);
                }
            }
            M::Retire(n) => self.retire(st, n),
            M::Dismissed => self.close(true),
            M::Closed => self.closed(st),
            M::ShowAnyway(n) => {
                if n == self.opening {
                    self.show_when_ready(st, true);
                }
            }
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

    /// The dialog's glass (Glass), following its spring; the accessibility tree
    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !w.surface.mapped.get() || !st.shell.plugin || st.shell.look.material {
            return;
        }
        // (the glass comes with the first frame of it opening, never before)
        if self.open && (self.waiting || w.surface.presented.get().wrapping_sub(self.glass_from) > u32::MAX / 2) {
            return;
        }
        let ui = &w.ui;
        let s = ui.get_body_scale();
        let (bw, bh) = (ui.get_body_width(), ui.get_body_height());
        let x = ui.get_body_x() + bw * (1.0 - s) / 2.0;
        let y = ui.get_body_y() + bh * (1.0 - s) / 2.0;
        let o = ui.get_body_opacity();
        let shape = theme::glass_shape(&st.shell.look, x, y, bw * s, bh * s, 28.0 * s, o, 1.0);
        let key = tessera_core::theme::glass_key(&shape);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, if o > 0.002 { std::slice::from_ref(&shape) } else { &[] });
            w.glass_sent = key;
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    fn stats(&self) {
        if let Some(w) = &self.win {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report("clipboard"));
        }
    }

    fn quit(&mut self, _: &mut State) {
        if let Some(w) = &self.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

/// Where this row is now: the same pin, or the same copy
fn row_of(rows: &[Row], r: &Row) -> Option<usize> {
    rows.iter().position(|n| match (&r.pin, &r.entry) {
        (Some(p), _) => n.pin.as_ref() == Some(p),
        (None, Some(e)) => n.entry.as_ref().is_some_and(|x| x.id == e.id),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn row(section: &str, image: bool) -> Row {
        Row { pin: None, entry: None, text: "x".into(), image: image.then(|| PathBuf::from("/p.png")), section: section.into() }
    }

    #[test]
    fn a_new_copy_leaves_the_chosen_row_chosen() {
        let e = |id: &str| Row { entry: Some(clip::Entry { id: id.into(), text: "x".into(), image: None }), ..row("Today", false) };
        let p = |t: &str| Row { pin: Some(clip::Pin { text: Some(t.into()), ..Default::default() }), ..row("Pinned", false) };
        let rows = vec![p("a"), e("9"), e("8"), e("7")];
        assert_eq!(row_of(&rows, &e("8")), Some(2));
        assert_eq!(row_of(&rows, &p("a")), Some(0));
        // gone (deleted, or pinned just now): the place stays, as it did
        assert_eq!(row_of(&rows, &e("6")), None);
        assert_eq!(row_of(&rows, &p("b")), None);
    }

    #[test]
    fn pinned_pictures_say_their_type() {
        assert_eq!(image_type("/s/clip-pins/1.png"), Some("image/png"));
        assert_eq!(image_type("/s/a b.JPG"), Some("image/jpeg"));
        assert_eq!(image_type("/s/noext"), None);
        assert_eq!(image_type("/s/x.tiff"), None);
    }

    #[test]
    fn pictures_say_what_they_are_without_a_preview() {
        let p = PathBuf::from("/run/tessera-clip/11.png");
        assert_eq!(picture_detail("[[ binary data 31 KiB png 640x480 ]]", Some(p.as_path()), None, "2 hours ago"), "PNG \u{b7} 640\u{d7}480 \u{b7} 31 KiB \u{b7} 2 hours ago");
        assert_eq!(picture_detail("[[ binary data 2 MiB JPEG 4000x3000 ]]", None, None, "Earlier"), "JPEG \u{b7} 4000\u{d7}3000 \u{b7} 2 MiB");
        assert_eq!(picture_detail("[[ binary data 1 KiB image/webp ]]", None, None, ""), "WEBP \u{b7} 1 KiB");
        // a pin: no label, its file's type and size
        let pin = PathBuf::from("/s/clip-pins/1.jpg");
        assert_eq!(picture_detail("", Some(pin.as_path()), Some(48_000), "Yesterday"), "JPEG \u{b7} 47 KiB \u{b7} Yesterday");
        assert_eq!(picture_detail("", Some(std::path::Path::new("/s/noext")), None, ""), "");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(3 * 1024 * 1024 / 2 * 2 + 400_000), "3.4 MiB");
    }

    #[test]
    fn only_pins_says_nothing_copied() {
        let pin = Row { pin: Some(Pin::default()), ..row("Pinned", true) };
        assert!(history_empty(&[pin.clone()], ""));
        assert!(!history_empty(&[pin.clone()], "cat"));
        assert!(!history_empty(&[pin, row("Just now", false)], ""));
        assert!(!history_empty(&[], ""));
    }

    #[test]
    fn the_list_puts_a_heading_where_the_section_changes() {
        let rows = vec![row("Pinned", false), row("Just now", false), row("Just now", true), row("Earlier", false)];
        let (items, total) = layout(&rows, false, 560.0, false);
        let kinds: Vec<ItemKind> = items.iter().map(|p| p.kind).collect();
        use ItemKind::*;
        assert_eq!(kinds, vec![Heading, Row, Heading, Row, Row, Heading, Row]);
        // first heading: no room above; rows 44 (pictures 168), 2 apart
        assert_eq!(items[0].h, 18.0);
        assert_eq!(items[1].y, 18.0);
        assert_eq!(items[2].y, 18.0 + 46.0);
        assert_eq!(items[2].h, 30.0);
        assert_eq!(items[4].h, 168.0);
        assert!(items[3].first && !items[3].last && items[4].last);
        assert_eq!(total, items[6].y + 44.0);
        // Material's headings are taller
        assert_eq!(layout(&rows, false, 560.0, true).0[2].h, 40.0);
    }

    #[test]
    fn the_grid_goes_two_a_row() {
        let rows = vec![row("Pinned", true), row("Today", true), row("Today", true), row("Today", true)];
        let (cw, ch) = cell(560.0);
        assert_eq!((cw, ch), (276.0, 199.0));
        let (items, total) = layout(&rows, true, 560.0, false);
        let tiles: Vec<&Placed> = items.iter().filter(|p| p.kind == ItemKind::Tile).collect();
        assert_eq!(tiles.len(), 4);
        assert_eq!((tiles[1].x, tiles[2].x), (0.0, 284.0));
        assert_eq!(tiles[3].y, tiles[1].y + ch + 8.0);
        assert_eq!(total, tiles[3].y + ch);
    }

    #[test]
    fn arrows_in_the_list_and_the_grid() {
        let list = vec![row("A", false), row("A", false), row("B", false)];
        assert_eq!(step(&list, 0, 0, 1, false), 1);
        assert_eq!(step(&list, 2, 0, 1, false), 2);
        assert_eq!(step(&list, 0, 0, -1, false), 0);
        assert_eq!(step(&[], 3, 0, 1, false), 0);
        // grid: A has 3 (two rows), B has 2
        let g = vec![row("A", true), row("A", true), row("A", true), row("B", true), row("B", true)];
        assert_eq!(step(&g, 0, 1, 0, true), 1);
        assert_eq!(step(&g, 0, 0, 1, true), 2);
        assert_eq!(step(&g, 1, 0, 1, true), 2); // the shorter last row
        assert_eq!(step(&g, 2, 0, 1, true), 3); // into the next section, same column
        assert_eq!(step(&g, 4, 0, -1, true), 2); // up into A's last row (one tile: it)
        assert_eq!(step(&g, 3, 0, -1, true), 2);
        assert_eq!(step(&g, 2, 0, -1, true), 0);
        assert_eq!(step(&g, 4, 0, 1, true), 4);
    }

    #[test]
    fn reveal_keeps_the_choice_in_view() {
        let rows: Vec<Row> = (0..20).map(|_| row("A", false)).collect();
        let (items, total) = layout(&rows, false, 560.0, false);
        assert_eq!(reveal(&items, 0, 0.0, 396.0, 0.0, false, total), 0.0);
        let s = reveal(&items, 19, 0.0, 396.0, 0.0, false, total);
        assert_eq!(s, total - 396.0);
        // back up to the first: its section's title comes along
        assert_eq!(reveal(&items, 0, s, 396.0, 0.0, false, total), 0.0);
        // the toolbar's room at the foot
        assert_eq!(reveal(&items, 19, 0.0, 396.0, 76.0, false, total), total - 396.0 + 76.0);
    }

    #[test]
    fn delete_removes_an_entry_only_where_it_edits_nothing() {
        // nothing typed, or Shift+Delete: the entry goes
        assert!(delete_removes(false, "", 0, 0));
        assert!(delete_removes(true, "hello", 1, 1));
        // the caret at the end of the search: nothing to delete there
        assert!(delete_removes(false, "hello", 5, 5));
        // the caret inside it, or letters selected: Delete edits the search
        assert!(!delete_removes(false, "hello", 2, 2));
        assert!(!delete_removes(false, "hello", 5, 2));
        // (byte offsets: "café" is 5 bytes)
        assert!(!delete_removes(false, "café", 4, 4) && delete_removes(false, "café", 5, 5));
    }

    #[test]
    fn keys_it_takes_from_the_field() {
        let k = |key: Key| SharedString::from(key).to_string();
        assert!(handles(&k(Key::Return), false, false) && handles(&k(Key::Tab), false, false));
        // Delete: by delete_removes, never here
        assert!(!handles(&k(Key::Delete), false, false));
        assert!(handles("p", true, false) && !handles("p", false, false));
        // left and right move the text cursor, except in the grid
        assert!(!handles(&k(Key::LeftArrow), false, false) && handles(&k(Key::LeftArrow), false, true));
        assert!(!handles("a", false, true));
    }

    #[test]
    fn pins_go_back_as_the_shell_keeps_them() {
        let p = Pin { text: None, image: Some("/s/1.png".into()), source: Some("11".into()) };
        assert_eq!(pin_json(&p), serde_json::json!({"image": "/s/1.png", "source": "11"}));
        let p = Pin { text: Some("hi".into()), ..Default::default() };
        assert_eq!(pin_json(&p), serde_json::json!({"text": "hi"}));
    }
}
