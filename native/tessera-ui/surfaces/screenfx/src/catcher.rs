//! Popovers close on a press on any screen (rust.surfaces: clickcatcher;
//! tessera_core::outside says what is open). It maps nothing.
//!
//! Two ways a press elsewhere reaches the shell:
//! - Hyprland 0.56 keeps the pointer with a layer that holds the keyboard
//!   exclusively, as every open panel and menu does, even when it is over
//!   another screen: the press comes to the panel's own window at a position
//!   off it (core wayland.rs: `Part::pointer_pressed_outside`). Every open
//!   popover closes.
//! - A press on one of the shell's surfaces on another output (a bar, a
//!   dock, the desktop): the popovers that aren't on that output close.
//!
//! And (1 Dec) two ways a window takes over, now that the light popovers
//! hold the keyboard on demand, not exclusively (outside::POPOVER_KEYS):
//! - the keyboard leaves the shell for a window (a click in it, a shortcut
//!   that focuses one): every open popover closes;
//! - the active window or a screen's space changes (a window closed with
//!   the shortcut, Alt-Tab, another space): every open popover closes.
//!
//! (18 Nov: transparent catcher layers mapped on the other screens while a
//! panel was open made Hyprland move its monitor focus, so the "display you
//! moved to" cue played at each open and close, and on 0.56 they never got
//! the press anyway.)

use super::*;
use tessera_core::outside::{self, Elsewhere, PANELS_OWNER};
use tessera_core::services::bridge::{self, ShellState};
use tessera_core::shell::Part;

const NAME: &str = outside::CATCHER;

#[derive(Default)]
pub struct ClickCatcher {
    /// a moment after the keyboard left one of the shell's surfaces: where it went
    recheck: slint::Timer,
    /// the active window and each screen's space, as last seen
    windows: Option<String>,
}

/// After the keyboard left a shell surface: is it with a window now?
struct Recheck;

/// How long the keyboard may be away before it counts as gone to a window
/// (a popover's own menu or sheet takes it straight after)
const RECHECK_MS: u64 = 150;

/// What a change of means a window took over: the active window and the
/// space each screen shows (a layer taking the keyboard leaves the active
/// window empty: not a change)
fn windows_key(w: &tessera_core::services::clients::Windows) -> Option<String> {
    if w.active.is_empty() {
        return None;
    }
    let spaces: Vec<i32> = w.monitors.iter().map(|m| m.active.id).collect();
    Some(format!("{} {spaces:?}", w.active))
}

/// The windows changed from `before` to `now`: do the popovers close?
fn windows_took_over(before: Option<&str>, now: Option<&str>) -> bool {
    matches!((before, now), (Some(b), Some(n)) if b != n)
}

/// What is open now: the parts' menus and Panels' panel
fn popovers(st: &State) -> Vec<(&'static str, String)> {
    let mut v = outside::parts_open();
    if let Some(s) = st.shell.get::<ShellState>() {
        if let Some(p) = outside::panel_popover(s.str("open"), s.str("screen")) {
            v.push(p);
        }
    }
    v
}

fn close(st: &mut State, owners: Vec<&'static str>, why: &str) {
    if owners.is_empty() {
        return;
    }
    if tessera_core::env::is_set("DEBUG") {
        eprintln!("debug: outside press ({why}) closes {owners:?}");
    }
    for owner in owners {
        if owner == PANELS_OWNER {
            bridge::call(&["panels", "close"]);
        } else {
            outside::close(&st.tx, owner);
            let _ = st.tx.send(tessera_core::Msg::Part(owner, Box::new(Elsewhere)));
        }
    }
}

impl Part for ClickCatcher {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        st.shell.want("clients");
    }

    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        use tessera_core::services::clients::Windows;
        if what != std::any::TypeId::of::<Windows>() {
            return;
        }
        let Some(now) = st.shell.get::<Windows>().map(windows_key) else { return };
        let Some(now) = now else { return };
        let before = self.windows.replace(now.clone());
        if super::on() && windows_took_over(before.as_deref(), Some(&now)) {
            let owners = outside::closed_off_window(&popovers(st));
            close(st, owners, "another window or space");
        }
    }

    /// The keyboard left one of the shell's surfaces: if a moment later no
    /// shell surface has it, a window took it and the popovers close
    fn keyboard_left(&mut self, st: &mut State, _s: &Rc<Surface>) {
        if !super::on() || popovers(st).is_empty() {
            return;
        }
        let tx = st.tx.clone();
        self.recheck.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(RECHECK_MS), move || {
            let _ = tx.send(tessera_core::Msg::Part(NAME, Box::new(Recheck)));
        });
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn std::any::Any + Send>) {
        if msg.downcast_ref::<Recheck>().is_some() && st.keyboard_surface().is_none() {
            let owners = outside::closed_off_window(&popovers(st));
            close(st, owners, "the keyboard went to a window");
        }
    }

    /// A press on any of the shell's surfaces: the popovers on other screens close
    fn pointer_pressed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if !super::on() {
            return;
        }
        let owners = outside::closed_by(&popovers(st), &s.output);
        close(st, owners, &format!("on {} of {}", s.namespace, s.output));
    }

    /// A press off the window holding the pointer (another screen): every
    /// open popover closes
    fn pointer_pressed_outside(&mut self, st: &mut State, s: &Rc<Surface>) {
        if !super::on() {
            return;
        }
        let owners = outside::closed_off_window(&popovers(st));
        close(st, owners, &format!("off {}", s.namespace));
    }
}

#[cfg(test)]
mod tests {
    use super::windows_took_over;

    #[test]
    fn a_window_or_space_change_closes_the_popovers() {
        // (the first reading only sets the baseline)
        assert!(!windows_took_over(None, Some("a [1]")));
        assert!(!windows_took_over(Some("a [1]"), Some("a [1]")));
        // another window, another space
        assert!(windows_took_over(Some("a [1]"), Some("b [1]")));
        assert!(windows_took_over(Some("a [1]"), Some("a [2]")));
        // (a layer taking the keyboard empties the active window: no reading)
        assert!(!windows_took_over(Some("a [1]"), None));
    }
}
