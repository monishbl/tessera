//! Desktop.qml and Windows.qml. Windows.qml groups Hyprland's windows by
//! space for the views: that is `Windows` in core (services::clients, with
//! `covered`, fullscreen and minimized helpers), so nothing is kept here.
//! Desktop.qml's Show Desktop is: the windows of the space on each display (24
//! Dec: only the focused display's went before) step aside to a hidden special workspace, and come back on the next call, or when the
//! space changes or a window opens.

use super::hx;
use serde_json::{json, Value};
use tessera_core::host::Host;
use tessera_core::services::clients::Windows;

#[derive(Default)]
pub struct Desk {
    /// [(address, space)] of the windows stepped aside
    stashed: Vec<(String, i32)>,
}

/// state.json's record of the windows stepped aside, so a shell that
/// restarts while the desktop shows (an update, a crash) can bring them back
const STASH_KEY: &str = "desktopStash";

fn stash_of(v: &Value) -> Vec<(String, i32)> {
    v.as_array()
        .map(|a| a.iter().filter_map(|e| Some((e.get(0)?.as_str()?.to_string(), e.get(1)?.as_i64()? as i32))).filter(|(a, ws)| !a.is_empty() && *ws > 0).collect())
        .unwrap_or_default()
}

fn follow(stashed: &mut [(String, i32)], pairs: &[(i32, i32)]) {
    for (from, to) in pairs {
        for s in stashed.iter_mut().filter(|s| s.1 == *from) {
            s.1 = *to;
        }
    }
}

/// The windows to step aside, with the space each goes back to: those on the
/// space every display shows
fn to_stash(w: &Windows) -> Vec<(String, i32)> {
    let shown: Vec<i32> = w.monitors.iter().map(|m| m.active.id).filter(|id| *id > 0).collect();
    w.clients.iter().filter(|c| shown.contains(&c.workspace.id)).map(|c| (hx::addr(&c.address), c.workspace.id)).collect()
}

impl Desk {
    /// At start: windows a shell before this one stepped aside come back
    pub fn recover(&mut self) {
        let left = stash_of(&hx::state_get(STASH_KEY));
        if !left.is_empty() {
            self.stashed = left;
            self.restore_desktop();
        }
    }

    pub fn showing(&self) -> bool {
        !self.stashed.is_empty()
    }

    pub fn show_desktop(&mut self, h: &Host) {
        if self.showing() {
            return self.restore_desktop();
        }
        let Some(w) = h.st.shell.get::<Windows>() else { return };
        self.stashed = to_stash(w);
        if self.stashed.is_empty() {
            return;
        }
        hx::state_set(STASH_KEY, json!(self.stashed.iter().map(|(a, ws)| json!([a, ws])).collect::<Vec<_>>()));
        for (a, _) in &self.stashed {
            hx::dispatch(format!("hl.dsp.window.move({{ workspace = \"special:tessera-desktop\", follow = false, window = \"address:{a}\" }})"));
        }
    }

    pub fn restore_desktop(&mut self) {
        if self.stashed.is_empty() {
            return;
        }
        hx::state_set(STASH_KEY, json!([]));
        for (a, ws) in std::mem::take(&mut self.stashed) {
            hx::dispatch(format!("hl.dsp.window.move({{ workspace = {ws}, follow = false, window = \"address:{a}\" }})"));
        }
    }

    /// Spaces took other numbers: the windows go back to where theirs is now
    pub fn renumbered(&mut self, pairs: &[(i32, i32)]) {
        if !self.showing() {
            return;
        }
        follow(&mut self.stashed, pairs);
        hx::state_set(STASH_KEY, json!(self.stashed.iter().map(|(a, ws)| json!([a, ws])).collect::<Vec<_>>()));
    }

    /// Leaving the space while the desktop shows brings the windows back
    pub fn event(&mut self, name: &str) {
        if self.showing() && (name == "workspace" || name == "openwindow") {
            self.restore_desktop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_core::services::clients::{Client, Monitor, WsRef};

    #[test]
    fn every_display_shows_its_desktop() {
        let ws = |id: i32| WsRef { id, name: id.to_string() };
        let c = |a: &str, id: i32| Client { address: a.into(), workspace: ws(id), ..Default::default() };
        let m = |name: &str, id: i32, focused: bool| Monitor { name: name.into(), active: ws(id), focused, ..Default::default() };
        let w = Windows {
            clients: vec![c("0xa", 1), c("0xb", 4), c("0xc", 2), c("0xm", -99)],
            monitors: vec![m("eDP-1", 1, true), m("DP-1", 4, false)],
            ..Default::default()
        };
        // each goes back to its own space; a space not in sight (2) stays as it is
        assert_eq!(to_stash(&w), vec![("0xa".to_string(), 1), ("0xb".to_string(), 4)]);
        assert!(to_stash(&Windows::default()).is_empty());
    }

    #[test]
    fn windows_put_aside_go_back_to_the_renumbered_space() {
        let mut s = vec![("a".to_string(), 102), ("b".to_string(), 1)];
        follow(&mut s, &[(101, 3), (102, 4)]);
        assert_eq!(s, vec![("a".to_string(), 4), ("b".to_string(), 1)]);
    }

    #[test]
    fn the_stash_reads_back_and_skips_junk() {
        let v = json!([["0xabc", 3], ["", 2], ["0xdef", 0], "x", ["0x1", 5]]);
        assert_eq!(stash_of(&v), vec![("0xabc".to_string(), 3), ("0x1".to_string(), 5)]);
        assert!(stash_of(&Value::Null).is_empty());
    }
}
