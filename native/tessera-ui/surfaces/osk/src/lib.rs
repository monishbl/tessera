//! The on-screen keyboard (rust.surfaces: osk), compare
//! shell/modules/osk/Keyboard.qml. Panels calls it "keyboard" (its
//! shortcut, Control Center's Keyboard button); RustUi.qml maps that panel
//! to this surface and forwards its open and close. It never takes the
//! keyboard focus: a key goes to the focused window through the
//! virtual-keyboard protocol on tessera-ui's own display (vkbd.rs: in the
//! sandbox the arena's windows, nothing else). Modifiers are sticky (tap
//! Shift, then a key); windows make room (an exclusive zone).
//!
//! It types as `wtype` (which the QML ran per key) does: a keymap with a key
//! of its own for every keysym (keys.rs), the latched modifiers as the
//! protocol's `modifiers` request. Where it differs: a shifted key types the
//! character its cap shows ("!" for Shift + 1), where wtype -M shift -k 1
//! typed "1". Material's press swell (ElasticControl) is a small scale on
//! Material's fast spring here.
//!
//! Beside the password fields (#763): the admin dialog's keyboard button
//! asks Panels (panels.toggle "keyboard"). The lock never uses this window:
//! nothing may draw over a session lock or take its input, so the lock
//! draws the same keys (core/ui/oskgrid.slint, keys.rs's rows and
//! `in_field`) on its own surface and types into its field itself. The
//! login screen's process has no Panels: it runs this part itself and sends
//! it "toggle" (State::send_part with a shell::Command). Opened without a
//! screen, it goes where the keyboard focus is.

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod keys;
pub mod vkbd;

use tessera_core::shell::{Command, Part};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use keys::{Mods, ROWS};
use slint::{ComponentHandle, ModelRc, VecModel};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::Any;
use std::rc::Rc;

const NAME: &str = "osk";
pub const NS: &str = "tessera:keyboard";
const M: f32 = tessera_core::surfaces::kit::OSK_SHADOW; // room for the shadow round the keyboard

/// Whether the keyboard is up now, and on which screen (None: down),
/// published (Msg::Data) on every change, whatever opened or closed it: the
/// login screen's lift follows it, not its own button's presses (#763)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OskShown(pub Option<String>);

impl OskShown {
    /// Up on this screen (one said for none: up wherever it is)
    pub fn up_on(&self, output: &str) -> bool {
        self.0.as_deref().is_some_and(|o| o.is_empty() || o == output)
    }
}

fn publish(st: &State, shown: Option<String>) {
    let _ = st.tx.send(tessera_core::Msg::Data(Box::new(OskShown(shown))));
}

enum Msg {
    Press(i32, i32),
    /// still held: the same stroke again (#1051)
    Repeat(i32, i32),
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Keyboard,
    a11y: Option<crate::a11y::A11y>,
    size: (u32, u32),
    glass_sent: String,
    settled: bool,
    /// each row's keys, changed in place: a key held while Shift lets go
    /// (its cap relabelled) keeps its element, so its press and repeat go on
    rows: Vec<tessera_core::rows::Rows<ui::OskKey>>,
}

#[derive(Default)]
pub struct Osk {
    win: Option<Win>,
    mods: Mods,
    caps: bool,
    typist: Option<vkbd::Typist>,
    /// the key last typed and its stroke, with the modifiers it had: what a
    /// held key repeats (the latched ones let go after the first)
    held: Option<(i32, i32, keys::Stroke)>,
}

impl Osk {
    fn keys(&self, row: &[keys::Key]) -> Vec<ui::OskKey> {
        row.iter()
            .map(|k| ui::OskKey {
                text: k.text(self.mods, self.caps).into(),
                units: k.units,
                modifier: k.is_mod(),
                wide: k.wide(),
                action: k.action(),
                latched: k.latched(self.mods, self.caps),
                long: k.label.chars().count() > 1,
                name: if k.sym == "space" { "Space".into() } else { k.text(self.mods, self.caps).into() },
            })
            .collect()
    }

