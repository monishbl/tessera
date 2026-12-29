//! What Search (its field empty) and the Overview (under its field) keep at
//! hand (29 Dec): the apps pinned there and the spaces saved, each with its
//! apps' icons. The apps are `search.pinned`; until something is pinned or
//! taken off there, the Dock's. The spaces are the saved layouts
//! (layouts.rs), then the usual setups the host offers (`setups.offer`).
//! `search.pins` turns it off (the usual setups stay in the Overview).

use super::layouts::Layout;
use super::{AppIcons, IconsDone};
use crate::services::apps::Apps;
use crate::services::bridge::ShellState;
use crate::wayland::State;
use serde_json::{json, Value};

/// As many as are shown (Search: two lines of eight, two of three)
pub const MOST_APPS: usize = 16;
pub const MOST_SPACES: usize = 6;
pub const APPS_A_LINE: usize = 8;
pub const SPACES_A_LINE: usize = 3;
/// The icons a space shows; the rest are a number
const FACES: usize = 3;
/// The Dock's apps before anything is changed (surfaces/dock's settings.rs)
const DOCK: &[&str] = &["org.kde.dolphin", "thunar", "firefox", "code", "foot", "org.gnome.Calculator", "org.xfce.mousepad"];

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Layout,
    /// a usual setup, by the host's number
    Setup(i64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub kind: Kind,
    pub name: String,
    /// its apps (desktop ids, or classes), each once
    pub apps: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pins {
    /// (desktop id, name), the installed ones
    pub apps: Vec<(String, String)>,
    pub spaces: Vec<Space>,
}

/// A pin as a window draws it
#[derive(Clone, Default)]
pub struct AppView {
    pub name: String,
    pub icon: Option<slint::Image>,
}
#[derive(Clone, Default)]
pub struct SpaceView {
    pub name: String,
    pub sub: String,
    pub icons: Vec<slint::Image>,
    pub more: i32,
    /// a usual setup, not saved yet (Save keeps it)
    pub setup: bool,
}

/// The apps pinned, by desktop id: Search's own, else the Dock's
pub fn app_ids(cfg: &Value) -> Vec<String> {
    let list = |v: &Value| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
    list(&cfg["search"]["pinned"]).or_else(|| list(&cfg["dock"]["pinned"])).unwrap_or_else(|| DOCK.iter().map(|s| s.to_string()).collect())
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The list with an app pinned (at the end), or taken off when it's there
pub fn toggled(ids: &[String], id: &str) -> Vec<String> {
    let mut out: Vec<String> = ids.iter().filter(|x| !same(x, id)).cloned().collect();
    if out.len() == ids.len() {
        out.push(id.to_string());
    }
    out
}

/// Pin an app, or take it off: kept in the settings
pub fn toggle(cfg: &Value, id: &str) {
    crate::cfgfile::set_config("search.pinned", json!(toggled(&app_ids(cfg), id)));
}

pub fn is_pinned(ids: &[String], id: &str) -> bool {
    ids.iter().any(|x| same(x, id))
}

/// The spaces: the saved layouts (the newest first), then the usual setups
pub fn spaces(layouts: &[Layout], offer: &Value, saved_too: bool) -> Vec<Space> {
    let once = |it: &mut dyn Iterator<Item = String>| {
        let mut out: Vec<String> = Vec::new();
        for a in it {
            if !a.is_empty() && !out.iter().any(|x| same(x, &a)) {
                out.push(a);
            }
        }
        out
    };
    let mut kept: Vec<&Layout> = if saved_too { layouts.iter().collect() } else { Vec::new() };
    kept.sort_by_key(|l| std::cmp::Reverse(l.saved));
    let mut out: Vec<Space> = kept
        .iter()
        .map(|l| Space { kind: Kind::Layout, name: l.name.clone(), apps: once(&mut l.windows.iter().map(|w| if w.app.is_empty() { w.class.clone() } else { w.app.clone() })) })
        .collect();
    for s in offer.as_array().into_iter().flatten() {
        let (Some(id), Some(name)) = (s["id"].as_i64(), s["name"].as_str().filter(|n| !n.is_empty())) else { continue };
        let apps = once(&mut s["apps"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)));
        out.push(Space { kind: Kind::Setup(id), name: name.into(), apps });
    }
    out.truncate(MOST_SPACES);
    out
}

impl Pins {
    /// What to show now
    pub fn load(st: &State) -> Pins {
        let cfg = &st.shell.cfg;
        let on = cfg["search"]["pins"].as_bool().unwrap_or(true);
        let apps = match st.shell.get::<Apps>() {
            Some(a) if on => app_ids(cfg).iter().filter_map(|id| a.by_id(id)).map(|e| (e.id.clone(), e.name.clone())).take(MOST_APPS).collect(),
            _ => Vec::new(),
        };
        let none = Value::Null;
        let offer = st.shell.get::<ShellState>().map_or(&none, |s| s.get("setups.offer"));
        Pins { apps, spaces: spaces(&super::layouts::load(), offer, on) }
    }

    pub fn is_empty(&self) -> bool {
        self.apps.is_empty() && self.spaces.is_empty()
    }

    pub fn count(&self) -> usize {
        self.apps.len() + self.spaces.len()
    }

    /// How they look, with the icons drawn so far (`to` hears IconsDone)
    pub fn views(&self, st: &State, icons: &mut AppIcons, scale: f32, to: impl Fn(Box<dyn std::any::Any + Send>) + Send + 'static) -> (Vec<AppView>, Vec<SpaceView>) {
        let apps = self.apps.iter().map(|(id, name)| AppView { name: name.clone(), icon: icons.get(st, id, 44.0, scale, true) }).collect();
        let spaces = self
            .spaces
            .iter()
            .map(|s| SpaceView {
                name: s.name.clone(),
                sub: match (&s.kind, s.apps.len()) {
                    (Kind::Setup(_), _) => "Usual setup".into(),
                    (_, 1) => "1 app".into(),
                    (_, n) => format!("{n} apps"),
                },
                icons: s.apps.iter().take(FACES).filter_map(|a| icons.get(st, a, 26.0, scale, true)).collect(),
                more: s.apps.len().saturating_sub(FACES) as i32,
                setup: matches!(s.kind, Kind::Setup(_)),
            })
            .collect();
        icons.flush(to);
        (apps, spaces)
    }

    /// Open pin `i` (the apps, then the spaces)
    pub fn open(&self, st: &State, i: usize) {
        if let Some((id, _)) = self.apps.get(i) {
            if let Some(e) = st.shell.get::<Apps>().and_then(|a| a.by_id(id)) {
                crate::services::apps::launch(e);
            }
        } else if let Some(s) = self.spaces.get(i.wrapping_sub(self.apps.len())) {
            match s.kind {
                Kind::Layout => super::ask("tiling.restoreLayout", json!([s.name])),
                Kind::Setup(id) => super::ask("tiling.openSetup", json!([id])),
            }
        }
    }

    /// Keep a usual setup as a layout
    pub fn save(&self, i: usize) {
        if let Some(Space { kind: Kind::Setup(id), .. }) = self.spaces.get(i.wrapping_sub(self.apps.len())) {
            super::ask("tiling.saveSetup", json!([id]));
        }
    }
}

/// Icons for the pins, as Search's own message carries them
pub type Drawn = IconsDone;

/// Where the arrow keys are while the field is empty
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum At {
    /// in the field: nothing picked
    #[default]
    Field,
    Pin(usize),
    /// the rows under the pins (the reading list)
    Rows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// The pins as lines: (the first one's number, how many, columns)
fn lines(apps: usize, spaces: usize) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for (start, n, cols) in [(0, apps, APPS_A_LINE), (apps, spaces, SPACES_A_LINE)] {
        for i in (0..n).step_by(cols) {
            out.push((start + i, cols.min(n - i), cols));
        }
    }
    out
}

/// An arrow key from `at`, over `apps` and `spaces` pins with `rows` under
pub fn step(at: At, dir: Dir, apps: usize, spaces: usize, rows: usize) -> At {
    let ls = lines(apps, spaces);
    let Some(last) = ls.last() else { return if rows > 0 { At::Rows } else { At::Field } };
    match (at, dir) {
        (At::Field, Dir::Down) => At::Pin(0),
        (At::Field, _) => At::Field,
        (At::Rows, Dir::Up) => At::Pin(last.0),
        (At::Rows, _) => At::Rows,
        (At::Pin(i), Dir::Left) => At::Pin(i.saturating_sub(1)),
        (At::Pin(i), Dir::Right) => At::Pin((i + 1).min(apps + spaces - 1)),
        (At::Pin(i), Dir::Up | Dir::Down) => {
            let l = ls.iter().position(|l| i < l.0 + l.1).unwrap_or(0);
            // (the one over or under it, by where it is across the line)
            let across = ((i - ls[l].0) as f32 + 0.5) / ls[l].2 as f32;
            let to = if dir == Dir::Down { l + 1 } else if l == 0 { return At::Field } else { l - 1 };
            match ls.get(to) {
                Some(t) => At::Pin(t.0 + ((across * t.2 as f32) as usize).min(t.1 - 1)),
                None if rows > 0 => At::Rows,
                None => at,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::layouts::SavedWin;
    use super::*;

    #[test]
    fn the_docks_apps_until_something_is_pinned_here() {
        assert_eq!(app_ids(&json!({"dock": {"pinned": ["firefox"]}})), ["firefox"]);
        assert_eq!(app_ids(&json!({"dock": {"pinned": ["firefox"]}, "search": {"pinned": ["kitty"]}})), ["kitty"]);
        // (all taken off: none, not the Dock's again)
        assert!(app_ids(&json!({"dock": {"pinned": ["firefox"]}, "search": {"pinned": []}})).is_empty());
        assert_eq!(app_ids(&json!({})).len(), DOCK.len());
    }

    #[test]
    fn pinned_and_taken_off() {
        let ids = vec!["firefox".to_string(), "kitty".to_string()];
        assert_eq!(toggled(&ids, "code"), ["firefox", "kitty", "code"]);
        assert_eq!(toggled(&ids, "Firefox"), ["kitty"]);
        assert!(is_pinned(&ids, "KITTY") && !is_pinned(&ids, "code"));
    }

    #[test]
    fn saved_spaces_the_newest_first_then_the_usual_setups() {
        let win = |app: &str, class: &str| SavedWin { app: app.into(), class: class.into(), ..Default::default() };
        let l = |name: &str, saved, windows| Layout { name: name.into(), saved, windows, ..Default::default() };
        let all = [l("Old", 1, vec![win("code", "Code")]), l("Work", 9, vec![win("firefox", ""), win("", "kitty"), win("Firefox", "")])];
        let offer = json!([{"id": 3, "name": "Code and Firefox", "apps": ["code", "firefox"]}, {"id": 4, "name": ""}, {"name": "x"}]);
        let s = spaces(&all, &offer, true);
        assert_eq!(s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Work", "Old", "Code and Firefox"]);
        assert_eq!(s[0].apps, ["firefox", "kitty"]);
        assert_eq!(s[2].kind, Kind::Setup(3));
        // (turned off: the usual setups alone, as the Overview had them)
        assert_eq!(spaces(&all, &offer, false).len(), 1);
        assert!(spaces(&[], &Value::Null, true).is_empty());
    }

    #[test]
    fn the_arrows_go_through_the_pins() {
        use Dir::*;
        // 10 apps (8 + 2), 4 spaces (3 + 1), rows under
        let go = |at, d| step(at, d, 10, 4, 5);
        assert_eq!(go(At::Field, Down), At::Pin(0));
        assert_eq!(go(At::Pin(0), Up), At::Field);
        assert_eq!(go(At::Pin(7), Right), At::Pin(8));
        assert_eq!(go(At::Pin(0), Left), At::Pin(0));
        assert_eq!(go(At::Pin(7), Down), At::Pin(9)); // (the last of a shorter line)
        assert_eq!(go(At::Pin(9), Down), At::Pin(10));
        assert_eq!(go(At::Pin(12), Up), At::Pin(9));
        assert_eq!(go(At::Pin(10), Down), At::Pin(13));
        assert_eq!(go(At::Pin(13), Down), At::Rows);
        assert_eq!(go(At::Rows, Up), At::Pin(13));
        // nothing under: it stays; no pins: the rows
        assert_eq!(step(At::Pin(1), Down, 2, 0, 0), At::Pin(1));
        assert_eq!(step(At::Field, Down, 0, 0, 3), At::Rows);
    }
}
