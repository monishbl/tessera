//! The region selector (RegionSelector.qml): dims the screen, drag to select
//! (its size beside it), or click a highlighted window to take all of it;
//! Circle to Search draws its stroke from the first pixel. The pointer's
//! moves are handled in the window's callbacks, synchronously, so the box and
//! the stroke are in the frame that follows the hand. Once chosen it hides
//! itself, waits 160 ms for the compositor to drop it, then asks the shell
//! to capture (`screen.captured`).

use super::geometry::{self, box_between, clip, stroke_box, stroke_kind, Rect, Stroke};
use super::{Held, M};
use crate::ui;
use crate::wayland::{Spec, State, Surface};
use slint::platform::Key;
use slint::{ComponentHandle, SharedString};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::cell::RefCell;
use std::rc::Rc;
use std::process::{Command, Stdio};
use std::time::Duration;
use tessera_core::services::ai::on_screen::{self, Apps};

/// The area `r` (logical px on a screen `size`) of the screen's picture (its
/// own pixels), saved owner-only in the runtime folder: a JPEG for the AI, a
/// PNG otherwise. None: couldn't (the shell then captures the live screen).
fn crop_to_file(img: &image::RgbaImage, size: (f32, f32), r: Rect, jpeg: bool) -> Option<String> {
    let k = img.width() as f32 / size.0.max(1.0);
    let x = ((r.x * k).floor().max(0.0) as u32).min(img.width().saturating_sub(1));
    let y = ((r.y * k).floor().max(0.0) as u32).min(img.height().saturating_sub(1));
    let cw = (((r.x + r.w) * k).ceil() as u32).min(img.width()).saturating_sub(x).max(1);
    let ch = (((r.y + r.h) * k).ceil() as u32).min(img.height()).saturating_sub(y).max(1);
    let part = image::imageops::crop_imm(img, x, y, cw, ch).to_image();
    let dir = std::path::PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())).join("tessera-shots");
    std::fs::create_dir_all(&dir).ok()?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok()?;
    let path = dir.join(format!("frozen-{}.{}", crate::util::now_ms(), if jpeg { "jpg" } else { "png" }));
    let res = if jpeg {
        std::fs::File::create(&path).map_err(image::ImageError::IoError).and_then(|f| {
            image::DynamicImage::ImageRgba8(part).to_rgb8().write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), 85))
        })
    } else {
        part.save_with_format(&path, image::ImageFormat::Png)
    };
    res.ok()?;
    Some(path.to_string_lossy().into_owned())
}

const NS: &str = "tessera:region";

#[derive(Default)]
struct Drag {
    dragging: bool,
    circling: bool,
    start: (f32, f32),
    end: (f32, f32),
    stroke: Vec<(f32, f32)>,
    path: String,
    hovered: Option<Rect>,
    windows: Vec<Rect>,
    w: f32,
    h: f32,
    /// picking a colour: from this picture, and the one under the pointer
    color: bool,
    img: Option<std::sync::Arc<image::RgbaImage>>,
    hex: String,
}

/// The picture's pixel at a place on the screen (logical px, `w` wide)
pub(crate) fn pixel_at(img: &image::RgbaImage, w: f32, x: f32, y: f32) -> (u32, u32) {
    let k = img.width() as f32 / w.max(1.0);
    (((x * k).max(0.0) as u32).min(img.width().saturating_sub(1)), ((y * k).max(0.0) as u32).min(img.height().saturating_sub(1)))
}