    fn refresh(&self) {
        if let Some(w) = &self.win {
            for (rows, keys) in w.rows.iter().zip(ROWS.iter()) {
                rows.set(self.keys(keys));
            }
        }
    }

    fn open(&mut self, st: &mut State, screen: Option<String>) {
        // (no screen said: this one's, else where the keyboard focus is, the
        // login screen's field, else the first)
        let output = screen
            .or_else(|| self.win.as_ref().map(|w| w.output.clone()))
            .or_else(|| st.keyboard_surface().map(|s| s.output.clone()).filter(|o| !o.is_empty()))
            .or_else(|| st.outputs_now().first().map(|o| o.1.clone()));
        let Some(output) = output else { return };
        if self.win.as_ref().is_some_and(|w| w.output == output) {
            return;
        }
        self.close(st);
        let Some(wl_output) = st.output_named(&output) else { return };
        let screen = crate::surfaces::kit::screen_size(st, &wl_output);
        let size = keys::window_size(screen.0, M);
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((&wl_output, &output)),
            anchor: Anchor::BOTTOM,
            size,
            exclusive: size.1 as i32 - M as i32,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        surface.layer.set_margin(0, 0, 8 - M as i32, 0);
        surface.layer.commit();
        let ui = ui::Keyboard::new().expect("Keyboard");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.set_on_glass(st.shell.plugin && !st.shell.look.material);
        ui.set_unit(keys::unit(screen.0));
        let to = st.shell.sender(NAME);
        ui.on_pressed(move |r, c| to(Box::new(Msg::Press(r, c))));
        let to = st.shell.sender(NAME);
        ui.on_repeat(move |r, c| to(Box::new(Msg::Repeat(r, c))));
        // (the rows' models are made once; refresh changes their keys in place)
        let rows: Vec<tessera_core::rows::Rows<ui::OskKey>> = ROWS.iter().map(|_| tessera_core::rows::Rows::new()).collect();
        ui.set_rows(ModelRc::new(VecModel::from(rows.iter().map(|r| ui::OskRow { keys: r.model() }).collect::<Vec<_>>())));
        // (a finger presses a key as it goes down, and holds it: #1051)
        tessera_core::touch::press_at_once(NS);
        ui.show().expect("show keyboard");
        ui.invoke_opened();
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        publish(st, Some(output.clone()));
        self.win = Some(Win { output, surface, ui, a11y, size, glass_sent: String::new(), settled: false, rows });
        self.refresh();
        if self.typist.is_none() {
            self.typist = Some(vkbd::Typist::spawn());
        }
    }

    fn close(&mut self, st: &mut State) {
        if let Some(w) = self.win.take() {
            st.shell.glass.set(&w.output, NS, &[]);
            // (no room kept for it: the zone goes with the same commit that unmaps it)
            w.surface.layer.set_exclusive_zone(0);
            w.surface.hide(); // (unmapped now: dropping the window alone leaves it on screen)
            st.drop_surface(&w.surface);
            publish(st, None);
        }
        // (a modifier latched and forgotten must not ride on the first key of
        // the next opening; Caps is a lock, kept as it is)
        self.mods = Mods::default();
        self.held = None;
    }

    fn press(&mut self, r: i32, c: i32) {
        let Some(key) = usize::try_from(r).ok().and_then(|r| ROWS.get(r)).and_then(|row| usize::try_from(c).ok().and_then(|c| row.get(c))) else { return };
        let (stroke, mods, caps) = keys::press(key, self.mods, self.caps);
        self.held = stroke.filter(|_| keys::repeats(key)).map(|s| (r, c, s));
        if let Some(s) = stroke {
            self.type_stroke(s);
        }
        if (mods, caps) != (self.mods, self.caps) {
            self.mods = mods;
            self.caps = caps;
            self.refresh();
        }
    }
}

