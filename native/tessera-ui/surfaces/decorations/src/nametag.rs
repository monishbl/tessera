//! A window's name typed over its tag, and a name's menu (nametag.slint). What
//! is asked for is the host's (wm/names.rs, the shell state's `names`): it
//! says where, and ends it when the window goes, something covers it or a
//! minute passes. This draws it over that display and answers. The surface is
//! there only while it's used: nothing is left over the screen after.

use crate::{ui, NAME};
use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, VecModel};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::rc::Rc;
use tessera_core::wayland::{Spec, State, Surface};
use tessera_core::wm::ask;

pub const NS: &str = "tessera:nametag";
const SIZES: [(&str, &str); 3] = [("Small", "small"), ("Medium", "medium"), ("Large", "large")];
// (the menu's rows)
const SEP: usize = 3;
const RENAME: usize = 4;
const REMOVE: usize = 5;

pub enum Msg {
    Done(String),
    Cancel,
    Chosen(i32),
    Step(i32),
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::NameTag,
}

#[derive(Default)]
pub struct NameTag {
    win: Option<Win>,
    /// what it's showing (the state's `names`), Null while it goes
    shown: Value,
}

/// The state asks for this surface (typing in the bar is the bar's)
pub fn wanted(names: &Value) -> bool {
    matches!(names["at"].as_str(), Some("tag" | "menu")) && !names["window"].as_str().unwrap_or("").is_empty()
}

/// The next row an arrow goes to (never the line between them)
pub fn step(current: i32, d: i32) -> i32 {
    let last = REMOVE as i32;
    let mut i = if current < 0 { if d > 0 { 0 } else { last } } else { (current + d).clamp(0, last) };
    if i == SEP as i32 {
        i += d.signum();
    }
    i
}

fn rows(size: i64) -> Vec<ui::WMenuRow> {
    let row = |t: &str, checked: bool| ui::WMenuRow { text: t.into(), header: false, separator: false, enabled: true, checked };
    let mut v: Vec<ui::WMenuRow> = SIZES.iter().enumerate().map(|(i, s)| row(s.0, i as i64 == size)).collect();
    v.push(ui::WMenuRow { separator: true, ..row("", false) });
    v.push(row("Rename…", false));
    v.push(row("Remove Name", false));
    v
}

impl NameTag {
    /// The shell state changed
    pub fn sync(&mut self, st: &mut State, names: &Value) {
        if !wanted(names) {
            self.close(st);
            return;
        }
        if self.shown == *names {
            return;
        }
        let output = names["output"].as_str().unwrap_or("").to_string();
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            self.drop_win(st);
        }
        if self.win.is_none() && !self.make(st, &output) {
            ask("names.cancel", json!([]));
            return;
        }
        let w = self.win.as_ref().unwrap();
        let n = |k: &str| names[k].as_f64().unwrap_or(0.0) as f32;
        let menu = names["at"] == "menu";
        w.ui.set_editing(false); // (made anew: its text and its focus)
        if menu {
            w.ui.set_rows(ModelRc::new(VecModel::from(rows(names["size"].as_i64().unwrap_or(0)))));
            w.ui.set_rows_h(5.0 * 28.0 + 11.0);
            w.ui.set_point_x(n("x"));
            w.ui.set_point_y(n("y"));
            w.ui.set_current(-1);
        } else {
            w.ui.set_tag_x(n("x"));
            w.ui.set_tag_y(n("y"));
            w.ui.set_tag_w(n("w"));
            w.ui.set_tag_h(n("h"));
            w.ui.set_tag_size(names["size"].as_i64().unwrap_or(0) as i32);
            w.ui.set_name_was(names["name"].as_str().unwrap_or("").into());
        }
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        w.surface.show(0, 0);
        st.set_input_region(&w.surface, None);
        w.ui.set_menu_open(menu);
        if menu {
            w.ui.invoke_take_keys();
        } else {
            w.ui.set_editing(true);
        }
        self.shown = names.clone();
    }

    fn make(&mut self, st: &mut State, output: &str) -> bool {
        let Some(wl) = st.output_named(output) else { return false };
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((&wl, output)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::Exclusive,
            margin_left: 0,
        });
        let ui = ui::NameTag::new().expect("NameTag");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
        let to = st.shell.sender(NAME);
        let t = to.clone();
        ui.on_done(move |s| t(Box::new(Msg::Done(s.to_string()))));
        let t = to.clone();
        ui.on_cancel(move || t(Box::new(Msg::Cancel)));
        let t = to.clone();
        ui.on_chosen(move |i| t(Box::new(Msg::Chosen(i))));
        ui.on_step(move |d| to(Box::new(Msg::Step(d))));
        ui.show().expect("show window name");
        self.win = Some(Win { output: output.to_string(), surface, ui });
        true
    }

    /// Ended: the keyboard and the clicks are the windows' again at once; the
    /// menu's surface stays for its way out (after_frame)
    fn close(&mut self, st: &mut State) {
        if self.shown.is_null() {
            return;
        }
        self.shown = Value::Null;
        let Some(w) = &self.win else { return };
        w.ui.set_editing(false);
        w.ui.set_menu_open(false);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        st.set_input_region(&w.surface, Some(&[]));
        w.surface.wl.commit();
        self.gone(st);
    }

    /// Closed, and its menu back where it came from (or never drawn)
    pub fn gone(&mut self, st: &mut State) {
        if self.shown.is_null() && self.win.as_ref().is_some_and(|w| w.ui.get_menu_t() <= 0.001) {
            self.drop_win(st);
        }
    }

    pub fn drop_win(&mut self, st: &mut State) {
        if let Some(w) = self.win.take() {
            w.surface.hide(); // (unmapped now: dropping the window alone leaves it on screen)
            st.drop_surface(&w.surface);
        }
        self.shown = Value::Null;
    }

    pub fn on(&self, output: &str) -> bool {
        self.win.as_ref().is_some_and(|w| w.output == output)
    }
    pub fn is(&self, s: &Rc<Surface>) -> bool {
        self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s))
    }

    pub fn message(&mut self, m: Msg) {
        let addr = self.shown["window"].as_str().unwrap_or("").to_string();
        if addr.is_empty() {
            return; // (already ended)
        }
        match m {
            Msg::Done(name) => ask("names.window", json!([addr, name])),
            Msg::Cancel => ask("names.cancel", json!([])),
            Msg::Chosen(i) => match i as usize {
                RENAME => ask("names.rename", json!([])),
                REMOVE => ask("names.window", json!([addr, ""])),
                i => {
                    if let Some(s) = SIZES.get(i) {
                        ask("names.size", json!([addr, s.1]));
                    }
                }
            },
            Msg::Step(d) => {
                if let Some(w) = &self.win {
                    w.ui.set_current(step(w.ui.get_current(), d));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_tag_or_a_menu_is_this_ones() {
        assert!(wanted(&json!({"window": "0x1", "at": "tag"})) && wanted(&json!({"window": "0x1", "at": "menu"})));
        assert!(!wanted(&json!({"window": "0x1", "at": "bar"})) && !wanted(&Value::Null) && !wanted(&json!({"at": "menu"})));
    }

    #[test]
    fn the_arrows_pass_over_the_line() {
        assert_eq!((step(-1, 1), step(-1, -1)), (0, 5));
        assert_eq!((step(2, 1), step(4, -1)), (4, 2));
        assert_eq!((step(5, 1), step(0, -1)), (5, 0));
        let r = rows(1);
        assert!(r[1].checked && !r[0].checked && r[SEP].separator && r.len() == REMOVE + 1);
    }
}
