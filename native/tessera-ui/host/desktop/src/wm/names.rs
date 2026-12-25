//! Names you give windows and spaces (user, 24 Dec). Only for now: a
//! window's goes when it closes, a space's when the space goes, all of them
//! when the session ends. They're kept in Hyprland's own folder for this
//! session ($XDG_RUNTIME_DIR/hypr/<instance>, in memory, never on the disk),
//! so the shell starting again keeps them and the next login has none.
//!
//! A window's name shows as a tag on it (the glass plugin draws it, so it
//! moves with the window: `tag` in hypr/plugin/tessera-glass/tags.cpp),
//! beside the app in the menu bar, and in place of its title in the Overview,
//! the switcher and the dock. A space's shows in place of "Space 3" wherever
//! spaces::Info::title says it. Titles themselves stay as the apps give them:
//! layouts.rs and reopen.rs tell windows apart by them.

use super::hx;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The longest name kept, in characters
pub const MAX: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WinName {
    pub name: String,
    /// whose it is: Hyprland gives a closed window's address to a later one
    pub pid: i64,
    /// how large its tag is (the name in the bar stays as it is): 0 small, 1, 2 large
    #[serde(default)]
    pub size: u8,
}

/// The sizes, as the plugin and `names size` call them
pub const SIZES: [&str; 3] = ["small", "medium", "large"];

/// Where a name's tag is, as the plugin says it when it's clicked twice
/// (edit) or with the right button (menu): `edit,ADDR,x,y,w,h,px,py`, global
#[derive(Clone, Debug, PartialEq)]
pub struct TagClick {
    pub menu: bool,
    pub address: String,
    pub rect: [f64; 4],
    pub pointer: (f64, f64),
}