impl Osk {
    fn type_stroke(&mut self, s: keys::Stroke) {
        if self.typist.is_none() {
            self.typist = Some(vkbd::Typist::spawn());
        }
        // (a typist whose thread ended types nothing: drop it, so the next
        // key starts a new one instead of typing into the void for good)
        if self.typist.as_ref().is_some_and(|t| !t.type_stroke(s)) {
            eprintln!("tessera-ui: osk: the typing thread is gone; a new one starts with the next key");
            self.typist = None;
        }
    }

    /// A key still held: its stroke again, with the modifiers its first had
    fn repeat(&mut self, r: i32, c: i32) {
        if let Some((_, _, s)) = self.held.filter(|h| (h.0, h.1) == (r, c)) {
            self.type_stroke(s);
        }
    }
}

impl Part for Osk {
    fn name(&self) -> &'static str {
        NAME
    }

    fn command(&mut self, st: &mut State, cmd: &Command) {
        match cmd.cmd.as_str() {
            "open" => self.open(st, cmd.screen.clone()),
            "close" => self.close(st),
            // (the login screen's button: its own process has no Panels)
            "toggle" if self.win.is_some() => self.close(st),
            "toggle" => self.open(st, cmd.screen.clone()),
            _ => {}
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // (a command from another part of this process: State::send_part,
        // the login screen's keyboard button)
        let msg = match msg.downcast::<Command>() {
            Ok(c) => return self.command(st, &c),
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<Msg>() else { return };
        match *m {
            Msg::Press(r, c) => self.press(r, c),
            Msg::Repeat(r, c) => self.repeat(r, c),
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        if let (true, Some(w)) = (look, self.win.as_mut()) {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.ui.set_on_glass(st.shell.plugin && !st.shell.look.material);
            w.glass_sent.clear();
        }
    }

    fn plugin_changed(&mut self, st: &mut State) {
        self.config_changed(st, true);
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            self.close(st);
            // (Panels keeps the keyboard up until told: its tile and button follow)
            tessera_core::shell::closed(NAME);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.close(st);
            tessera_core::shell::closed(NAME);
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let Some(w) = self.win.as_mut() else { return };
        crate::picture::second_frame(&w.surface, &mut w.settled);
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, false);
        }
        if !st.shell.plugin || st.shell.look.material || !w.surface.mapped.get() {
            return;
        }
        // (the plugin places a shape from its layer's own corner: the panel
        // inside the window's shadow room. Screen coordinates put it below
        // the screen, and the keyboard had no glass at all)
        let (ww, wh) = (w.size.0 as f32, w.size.1 as f32);
        // (coming up: scaled from the middle of the window's foot, as it's drawn)
        let s = w.ui.get_shown_scale();
        let (x, y, gw, gh) = theme::grown(M, M, ww - 2.0 * M, wh - 2.0 * M, s, ww / 2.0 - M, wh - M);
        let shape = theme::shadow_margin(theme::glass_shape(&st.shell.look, x, y, gw, gh, 26.0 * s, w.ui.get_shown_opacity(), 1.0), M);
        let key = tessera_core::theme::glass_key(&shape);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, std::slice::from_ref(&shape));
            w.glass_sent = key;
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    fn stats(&self) {
        if let Some(w) = &self.win {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report("osk"));
        }
    }

    fn quit(&mut self, _: &mut State) {
        if let Some(w) = &self.win {
            crate::services::hypr::Glass::clear_now(&w.output, NS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OskShown;

    #[test]
    fn the_login_screen_lifts_only_while_the_keyboard_is_up_on_its_screen() {
        // (#763: closed any way, by its button or not, the screen drops back)
        assert!(!OskShown(None).up_on("DP-1"));
        assert!(!OskShown::default().up_on(""));
        assert!(OskShown(Some("DP-1".into())).up_on("DP-1"));
        assert!(!OskShown(Some("HDMI-A-1".into())).up_on("DP-1"));
        assert!(OskShown(Some(String::new())).up_on("DP-1"));
    }
}