impl Drag {
    /// The colour under the pointer, and the loupe round it
    fn look_at(&mut self, x: f32, y: f32, ui: &ui::RegionSelector) {
        let Some(img) = &self.img else { return };
        let (px, py) = pixel_at(img, self.w, x, y);
        let [r, g, b, _] = img.get_pixel(px, py).0;
        self.hex = format!("#{r:02x}{g:02x}{b:02x}");
        ui.set_loupe_x(x);
        ui.set_loupe_y(y);
        ui.set_px_x(px as i32);
        ui.set_px_y(py as i32);
        ui.set_px_color(slint::Color::from_rgb_u8(r, g, b));
        ui.set_px_hex(self.hex.as_str().into());
    }
    fn clamp(&self, x: f32, y: f32) -> (f32, f32) {
        (x.clamp(0.0, self.w), y.clamp(0.0, self.h))
    }
    fn kind(&self) -> Stroke {
        if self.circling && self.dragging {
            stroke_kind(&self.stroke)
        } else {
            Stroke::Box
        }
    }
    fn selection(&self) -> Rect {
        let r = if self.dragging {
            if self.circling {
                stroke_box(&self.stroke, 12.0, self.w, self.h)
            } else {
                box_between(self.start, self.end)
            }
        } else {
            self.hovered.unwrap_or_default()
        };
        clip(r, self.w, self.h)
    }
    fn apply(&self, ui: &ui::RegionSelector) {
        let s = self.selection();
        ui.set_sel_x(s.x);
        ui.set_sel_y(s.y);
        ui.set_sel_w(s.w);
        ui.set_sel_h(s.h);
        ui.set_dragging(self.dragging);
        ui.set_circling(self.circling);
        ui.set_show_box(s.w > 0.0 && self.kind() == Stroke::Box);
        ui.set_show_size(s.w > 0.0 && !self.circling);
        if self.circling && self.dragging {
            ui.set_stroke(SharedString::from(self.path.as_str()));
        }
    }
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::RegionSelector,
    a11y: Option<crate::a11y::A11y>,
    modes: tessera_core::rows::Rows<ui::StMode>,
}

#[derive(Default)]
pub struct Region {
    win: Option<Win>,
    mode: String,
    screen: String,
    drag: Rc<RefCell<Drag>>,
    delay: slint::Timer,
    // the screen held still: its picture as the selector opened (not while
    // recording: that's of the live screen), and which opening it's for
    shot: Option<std::sync::Arc<image::RgbaImage>>,
    /// whose windows that picture shows
    apps: Apps,
    gen: u64,
    /// on screen now (not while its picture is waited for)
    up: bool,
}

/// The look's icons for the bar's own buttons
fn icons(ui: &ui::RegionSelector, m: bool) {
    ui.set_ic_whole(super::ic("monitor", m));
    ui.set_ic_options(super::ic("sliders-horizontal", m));
}

/// Modes whose result is a still picture: taken from the frozen screen
fn freezes(mode: &str) -> bool {
    !matches!(mode, "record" | "record-window" | "")
}

