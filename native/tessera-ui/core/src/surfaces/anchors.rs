//! Where each menu bar item is, for the menus that open under it (the
//! status menus, the Wi-Fi menu). The bar says where its items sit as it
//! lays them out (`remember`); a menu opened by a shortcut or a command,
//! with no item's x of its own (Panels.anchorX 0), opens under its item
//! all the same (`place`), or, when the bar has no such item, right-aligned
//! under the status area. Before, it opened at the screen's top-left corner.
//!
//! And the item's whole box (`remember_box`, `item`): in Glass a panel grows
//! out of its item's highlight and goes back into it (24 Dec), so it needs
//! more than the left edge. The menus are in the bar's process and read it
//! here as they open and again as they close, as they do the left edge.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// An anchor past any screen's right edge: the menu's own clamp
/// (`min(anchor - off, width - menu - margin)`) right-aligns it
pub const RIGHT: f32 = 1.0e6;

/// An item's highlight on its screen (logical px) and its corners; `w` 0: not known
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Item {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

type Table<K, V> = OnceLock<Mutex<HashMap<K, V>>>;

fn table() -> &'static Mutex<HashMap<(String, String), Item>> {
    static T: Table<(String, String), Item> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// The screens whose bar isn't seen now (an app in full screen over it)
fn unseen() -> &'static Mutex<HashMap<String, ()>> {
    static T: Table<String, ()> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// The bar's item for `panel` on `output` has its left edge at `x`
pub fn remember(output: &str, panel: &str, x: f32) {
    if let Ok(mut t) = table().lock() {
        // (its box, if known, moves along: a click says only where it starts)
        t.entry((output.to_string(), panel.to_string())).or_default().x = x;
    }
}

/// The same, with the whole of its highlight
pub fn remember_box(output: &str, panel: &str, item: Item) {
    if let Ok(mut t) = table().lock() {
        t.insert((output.to_string(), panel.to_string()), item);
    }
}

/// The bar on `output` is seen, or not: out of a bar nobody sees nothing grows
pub fn seen(output: &str, yes: bool) {
    if let Ok(mut t) = unseen().lock() {
        if yes {
            t.remove(output);
        } else {
            t.insert(output.to_string(), ());
        }
    }
}

/// The item gone (the bar no longer shows it)
pub fn forget(output: &str, panel: &str) {
    if let Ok(mut t) = table().lock() {
        t.remove(&(output.to_string(), panel.to_string()));
    }
}

pub fn recall(output: &str, panel: &str) -> Option<f32> {
    table().lock().ok().and_then(|t| t.get(&(output.to_string(), panel.to_string())).map(|i| i.x))
}

/// The box of `panel`'s item on `output`, where it is now. None: no such
/// item, or its bar isn't seen
pub fn item(output: &str, panel: &str) -> Option<Item> {
    if unseen().lock().map_or(true, |t| t.contains_key(output)) {
        return None;
    }
    let i = table().lock().ok()?.get(&(output.to_string(), panel.to_string())).copied()?;
    (i.w > 0.0).then_some(i)
}

/// The box `panel` grows out of, opened with `given`: its item's left edge as
/// the click said it. None: opened by a shortcut or a command (no x), or from
/// somewhere that isn't the item (the island's Sound button): the plain pop,
/// and no going back into an item it never came out of
pub fn clicked(given: f32, output: &str, panel: &str) -> Option<Item> {
    // (the click's is a whole number of px)
    item(output, panel).filter(|i| given > 0.5 && (given - i.x).abs() < 1.5)
}

/// Some bar has an item for `panel`
pub fn any(panel: &str) -> bool {
    table().lock().is_ok_and(|t| t.iter().any(|((_, p), i)| p == panel && i.w > 0.0))
}

/// The anchor a menu uses: the one it was given (a click on its item), else
/// where its item is, else right-aligned (RIGHT)
pub fn resolve(given: f32, remembered: Option<f32>) -> f32 {
    if given.is_finite() && given > 0.5 {
        given
    } else {
        remembered.filter(|x| x.is_finite() && *x > 0.5).unwrap_or(RIGHT)
    }
}

/// `resolve` with the remembered place of `panel`'s item on `output`
pub fn place(given: f32, output: &str, panel: &str) -> f32 {
    resolve(given, recall(output, panel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_without_an_anchor_goes_under_its_item_or_right() {
        // clicked: where the click said
        assert_eq!(resolve(812.0, Some(700.0)), 812.0);
        // a shortcut (no x): under the item the bar placed
        assert_eq!(resolve(0.0, Some(700.0)), 700.0);
        // no such item on the bar: right-aligned, never the top-left corner
        assert_eq!(resolve(0.0, None), RIGHT);
        assert_eq!(resolve(f32::NAN, None), RIGHT);
        remember("T-1", "soundMenu", 1500.0);
        assert_eq!(place(0.0, "T-1", "soundMenu"), 1500.0);
        assert_eq!(place(0.0, "T-2", "soundMenu"), RIGHT);
        forget("T-1", "soundMenu");
        assert_eq!(place(0.0, "T-1", "soundMenu"), RIGHT);
    }

    #[test]
    fn a_panel_grows_out_of_its_items_box() {
        let b = Item { x: 1500.4, y: 3.0, w: 34.0, h: 24.0, r: 6.0 };
        // (only where it starts is known: no box, the plain pop)
        remember("B-1", "wifiMenu", 1500.4);
        assert_eq!(item("B-1", "wifiMenu"), None);
        remember_box("B-1", "wifiMenu", b);
        assert_eq!(item("B-1", "wifiMenu"), Some(b));
        assert_eq!(clicked(1500.0, "B-1", "wifiMenu"), Some(b));
        assert_eq!(recall("B-1", "wifiMenu"), Some(1500.4));
        assert!(any("wifiMenu") && !any("noSuchMenu"));
        // by a shortcut, or from elsewhere: not out of the item
        assert_eq!(clicked(0.0, "B-1", "wifiMenu"), None);
        assert_eq!(clicked(f32::NAN, "B-1", "wifiMenu"), None);
        assert_eq!(clicked(200.0, "B-1", "wifiMenu"), None);
        // a click's left edge alone keeps the rest of the box
        remember("B-1", "wifiMenu", 1480.0);
        assert_eq!(clicked(1480.0, "B-1", "wifiMenu"), Some(Item { x: 1480.0, ..b }));
        // on another screen, under a full-screen app, or the item gone
        assert_eq!(item("B-2", "wifiMenu"), None);
        seen("B-1", false);
        assert_eq!(item("B-1", "wifiMenu"), None);
        assert_eq!(place(0.0, "B-1", "wifiMenu"), 1480.0);
        seen("B-1", true);
        assert!(item("B-1", "wifiMenu").is_some());
        forget("B-1", "wifiMenu");
        assert_eq!(item("B-1", "wifiMenu"), None);
    }
}