pub fn tag_click(data: &str) -> Option<TagClick> {
    let f: Vec<&str> = data.trim().split(',').collect();
    if f.len() < 8 || !matches!(f[0], "edit" | "menu") {
        return None;
    }
    let mut n = [0f64; 6];
    for (o, s) in n.iter_mut().zip(&f[2..8]) {
        *o = s.parse::<f64>().ok().filter(|v| v.is_finite())?;
    }
    Some(TagClick { menu: f[0] == "menu", address: addr(f[1]), rect: [n[0], n[1], n[2], n[3]], pointer: (n[4], n[5]) })
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Names {
    #[serde(default)]
    pub windows: BTreeMap<String, WinName>,
    #[serde(default)]
    pub spaces: BTreeMap<i32, String>,
    /// spaces Hyprland just let go of: their names go in a moment, unless the
    /// space only took another number (it says so after)
    #[serde(skip)]
    leaving: BTreeSet<i32>,
    /// numbers spaces moved to a moment ago (until `settle`)
    #[serde(skip)]
    moved: BTreeSet<i32>,
}

/// One line, trimmed, not longer than MAX ("" none)
pub fn clean(s: &str) -> String {
    let one = s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    one.chars().take(MAX).collect::<String>().trim_end().to_string()
}

fn addr(a: &str) -> String {
    let a = a.trim();
    if a.starts_with("0x") { a.to_string() } else { format!("0x{a}") }
}

/// A panel over the bar, or with the keyboard (the bar's own menus aren't)
pub fn hides_the_bar(open: &str) -> bool {
    !matches!(open, "" | "windowMenu" | "systemMenu")
}

/// Whether Hyprland's event ends the typing of `asked`'s name: it closed,
/// another window came in front, something went full screen, or you moved on
pub fn ends_asking(asked: &str, event: &str, data: &str) -> bool {
    match event {
        "closewindow" => addr(data) == asked,
        // (none in front: the bar has the keyboard)
        "activewindowv2" => !matches!(data.trim(), "" | ",") && addr(data) != asked,
        "fullscreen" => data.trim() != "0",
        "workspacev2" | "focusedmonv2" => true,
        _ => false,
    }
}

impl Names {
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty() && self.spaces.is_empty()
    }
    /// ("" takes the name away.) True when something changed
    pub fn set_window(&mut self, address: &str, pid: i64, name: &str) -> bool {
        let (a, n) = (addr(address), clean(name));
        if n.is_empty() {
            return self.windows.remove(&a).is_some();
        }
        // (named again: as large as it was)
        let size = self.windows.get(&a).filter(|w| w.pid == pid).map_or(0, |w| w.size);
        let v = WinName { name: n, pid, size };
        self.windows.insert(a, v.clone()) != Some(v)
    }
    /// How large a window's name is shown. True when it changed
    pub fn set_size(&mut self, address: &str, size: &str) -> bool {
        let Some(i) = SIZES.iter().position(|s| *s == size) else { return false };
        match self.windows.get_mut(&addr(address)) {
            Some(w) if w.size != i as u8 => {
                w.size = i as u8;
                true
            }
            _ => false,
        }
    }
    pub fn set_space(&mut self, id: i32, name: &str) -> bool {
        let n = clean(name);
        self.leaving.remove(&id);
        if n.is_empty() || id <= 0 {
            return self.spaces.remove(&id).is_some();
        }
        self.spaces.insert(id, n.clone()) != Some(n)
    }
    pub fn window_closed(&mut self, address: &str) -> bool {
        self.windows.remove(&addr(address)).is_some()
    }
    /// A space went (true: look again in a moment, `settle`)
    pub fn space_gone(&mut self, id: i32) -> bool {
        self.spaces.contains_key(&id) && self.leaving.insert(id)
    }
    /// A space came: a new one never takes the name of the one before it
    pub fn space_new(&mut self, id: i32) -> bool {
        // (a space moved here a moment ago: Hyprland says its number went and
        // came again only now, and the name is the moved one's)
        self.leaving.remove(&id) && !self.moved.contains(&id) && self.spaces.remove(&id).is_some()
    }
    /// The spaces that went, or moved, a moment ago: only those still there
    /// (`live`) keep a name
    pub fn settle(&mut self, live: &BTreeSet<i32>) -> bool {
        let mut look = std::mem::take(&mut self.leaving);
        look.append(&mut self.moved);
        let n = self.spaces.len();
        self.spaces.retain(|id, _| !look.contains(id) || live.contains(id));
        n != self.spaces.len()
    }
    /// Spaces took other numbers, all at once: each name goes with its space,
    /// and a number's last owner leaves none behind
    pub fn renumbered(&mut self, pairs: &[(i32, i32)]) -> bool {
        let before = self.spaces.clone();
        // (one after the other, as Hyprland does them: a swap goes by way of a third)
        for (from, to) in pairs {
            let n = self.spaces.remove(from);
            self.leaving.remove(from);
            self.leaving.remove(to);
            self.spaces.remove(to);
            self.moved.insert(*to);
            if let Some(n) = n {
                self.spaces.insert(*to, n);
            }
        }
        before != self.spaces
    }
    /// Kept from before the shell started again: only what is still there
    pub fn only(&mut self, windows: &BTreeMap<String, i64>, spaces: &BTreeSet<i32>) {
        self.windows.retain(|a, w| windows.get(a) == Some(&w.pid));
        self.spaces.retain(|id, _| spaces.contains(id));
    }

    fn path() -> Option<PathBuf> {
        tessera_core::services::hypr::dir().map(|d| d.join("tessera-names.json"))
    }
    pub fn load() -> Self {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let Some(p) = Self::path() else { return };
        if self.is_empty() {
            let _ = std::fs::remove_file(p);
            return;
        }
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = p.with_extension("new");
        let ok = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(serde_json::to_string(self).unwrap_or_default().as_bytes()));
        if ok.is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }

    /// A name taken away: its tag goes at once (the plugin keeps the ones
    /// `send_tags` doesn't say again a moment longer)
    pub fn drop_tag(&self, address: &str) {
        let a = address.to_string();
        tessera_core::work::spawn(move || {
            hx::glass_command(&format!("tag {a}"));
        });
    }

    /// The glass plugin's tags, all of them (it starts blank each time it loads)
    pub fn send_tags(&self, dark: bool, material: bool) {
        let v: Vec<(String, String, usize)> = self.windows.iter().map(|(a, w)| (a.clone(), w.name.clone(), (w.size as usize).min(SIZES.len() - 1))).collect();
        tessera_core::work::spawn(move || {
            if !hx::glass_available() {
                return;
            }
            hx::glass_command(&format!("tags {}", if material { "material" } else if dark { "dark" } else { "light" }));
            for (a, n, size) in v {
                // (before its tag; a plugin from before sizes says no, and draws it small)
                if size > 0 {
                    hx::glass_command(&format!("tag-size {a} {}", SIZES[size]));
                }
                hx::glass_command(&format!("tag {a} {n}"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(clean("  Chapter\n 3\t "), "Chapter 3");
        assert_eq!(clean("\u{1b}[1m"), "[1m");
        assert_eq!(clean(&"é".repeat(80)).chars().count(), MAX);
        assert_eq!(clean(" \n "), "");
    }

    #[test]
    fn a_tag_says_where_it_was_clicked() {
        let c = tag_click("menu,0xa1,10.0,28.5,90.0,24.0,40.2,33.0").unwrap();
        assert!(c.menu && c.address == "0xa1" && c.rect == [10.0, 28.5, 90.0, 24.0] && c.pointer == (40.2, 33.0));
        assert!(!tag_click("edit,a1,-10,0,1,1,1,1").unwrap().menu);
        assert_eq!(tag_click("edit,0xa1,10,28"), None);
        assert_eq!(tag_click("edit,0xa1,NaN,0,1,1,1,1"), None);
        assert_eq!(tag_click("other,0xa1,0,0,1,1,1,1"), None);
    }

    #[test]
    fn a_size_stays_with_its_name() {
        let mut n = Names::default();
        assert!(!n.set_size("0xa", "large"), "no name, no size");
        n.set_window("0xa", 7, "one");
        assert!(n.set_size("a", "large") && !n.set_size("0xa", "large") && !n.set_size("0xa", "huge"));
        n.set_window("0xa", 7, "two");
        assert_eq!(n.windows["0xa"].size, 2);
        // another window there, and one named again after its name went: small
        n.set_window("0xa", 8, "three");
        assert_eq!(n.windows["0xa"].size, 0);
        // (kept from before there were sizes)
        let old: Names = serde_json::from_str(r#"{"windows":{"0xb":{"name":"x","pid":3}}}"#).unwrap();
        assert_eq!(old.windows["0xb"].size, 0);
    }

    #[test]
    fn typing_a_name_ends_when_the_bar_is_covered() {
        let e = |n: &str, d: &str| ends_asking("0xa1", n, d);
        assert!(e("closewindow", "a1") && !e("closewindow", "b2"));
        assert!(e("fullscreen", "1") && !e("fullscreen", "0"));
        assert!(e("activewindowv2", "b2") && !e("activewindowv2", "a1") && !e("activewindowv2", "") && !e("activewindowv2", ","));
        assert!(e("workspacev2", "2,2") && !e("windowtitlev2", "a1,x"));
        assert!(hides_the_bar("overview") && !hides_the_bar("") && !hides_the_bar("windowMenu"));
    }

    #[test]
    fn a_windows_name_goes_with_it() {
        let mut n = Names::default();
        assert!(n.set_window("0xa1", 7, "Chapter 3"));
        assert!(!n.set_window("a1", 7, "Chapter 3"), "the same");
        // (the event says the address without its 0x)
        assert!(n.window_closed("a1"));
        assert!(!n.window_closed("a1"));
        // cleared by hand
        n.set_window("0xb", 7, "x");
        assert!(n.set_window("0xb", 7, " "));
        assert!(n.is_empty());
    }

    #[test]
    fn a_later_window_at_the_same_address_has_none() {
        let mut n = Names::default();
        n.set_window("0xa", 7, "one");
        n.set_window("0xb", 8, "two");
        n.set_space(2, "Thesis");
        n.set_space(3, "Gone");
        n.only(&BTreeMap::from([("0xa".to_string(), 99), ("0xb".to_string(), 8)]), &BTreeSet::from([1, 2]));
        assert_eq!(n.windows.keys().collect::<Vec<_>>(), ["0xb"]);
        assert_eq!(n.spaces, BTreeMap::from([(2, "Thesis".to_string())]));
    }

    #[test]
    fn a_name_follows_its_space_and_leaves_none_behind() {
        let mut n = Names::default();
        n.set_space(3, "Thesis");
        n.set_space(4, "Invoices");
        // 3 emptied and went; 4 closes up to 3
        assert!(n.space_gone(3));
        assert!(n.renumbered(&[(4, 3)]));
        // (said late: 3 went and came again as 4's windows moved in)
        n.space_gone(3);
        assert!(!n.space_new(3));
        assert!(!n.settle(&BTreeSet::from([1, 3])), "3 is Invoices now, and stays");
        assert_eq!(n.spaces, BTreeMap::from([(3, "Invoices".to_string())]));
        // an unnamed one takes its number: no name
        assert!(n.renumbered(&[(5, 3)]));
        assert!(n.spaces.is_empty());
        // two that swap, by way of a third
        n.set_space(1, "a");
        n.set_space(2, "b");
        n.renumbered(&[(1, 90), (2, 1), (90, 2)]);
        assert_eq!(n.spaces, BTreeMap::from([(1, "b".to_string()), (2, "a".to_string())]));
    }

    #[test]
    fn a_space_that_went_takes_its_name() {
        let mut n = Names::default();
        n.set_space(3, "Thesis");
        assert!(!n.space_gone(2), "no name, nothing to do");
        assert!(n.space_gone(3));
        assert!(n.settle(&BTreeSet::from([1])));
        assert!(n.is_empty());
        // a new space 3, made at once: not named either
        n.set_space(3, "Thesis");
        n.space_gone(3);
        assert!(n.space_new(3));
        assert!(n.is_empty());
        // one that just comes (nothing had gone) keeps what it has
        n.set_space(3, "Thesis");
        assert!(!n.space_new(3));
        assert_eq!(n.spaces.len(), 1);
    }
}