impl Region {
    fn window(&mut self, st: &mut State, output: &str) -> bool {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.win.take().unwrap();
            st.drop_surface(&w.surface);
        }
        if self.win.is_some() {
            return true;
        }
        let Some(wl) = st.output_named(output) else { return false };
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((&wl, output)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        let ui = ui::RegionSelector::new().expect("RegionSelector");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let to = st.shell.sender(super::NAME);
        {
            let (d, weak, to) = (self.drag.clone(), ui.as_weak(), to.clone());
            ui.on_down(move |x, y, right| {
                if right {
                    to(Box::new(M::RegionCancel));
                    return;
                }
                let mut d = d.borrow_mut();
                let p = d.clamp(x, y);
                if d.color {
                    if let Some(ui) = weak.upgrade() {
                        d.look_at(p.0, p.1, &ui);
                    }
                    if !d.hex.is_empty() {
                        to(Box::new(M::RegionColor(d.hex.clone())));
                    }
                    return;
                }
                d.start = p;
                d.end = p;
                d.stroke = vec![p];
                d.path = format!("M {:.1} {:.1} L {:.1} {:.1}", p.0, p.1, p.0 + 0.01, p.1);
                d.dragging = true;
                if let Some(ui) = weak.upgrade() {
                    d.apply(&ui);
                }
            });
        }
        {
            let (d, weak) = (self.drag.clone(), ui.as_weak());
            ui.on_moved_to(move |x, y| {
                let mut d = d.borrow_mut();
                if d.color {
                    let p = d.clamp(x, y);
                    if let Some(ui) = weak.upgrade() {
                        d.look_at(p.0, p.1, &ui);
                    }
                    return;
                }
                if d.dragging {
                    let p = d.clamp(x, y);
                    d.end = p;
                    // (a point every 2 px is smooth enough)
                    let last = *d.stroke.last().unwrap_or(&p);
                    if d.circling && (p.0 - last.0).hypot(p.1 - last.1) >= 2.0 {
                        d.stroke.push(p);
                        d.path += &format!(" L {:.1} {:.1}", p.0, p.1);
                    }
                } else {
                    let hit = d.windows.iter().find(|r| r.contains(x, y)).copied();
                    if hit == d.hovered {
                        return;
                    }
                    d.hovered = hit;
                }
                if let Some(ui) = weak.upgrade() {
                    d.apply(&ui);
                }
            });
        }
        {
            let (d, weak, to) = (self.drag.clone(), ui.as_weak(), to.clone());
            ui.on_up(move |_, _| {
                let mut d = d.borrow_mut();
                if !d.dragging {
                    return;
                }
                // (circling: back where it began still counts as drawn)
                let moved = if d.circling { d.kind() != Stroke::None } else { (d.end.0 - d.start.0).abs() > 4.0 || (d.end.1 - d.start.1).abs() > 4.0 };
                let r = if moved { Some(d.selection()) } else { d.hovered };
                d.dragging = false;
                if let Some(ui) = weak.upgrade() {
                    d.apply(&ui);
                }
                if let Some(r) = r {
                    to(Box::new(M::RegionFinish(r)));
                }
            });
        }
        {
            let (d, weak, to) = (self.drag.clone(), ui.as_weak(), to.clone());
            ui.on_key(move |text| {
                let is = |k: Key| text == SharedString::from(k);
                if is(Key::Escape) {
                    to(Box::new(M::RegionCancel));
                    return true;
                }
                // (the bar's modes: Tab and the arrows)
                let by = if is(Key::Tab) || is(Key::RightArrow) { 1 } else if is(Key::Backtab) || is(Key::LeftArrow) { -1 } else { 0 };
                if by != 0 {
                    if let Some(ui) = weak.upgrade().filter(|_| !d.borrow().dragging) {
                        let now = usize::try_from(ui.get_mode()).ok().and_then(|i| geometry::MODES.get(i)).map_or("", |m| m.0);
                        super::pick_mode(geometry::mode_step(now, by));
                    }
                    return true;
                }
                if is(Key::Return) {
                    let d = d.borrow();
                    if d.color {
                        if !d.hex.is_empty() {
                            to(Box::new(M::RegionColor(d.hex.clone())));
                        }
                        return true;
                    }
                    let s = d.selection();
                    to(Box::new(M::RegionFinish(if s.w > 0.0 { s } else { Rect::new(0.0, 0.0, d.w, d.h) })));
                    return true;
                }
                false
            });
        }
        ui.on_mode_pick(|i| {
            if let Some(m) = usize::try_from(i).ok().and_then(|i| geometry::MODES.get(i)) {
                super::pick_mode(m.0);
            }
        });
        {
            let to = to.clone();
            ui.on_whole(move || to(Box::new(M::RegionWhole)));
        }
        ui.on_options(move || to(Box::new(M::RegionOptions)));
        let modes = tessera_core::rows::Rows::new();
        ui.set_modes(modes.model());
        icons(&ui, st.shell.look.material);
        ui.show().expect("show region selector");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.up = false;
        self.win = Some(Win { output: output.into(), surface, ui, a11y, modes });
        true
    }

    /// Made ahead (a moment after start), so the first selection draws at once
    pub fn make_ahead(&mut self, st: &mut State, output: &str) {
        // (made, then hidden at once: unmapped until it's asked for; left
        // shown it covered the screen, dim and taking every click)
        if self.win.is_none() && self.mode.is_empty() && self.window(st, output) {
            if let Some(w) = &self.win {
                w.surface.hide();
            }
        }
    }

    /// The picture on show, for the mode picked next
    pub fn held(&self) -> Option<Held> {
        let img = self.shot.clone().filter(|_| !self.mode.is_empty())?;
        Some(Held { img, apps: self.apps.clone() })
    }

    /// The bar's buttons, while it shows
    pub fn bar(&mut self, st: &State, recording: bool) {
        if let Some(w) = self.win.as_ref().filter(|_| !self.mode.is_empty()) {
            w.modes.set(super::mode_rows(st.shell.look.material, recording));
        }
    }

