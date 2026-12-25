//! The rounded bottom screen corners (rust.surfaces: screencorners), compare
//! shell/modules/background/ScreenCorners.qml: when
//! `appearance.screenCorners` is on (the default), a strip `screenCornerRadius`
//! (12) high along the bottom of every screen, on the overlay layer, with a
//! black concave corner at each end. The top corners are the menu bar's. The
//! strip takes no input.
//!
//! Away while an app is full screen there (25 Dec): Hyprland draws a
//! full-screen app alone, with nothing under it and no blur, or hands it
//! straight to the screen, only while no overlay layer is up. This strip was
//! one, all day: every film, game and stream paid for the whole desktop
//! beneath it, each frame.

use super::*;
use serde_json::Value;
use slint::ComponentHandle;
use tessera_core::services::clients::Windows;
use tessera_core::shell::Part;

const NAME: &str = "screencorners";
const NS: &str = "tessera:corners";

struct Win {
    output: String,
    surface: Rc<Surface>,
    #[allow(dead_code)] // (kept: dropping the component would drop the window)
    ui: ui::Corners,
    /// unmapped: an app is full screen on it
    away: bool,
}

/// An app is full screen on this screen, in the space it shows (Hyprland's 2;
/// 1 is maximized, which keeps the bar)
fn full(w: &Windows, output: &str) -> bool {
    w.monitor(output).is_some_and(|m| w.clients.iter().any(|c| c.fullscreen >= 2 && c.mapped && !c.hidden && c.workspace.id == m.active.id))
}

#[derive(Default)]
pub struct ScreenCorners {
    wins: Vec<Win>,
    made_for: (bool, i32),
}

/// (on, radius) from the settings
fn setting(cfg: &Value) -> (bool, i32) {
    let a = &cfg["appearance"];
    (a["screenCorners"].as_bool().unwrap_or(true), a["screenCornerRadius"].as_i64().unwrap_or(12).clamp(1, 96) as i32)
}

impl ScreenCorners {
    fn make(&mut self, st: &mut State, output: &WlOutput, name: &str) {
        let (on, r) = setting(&st.shell.cfg);
        if !on || !super::on() {
            return;
        }
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((output, name)),
            anchor: Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, r as u32),
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        let ui = ui::Corners::new().expect("Corners");
        ui.set_r(r as f32);
        ui.show().expect("show corners");
        st.set_input_region(&surface, Some(&[]));
        self.wins.push(Win { output: name.to_string(), surface, ui, away: false });
        self.step_aside(st);
    }

    fn step_aside(&mut self, st: &State) {
        let Some(ws) = st.shell.get::<Windows>() else { return };
        for w in &mut self.wins {
            let away = full(ws, &w.output);
            if away == w.away {
                continue;
            }
            w.away = away;
            if away {
                w.surface.hide();
            } else {
                w.surface.show(0, self.made_for.1 as u32);
            }
        }
    }

    fn drop_all(&mut self, st: &mut State) {
        for w in std::mem::take(&mut self.wins) {
            retire(st, &w.surface);
        }
    }

    fn rebuild(&mut self, st: &mut State) {
        self.drop_all(st);
        for (o, n) in st.outputs_now() {
            self.make(st, &o, &n);
        }
    }
}

impl Part for ScreenCorners {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        self.made_for = setting(&st.shell.cfg);
        st.shell.want("clients");
    }

    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<Windows>() {
            self.step_aside(st);
        }
    }

    fn output_added(&mut self, st: &mut State, output: &WlOutput, name: &str) {
        if !self.wins.iter().any(|w| w.output == name) {
            self.make(st, output, name);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if let Some(i) = self.wins.iter().position(|w| w.output == name) {
            let w = self.wins.remove(i);
            retire(st, &w.surface);
        }
    }

    fn config_changed(&mut self, st: &mut State, _: bool) {
        let now = setting(&st.shell.cfg);
        if now != self.made_for {
            self.made_for = now;
            self.rebuild(st);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.wins.iter().any(|w| Rc::ptr_eq(&w.surface, s)) {
            let name = s.output.clone();
            self.output_removed(st, &name);
        }
    }

    fn quit(&mut self, st: &mut State) {
        self.drop_all(st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn away_only_under_a_full_screen_app_in_the_space_shown() {
        use tessera_core::services::clients::{Client, Monitor, WsRef};
        let ws = |id| WsRef { id, ..Default::default() };
        let app = |id, fullscreen| Client { mapped: true, fullscreen, workspace: ws(id), ..Default::default() };
        let mon = |name: &str, id| Monitor { name: name.into(), active: ws(id), ..Default::default() };
        let mut w = Windows { monitors: vec![mon("A", 1), mon("B", 2)], clients: vec![app(1, 2), app(2, 1), app(3, 2)], ..Default::default() };
        assert!(full(&w, "A") && !full(&w, "B") && !full(&w, "gone"));
        w.monitors[0].active = ws(2);
        w.monitors[1].active = ws(3);
        assert!(!full(&w, "A") && full(&w, "B"));
    }

    #[test]
    fn on_by_default_at_twelve() {
        assert_eq!(setting(&json!({})), (true, 12));
        assert_eq!(setting(&json!({"appearance": {"screenCorners": false, "screenCornerRadius": 20}})), (false, 20));
    }
}
