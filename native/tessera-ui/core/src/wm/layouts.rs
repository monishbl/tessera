//! Saved window layouts (~/.config/tessera/layouts.json): a space's windows
//! by app, where each one sat (fractions of its display's usable area, and
//! the snap layout it filled), floating or tiled, and on which display.
//! The host saves and restores them (host/desktop wm/layouts.rs); the
//! Overview's space menu and Spotlight read the names here for their
//! "Restore" rows.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// At most this many layouts are kept (the oldest saved go first)
pub const MAX_LAYOUTS: usize = 30;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedWin {
    /// the desktop entry id when one is known (to start it again), else the class
    pub app: String,
    /// the window's class (to find it again among the open windows)
    pub class: String,
    pub title: String,
    pub floating: bool,
    /// [x, y, w, h] as fractions of its display's usable area
    pub rect: [f64; 4],
    /// the snap layout it filled ("left", "topRight"…), "" none
    pub tile: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub name: String,
    /// the display the space was on (its connector name)
    pub display: String,
    /// when it was saved (ms)
    pub saved: i64,
    /// left to right, then top to bottom
    pub windows: Vec<SavedWin>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    version: u32,
    layouts: Vec<Layout>,
}

pub fn path() -> PathBuf {
    crate::theme::config_path().parent().map(|p| p.join("layouts.json")).unwrap_or_else(|| PathBuf::from("layouts.json"))
}

/// The layouts in a file's text (nothing when it isn't one)
pub fn parse(text: &str) -> Vec<Layout> {
    serde_json::from_str::<File>(text).map(|f| f.layouts).unwrap_or_default().into_iter().filter(|l| !l.name.trim().is_empty() && !l.windows.is_empty()).collect()
}

pub fn text(list: &[Layout]) -> String {
    serde_json::to_string_pretty(&File { version: 1, layouts: list.to_vec() }).unwrap_or_default() + "\n"
}

pub fn load() -> Vec<Layout> {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn store(list: &[Layout]) -> std::io::Result<()> {
    crate::util::write_atomic(&path(), text(list).as_bytes())
}

/// The saved layouts' names, most recently saved first
pub fn names() -> Vec<String> {
    let mut l = load();
    l.sort_by(|a, b| b.saved.cmp(&a.saved));
    l.into_iter().map(|l| l.name).collect()
}

/// `want`, or "want 2", "want 3"… when that name is taken
pub fn unique_name(want: &str, taken: &[String]) -> String {
    let want = want.trim();
    let want = if want.is_empty() { "Layout" } else { want };
    let is_taken = |n: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if !is_taken(want) {
        return want.to_string();
    }
    (2..).map(|n| format!("{want} {n}")).find(|n| !is_taken(n)).unwrap_or_default()
}

/// A layout into the list: one of the same name is replaced; past
/// MAX_LAYOUTS the oldest saved goes
pub fn put(list: &mut Vec<Layout>, layout: Layout) {
    list.retain(|l| !l.name.eq_ignore_ascii_case(&layout.name));
    list.push(layout);
    while list.len() > MAX_LAYOUTS {
        let Some(i) = list.iter().enumerate().min_by_key(|(_, l)| l.saved).map(|(i, _)| i) else { break };
        list.remove(i);
    }
}

pub fn find<'a>(list: &'a [Layout], name: &str) -> Option<&'a Layout> {
    list.iter().find(|l| l.name.eq_ignore_ascii_case(name.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lay(name: &str, saved: i64) -> Layout {
        Layout { name: name.into(), display: "DP-1".into(), saved, windows: vec![SavedWin { app: "foot".into(), class: "foot".into(), ..Default::default() }] }
    }

    #[test]
    fn the_file_round_trips_and_skips_what_is_not_a_layout() {
        let l = vec![lay("Work", 5)];
        assert_eq!(parse(&text(&l)), l);
        assert!(parse("not json").is_empty());
        assert!(parse(r#"{"layouts":[{"name":"","windows":[{}]},{"name":"Empty","windows":[]}]}"#).is_empty());
        // (fields it doesn't know, or misses, are fine)
        let p = parse(r#"{"version":9,"extra":1,"layouts":[{"name":"A","windows":[{"class":"kitty","new":true}]}]}"#);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].windows[0].class, "kitty");
    }

    #[test]
    fn names_are_made_unique() {
        let taken = vec!["Work".to_string(), "work 2".to_string()];
        assert_eq!(unique_name("Work", &taken), "Work 3");
        assert_eq!(unique_name("Play", &taken), "Play");
        assert_eq!(unique_name("  ", &[]), "Layout");
    }

    #[test]
    fn put_replaces_by_name_and_keeps_at_most_the_newest() {
        let mut l = vec![lay("A", 1), lay("B", 2)];
        put(&mut l, lay("a", 3));
        assert_eq!(l.len(), 2);
        assert_eq!(find(&l, "A").unwrap().saved, 3);
        for i in 0..MAX_LAYOUTS as i64 {
            put(&mut l, lay(&format!("N{i}"), 10 + i));
        }
        assert_eq!(l.len(), MAX_LAYOUTS);
        assert!(find(&l, "B").is_none());
        assert!(find(&l, "a").is_none());
    }
}