    /// Circle to Search takes over (`linger`: it opens over this one's same
    /// picture, which stays under it until it's drawn), or nothing does
    pub fn put_away(&mut self, linger: bool) {
        self.delay.stop();
        self.gen += 1;
        self.mode.clear();
        self.shot = None;
        self.apps = None;
        self.drag.borrow_mut().img = None;
        let Some(w) = &self.win else { return };
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        if linger && self.up {
            let (s, ui) = (w.surface.clone(), w.ui.as_weak());
            self.delay.start(slint::TimerMode::SingleShot, Duration::from_millis(140), move || {
                s.hide();
                if let Some(ui) = ui.upgrade() {
                    ui.set_frozen(slint::Image::default());
                }
            });
        } else {
            w.surface.hide();
            w.ui.set_frozen(slint::Image::default());
        }
        self.up = false;
    }

    /// The shell's ScreenTools.selecting changed: show it for that mode, or
    /// put it away (""). `held`: the picture the mode before was over;
    /// without one it's taken in `wait` ms, once what was over the screen has gone
    pub fn select(&mut self, st: &mut State, mode: &str, screen: &str, held: Option<Held>, wait: u64) {
        if mode.is_empty() {
            return self.put_away(false);
        }
        self.delay.stop();
        self.gen += 1;
        self.shot = None;
        self.apps = None;
        let was_up = self.up;
        self.mode = mode.to_string();
        let output = if screen.is_empty() { st.outputs_now().first().map(|o| o.1.clone()).unwrap_or_default() } else { screen.to_string() };
        if !self.window(st, &output) {
            return;
        }
        let was_up = was_up && self.up;
        self.screen = output.clone();
        let (w, h) = super::output_size(st, &output);
        {
            let mut d = self.drag.borrow_mut();
            // (the same screen: its windows are known, asked again below)
            let windows = if was_up { std::mem::take(&mut d.windows) } else { Vec::new() };
            *d = Drag { circling: mode == "circle", color: mode == "color", windows, w, h, ..Default::default() };
        }
        let win = self.win.as_ref().unwrap();
        win.ui.set_hint(geometry::hint(mode).into());
        // (opening: the bar's highlight is there; another mode: it slides)
        win.ui.set_settled(was_up);
        win.ui.set_mode(geometry::mode_index(mode));
        win.ui.set_picking(mode == "color");
        win.ui.set_px_hex("".into());
        win.ui.set_bar_bottom(geometry::toolbar_bottom(&st.shell.cfg, st.shell.look.material));
        win.ui.set_stroke("".into());
        self.drag.borrow().apply(&win.ui);
        win.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        if let Some(h) = held.filter(|_| freezes(mode)) {
            self.frozen(st, self.gen, Some(h.img), h.apps);
        } else if freezes(mode) {
            // (recording's was over the live screen: gone before the picture)
            win.surface.hide();
            win.ui.set_frozen(slint::Image::default());
            self.up = false;
            // the picture first, then the selector over it (nothing of ours in it)
            let (to, gen, out) = (st.shell.sender(super::NAME), self.gen, output.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(wait));
                // (whose windows are in it: before and after, as in circle.rs)
                let before = on_screen::apps_now(&out);
                let img = Command::new("grim").args(["-l", "0", "-o", &out, "-"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()
                    .filter(|o| o.status.success())
                    .and_then(|o| image::load_from_memory(&o.stdout).ok())
                    .map(|i| std::sync::Arc::new(i.to_rgba8()));
                to(Box::new(M::RegionFrozen(gen, img, on_screen::both(before, on_screen::apps_now(&out)))));
            });
        } else {
            win.ui.set_frozen(slint::Image::default());
            if !was_up {
                win.surface.show(0, 0);
            }
            self.up = true;
            win.ui.invoke_focus_keys();
        }
        // the windows to click: Hyprland's, on this monitor's showing workspace
        let to = st.shell.sender(super::NAME);
        std::thread::spawn(move || {
            let j = |c: &str| crate::services::hypr::request(c).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).unwrap_or_default();
            let list = geometry::windows_on(&j("j/monitors"), &j("j/clients"), &output);
            to(Box::new(M::RegionWindows(output, list)));
        });
    }

    /// The screen's picture is in: show the selector over it (no picture:
    /// over the live screen, captured after as before)
    pub fn frozen(&mut self, _st: &mut State, gen: u64, img: Option<std::sync::Arc<image::RgbaImage>>, apps: Apps) {
        if gen != self.gen || self.mode.is_empty() {
            return;
        }
        let Some(win) = &self.win else { return };
        if let Some(i) = &img {
            win.ui.set_frozen(slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(i.as_raw(), i.width(), i.height())));
        }
        if img.is_none() && self.mode == "color" {
            win.ui.set_hint("Couldn't take a picture of the screen. Make sure grim is installed, then try again.".into());
        }
        self.drag.borrow_mut().img = img.clone().filter(|_| self.mode == "color");
        self.shot = img;
        self.apps = apps;
        if !self.up {
            win.surface.show(0, 0);
        }
        self.up = true;
        win.ui.invoke_focus_keys();
    }

    pub fn windows(&mut self, screen: &str, list: Vec<Rect>) {
        if screen == self.screen {
            self.drag.borrow_mut().windows = list;
        }
    }

    /// The bar's Entire screen
    pub fn whole(&mut self, st: &mut State) {
        let (w, h) = super::output_size(st, &self.screen);
        self.finish(st, Rect::new(0.0, 0.0, w, h));
    }

    /// Chosen: hide, then (once the compositor dropped the overlay) capture
    pub fn finish(&mut self, st: &mut State, r: Rect) {
        let (w, h) = super::output_size(st, &self.screen);
        let r = clip(r, w, h);
        if r.w < 4.0 || r.h < 4.0 || self.mode.is_empty() {
            return;
        }
        if let Some(win) = &self.win {
            win.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            win.surface.hide();
        }
        self.up = false;
        let (mode, screen) = (self.mode.clone(), self.screen.clone());
        if let Some(img) = self.shot.take().filter(|_| freezes(&mode)) {
            // cut from the frozen picture (what was on screen as it opened), in a
            // file only we can read; the shell takes it from there
            let to = st.shell.sender(super::NAME);
            // (whether it may leave the computer goes along: the host sends it)
            let kept = on_screen::word(on_screen::kept_here(&st.shell.cfg, &self.apps, (r.x, r.y, r.w, r.h)));
            std::thread::spawn(move || {
                let file = crop_to_file(&img, (w, h), r, matches!(mode.as_str(), "ask" | "circle" | "lens"));
                let mut a = serde_json::json!([mode, screen, r.x, r.y, r.w, r.h]);
                if let Some(f) = file {
                    let a = a.as_array_mut().unwrap();
                    a.push(f.into());
                    a.push(kept.into());
                }
                to(Box::new(M::RegionCaptured(a)));
            });
            return;
        }
        self.delay.start(slint::TimerMode::SingleShot, Duration::from_millis(super::GONE_MS), move || {
            crate::shell::ask("screen.captured", serde_json::json!([mode, screen, r.x, r.y, r.w, r.h]));
        });
    }

    pub fn look(&mut self, st: &mut State) {
        if let Some(w) = &self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            icons(&w.ui, st.shell.look.material);
        }
    }

    pub fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let w = self.win.take().unwrap();
            st.drop_surface(&w.surface);
            self.up = false;
            if !self.mode.is_empty() {
                crate::shell::ask("screen.cancel", serde_json::json!([]));
            }
        }
    }

    pub fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        if let Some(w) = &mut self.win {
            let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
            if let Some(a) = w.a11y.as_mut() {
                a.update(false, f);
            }
        }
    }

    pub fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pixel_under_the_pointer_at_the_screens_scale() {
        // 200 px wide for a screen 100 wide: two to one
        let img = image::RgbaImage::new(200, 100);
        assert_eq!(pixel_at(&img, 100.0, 10.4, 5.0), (20, 10));
        assert_eq!(pixel_at(&img, 100.0, 100.0, 50.0), (199, 99));
        assert_eq!(pixel_at(&img, 100.0, -3.0, 0.0), (0, 0));
    }

    #[test]
    fn only_recording_shows_the_live_screen() {
        for (m, _, _) in geometry::MODES {
            assert_eq!(freezes(m), m != "record", "{m}");
        }
    }
}
