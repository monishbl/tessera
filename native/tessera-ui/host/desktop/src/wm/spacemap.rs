//! SpaceMap.js: each display owns a block of 100 workspace ids (its base),
//! kept per display identity. The parts the host needs to number and plan
//! (assign, basesByName, nextFree, plan); the listing of what a display shows
//! (groups) and the Overview's edge zones are core's (spacemap.rs, wm/spaces.rs).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const STRIDE: i32 = 100;

/// The laptop's own panel (in the nested sandbox, its test output plays it)
pub fn is_builtin(name: &str, sandbox: bool) -> bool {
    ["eDP-", "LVDS-", "DSI-"].iter().any(|p| name.starts_with(p)) || (sandbox && name == "TESSERA-TEST")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mon {
    pub name: String,
    pub description: String,
    pub model: String,
    pub x: i32,
    pub y: i32,
    pub active: i32,
}

/// A display's identity: its description (make, model, serial), else its connector
pub fn key_of(m: &Mon) -> String {
    let d = m.description.trim();
    if d.is_empty() {
        format!("name:{}", m.name)
    } else {
        format!("desc:{d}")
    }
}

/// A display's identity among those connected: key_of, except that a second
/// display with the same description (two of one model whose EDID has no
/// serial) is told apart by its connector, so each has its own block of
/// spaces (the one first by connector name keeps the description)
pub fn key_in(m: &Mon, monitors: &[Mon]) -> String {
    let d = m.description.trim();
    if !d.is_empty() && monitors.iter().any(|o| o.description.trim() == d && o.name < m.name) {
        return format!("name:{}", m.name);
    }
    key_of(m)
}

/// Each connected display's identity (connector -> key), for its block of
/// spaces: a display that was there at the last look (`before`) keeps the one
/// it had. key_in alone gave the second of two of one model the first's
/// identity once that one was unplugged, and with it the first's block: its
/// own spaces, on screen, became another display's (24 Dec). `known` (every
/// display's block, with the connector it was last on) does the same across a
/// restart.
pub fn keys_of(monitors: &[Mon], before: &BTreeMap<String, String>, known: &BTreeMap<String, Disp>) -> BTreeMap<String, String> {
    let by_name = |m: &Mon| format!("name:{}", m.name);
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut rest: Vec<&Mon> = Vec::new();
    for m in monitors {
        match before.get(&m.name).filter(|k| **k == key_of(m) || **k == by_name(m)) {
            Some(k) if !out.values().any(|o| o == k) => {
                out.insert(m.name.clone(), k.clone());
            }
            _ => rest.push(m),
        }
    }
    rest.sort_by(|a, b| a.name.cmp(&b.name));
    for m in rest {
        let (desc, name) = (key_of(m), by_name(m));
        // (the twin known by its connector, on it again, while the
        // description is the other one's, on another connector)
        let twin = known.contains_key(&name) && known.get(&desc).is_some_and(|d| d.name != m.name && known[&name].model_like(m));
        let k = if twin || out.values().any(|o| *o == desc) { name } else { desc };
        out.insert(m.name.clone(), k);
    }
    out
}

/// The connected displays as a set: their identities (key_in), sorted. What
/// a layout is saved for, and what docking or undocking changes.
pub fn set_of(monitors: &[Mon]) -> Vec<String> {
    let mut keys: Vec<String> = monitors.iter().map(|m| key_in(m, monitors)).collect();
    keys.sort();
    keys.dedup();
    keys
}

/// Whether this look sends spaces home (Plan's `returns`): the setting on,
/// not the first look after the shell started (a space someone put on
/// another display before a restart stays there), and a display among `now`
/// that wasn't connected at the last look. Only then: every other look
/// (a space created or moved) would pull a space moved by hand straight back.
pub fn returns_now(on: bool, started: bool, before: &[String], now: &[String]) -> bool {
    on && started && now.iter().any(|k| !before.contains(k))
}

/// The connectors of the displays that arrived since the last look
/// (`before`: the identities connected then; `keys`: connector -> identity now)
pub fn arrived(before: &[String], keys: &BTreeMap<String, String>) -> Vec<String> {
    keys.iter().filter(|(_, k)| !before.contains(k)).map(|(n, _)| n.clone()).collect()
}

/// Spaces sent home only to a display that just arrived: a guest of a
/// display that was already there (put there by hand) stays
pub fn only_to(ops: Vec<Op>, arrived: &[String]) -> Vec<Op> {
    ops.into_iter().filter(|o| !matches!(o, Op::Move { monitor, .. } if !arrived.contains(monitor))).collect()
}

/// A short name for marks and rows: "Built-in", else the model, else the
/// first words of the description, else the connector
pub fn label_of(m: &Mon, sandbox: bool) -> String {
    if is_builtin(&m.name, sandbox) {
        return "Built-in".into();
    }
    let model = m.model.trim();
    if !model.is_empty() && !model.to_lowercase().starts_with("0x") {
        return model.chars().take(18).collect();
    }
    let d = m.description.trim();
    if !d.is_empty() {
        return d.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    }
    m.name.clone()
}

pub fn base_of_id(id: i32) -> i32 {
    id.div_euclid(STRIDE) * STRIDE
}
pub fn number_of(id: i32) -> i32 {
    id - base_of_id(id)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Disp {
    pub base: i32,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub name: String,
}

impl Disp {
    /// It was a display of this one's model when last seen (its label)
    fn model_like(&self, m: &Mon) -> bool {
        self.label == label_of(m, false)
    }
}

/// A base for each connected display (`keys`: keys_of) (the built-in gets 0; with no built-in
/// connected and 0 unused, the first display in the arrangement does; others
/// the next free block), labels and connector names brought up to date
pub fn assign(displays: &BTreeMap<String, Disp>, monitors: &[Mon], keys: &BTreeMap<String, String>, sandbox: bool) -> BTreeMap<String, Disp> {
    let mut next = displays.clone();
    let mut list: Vec<&Mon> = monitors.iter().collect();
    list.sort_by_key(|m| (if is_builtin(&m.name, sandbox) { 0 } else { 1 }, m.x, m.y));
    let builtin_here = list.iter().any(|m| is_builtin(&m.name, sandbox));
    for m in list {
        let k = keys.get(&m.name).cloned().unwrap_or_else(|| key_in(m, monitors));
        if !next.contains_key(&k) {
            let used = |b: i32, n: &BTreeMap<String, Disp>| n.values().any(|d| d.base == b);
            let base = if !used(0, &next) && (is_builtin(&m.name, sandbox) || !builtin_here) {
                0
            } else {
                let mut b = STRIDE;
                while used(b, &next) {
                    b += STRIDE;
                }
                b
            };
            next.insert(k.clone(), Disp { base, ..Default::default() });
        }
        let d = next.get_mut(&k).unwrap();
        d.label = label_of(m, sandbox);
        d.name = m.name.clone();
    }
    next
}

/// The connected displays' bases by connector
pub fn bases_by_name(displays: &BTreeMap<String, Disp>, keys: &BTreeMap<String, String>) -> BTreeMap<String, i32> {
    keys.iter().filter_map(|(n, k)| displays.get(k).map(|d| (n.clone(), d.base))).collect()
}

/// What Hyprland is told a block belongs to (its workspace rules): the
/// identity, but the connector when another connected display has the same
/// description (a "desc:" rule means whichever of the two Hyprland finds first)
pub fn rule_key(key: &str, d: &Disp, monitors: &[Mon]) -> String {
    match key.strip_prefix("desc:") {
        Some(desc) if !d.name.is_empty() && monitors.iter().any(|m| m.description.trim() == desc && m.name != d.name) => format!("name:{}", d.name),
        _ => key.to_string(),
    }
}

/// Where a space came from: the display's identity, and the number it had there
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Home {
    pub key: String,
    pub n: i32,
}

/// The record of where spaces came from, after spaces took other ids
/// (`pairs`, in order): it goes along with them, and a space taken out of the
/// block of a display that isn't connected gets that display as its home (the
/// first one it had stays: undocked twice, it still goes to its own).
pub fn follow(homes: &mut BTreeMap<i32, Home>, pairs: &[(i32, i32)], displays: &BTreeMap<String, Disp>, connected: &BTreeMap<String, String>) {
    for (from, to) in pairs {
        if let Some(h) = homes.remove(from) {
            homes.insert(*to, h);
            continue;
        }
        homes.remove(to);
        if *from <= 0 || *to <= 0 || base_of_id(*from) == base_of_id(*to) {
            continue;
        }
        let was = displays.iter().find(|(_, d)| d.base == base_of_id(*from)).map(|(k, _)| k);
        if let Some(k) = was.filter(|k| !connected.values().any(|c| c == *k)) {
            homes.insert(*to, Home { key: k.clone(), n: number_of(*from) });
        }
    }
}

/// The first free number on a display (base), given every id in use
pub fn next_free(base: i32, ids: &[i32]) -> i32 {
    let mut n = 1;
    while n < STRIDE - 1 && ids.contains(&(base + n)) {
        n += 1;
    }
    base + n
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Renumber { from: i32, to: i32 },
    Move { id: i32, monitor: String },
}

pub struct Ws {
    pub id: i32,
    pub monitor: String,
    pub windows: i64,
}

pub struct Plan<'a> {
    pub bases: &'a BTreeMap<String, i32>,
    pub workspaces: &'a [Ws],
    pub active: &'a BTreeMap<String, i32>,
    pub known: &'a [i32],
    pub migrated: bool,
    pub returns: bool,
}

/// What to change so every space sits on the display it belongs to
pub fn plan(c: &Plan) -> Vec<Op> {
    let mut ops = Vec::new();
    let connected: BTreeMap<i32, &String> = c.bases.iter().map(|(n, b)| (*b, n)).collect();
    let mut ids: Vec<i32> = c.workspaces.iter().map(|w| w.id).filter(|id| *id > 0).collect();
    for w in c.workspaces {
        let Some(&here) = c.bases.get(&w.monitor) else { continue };
        if w.id <= 0 {
            continue;
        }
        let b = base_of_id(w.id);
        if b == here {
            continue;
        }
        if !c.migrated && here != 0 {
            let to = next_free(here, &ids);
            ids.push(to);
            ops.push(Op::Renumber { from: w.id, to });
            continue;
        }
        let Some(home) = connected.get(&b) else { continue }; // a guest
        let fresh = !c.known.contains(&w.id);
        if fresh && w.windows <= 0 && c.active.get(&w.monitor) == Some(&w.id) {
            let to = next_free(here, &ids);
            ids.push(to);
            ops.push(Op::Renumber { from: w.id, to });
        } else if c.returns {
            ops.push(Op::Move { id: w.id, monitor: (*home).clone() });
        }
    }
    ops
}

/// A new space after a display's last (`ids`: every id in use), so it shows
/// at the end of its strip (the first free number could be a gap in the middle)
pub fn after_last(base: i32, ids: &[i32]) -> i32 {
    let top = ids.iter().filter(|i| **i > base && base_of_id(**i) == base).map(|i| number_of(*i)).max().unwrap_or(0);
    let mut n = top + 1;
    while n < STRIDE - 1 && ids.contains(&(base + n)) {
        n += 1;
    }
    if n < STRIDE - 1 { base + n } else { next_free(base, ids) }
}

/// …and after those always shown with fixed numbers (`count`; 0: none), where
/// the + is: with 1 to 5 shown and windows only on 1, it went to the 2 that
/// was there already (25 Dec)
pub fn after_shown(base: i32, ids: &[i32], count: i32) -> i32 {
    let mut all = ids.to_vec();
    all.extend((1..=count.min(STRIDE - 2)).map(|n| base + n));
    after_last(base, &all)
}

/// A window put on a new space in front of `order[pos]`: that space and the
/// ones after it move one along (the last onto `new_id`), and the window
/// takes `order[pos]`. `windows`: every window's (address, space); returns
/// each move (address, to), the window's last.
pub fn insert_moves(order: &[i32], pos: usize, new_id: i32, windows: &[(String, i32)], address: &str) -> Vec<(String, i32)> {
    let mut out = Vec::new();
    for k in pos..order.len() {
        let to = order.get(k + 1).copied().unwrap_or(new_id);
        for (a, ws) in windows {
            if *ws == order[k] && a != address {
                out.push((a.clone(), to));
            }
        }
    }
    if let Some(at) = order.get(pos) {
        out.push((address.to_string(), *at));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twin_displays_without_a_serial_get_a_block_each() {
        let m = |name: &str, x: i32| Mon { name: name.into(), description: "Dell U2720Q".into(), model: "U2720Q".into(), x, ..Default::default() };
        let mons = vec![m("DP-1", 0), m("DP-2", 2560)];
        assert_eq!(key_in(&mons[0], &mons), "desc:Dell U2720Q");
        assert_eq!(key_in(&mons[1], &mons), "name:DP-2");
        let keys = keys_of(&mons, &BTreeMap::new(), &BTreeMap::new());
        let d = assign(&BTreeMap::new(), &mons, &keys, false);
        let bases = bases_by_name(&d, &keys);
        assert_ne!(bases["DP-1"], bases["DP-2"]);
        // alone, it is known by its description again
        assert_eq!(key_in(&mons[1], &mons[1..]), "desc:Dell U2720Q");
    }

    fn mon(name: &str, desc: &str, x: i32) -> Mon {
        Mon { name: name.into(), description: desc.into(), model: "U2720Q".into(), x, ..Default::default() }
    }

    #[test]
    fn blocks_follow_the_display() {
        assert_eq!((base_of_id(103), number_of(103)), (100, 3));
        assert!(is_builtin("eDP-1", false) && !is_builtin("DP-1", false));
        let mons = [mon("DP-1", "Dell A", 1920), mon("eDP-1", "Panel", 0)];
        let none = BTreeMap::new();
        let d = assign(&BTreeMap::new(), &mons, &keys_of(&mons, &none, &BTreeMap::new()), false);
        assert_eq!(d["desc:Panel"].base, 0);
        assert_eq!(d["desc:Dell A"].base, 100);
        assert_eq!(d["desc:Panel"].label, "Built-in");
        let b = bases_by_name(&d, &keys_of(&[mon("DP-1", "Dell A", 0)], &none, &d));
        assert_eq!(b["DP-1"], 100);
    }

    #[test]
    fn a_twin_keeps_its_block_when_the_other_is_unplugged() {
        let (one, two, lap) = (mon("DP-1", "Dell A", 1920), mon("DP-2", "Dell A", 4480), mon("eDP-1", "Panel", 0));
        let all = [lap.clone(), one.clone(), two.clone()];
        let none = BTreeMap::new();
        let keys = keys_of(&all, &none, &BTreeMap::new());
        let d = assign(&BTreeMap::new(), &all, &keys, false);
        assert_eq!((bases_by_name(&d, &keys)["DP-1"], bases_by_name(&d, &keys)["DP-2"]), (100, 200));
        // DP-1 goes: DP-2 stays what it was (it took DP-1's block over)
        let left = [lap.clone(), two.clone()];
        let after = keys_of(&left, &keys, &d);
        assert_eq!(bases_by_name(&d, &after)["DP-2"], 200);
        // also when the shell starts again with it alone
        assert_eq!(bases_by_name(&d, &keys_of(&left, &none, &d))["DP-2"], 200);
        // DP-1 back: its own block again
        let back = keys_of(&all, &after, &d);
        assert_eq!(back, keys);
        // DP-2 gone instead: DP-1 stays; and one display on another
        // connector is still itself
        assert_eq!(bases_by_name(&d, &keys_of(&[lap.clone(), one.clone()], &keys, &d))["DP-1"], 100);
        let single = assign(&BTreeMap::new(), &[one.clone()], &keys_of(&[one], &none, &BTreeMap::new()), false);
        assert_eq!(keys_of(&[two.clone()], &none, &single)["DP-2"], "desc:Dell A");
        // Hyprland's rules name the connector while a twin could be meant
        assert_eq!(rule_key("desc:Dell A", &d["desc:Dell A"], &left), "name:DP-1");
        assert_eq!(rule_key("desc:Dell A", &d["desc:Dell A"], &[lap]), "desc:Dell A");
    }

    #[test]
    fn where_a_space_came_from_goes_along_with_it() {
        let displays: BTreeMap<String, Disp> = [("desc:Panel", 0), ("desc:A", 100), ("desc:B", 200)].iter().map(|(k, b)| (k.to_string(), Disp { base: *b, ..Default::default() })).collect();
        let on = |l: &[(&str, &str)]| -> BTreeMap<String, String> { l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() };
        let home = |k: &str, n| Home { key: k.into(), n };
        let mut h = BTreeMap::new();
        // A gone: 101, 102 taken in by B as 203, 204; then 203 closes up to 202
        let two = on(&[("eDP-1", "desc:Panel"), ("DP-2", "desc:B")]);
        follow(&mut h, &[(101, 203), (102, 204)], &displays, &two);
        follow(&mut h, &[(203, 202), (204, 203)], &displays, &two);
        assert_eq!(h, BTreeMap::from([(202, home("desc:A", 1)), (203, home("desc:A", 2))]));
        // B gone too: A's still are A's, B's own are B's
        let lap = on(&[("eDP-1", "desc:Panel")]);
        follow(&mut h, &[(201, 4), (202, 5), (203, 6)], &displays, &lap);
        assert_eq!(h, BTreeMap::from([(4, home("desc:B", 1)), (5, home("desc:A", 1)), (6, home("desc:A", 2))]));
        // swapped through numbers no space has
        follow(&mut h, &[(4, -1000), (5, -1001), (-1000, 5), (-1001, 4)], &displays, &lap);
        assert_eq!((h[&4].key.as_str(), h[&5].key.as_str()), ("desc:A", "desc:B"));
        // moved from a connected display by hand: no home to go back to
        let mut none = BTreeMap::new();
        follow(&mut none, &[(201, 4)], &displays, &two);
        assert!(none.is_empty());
    }

    #[test]
    fn next_free_skips_used() {
        assert_eq!(next_free(100, &[101, 102, 104]), 103);
    }

    #[test]
    fn a_fresh_empty_space_is_renumbered_into_the_block() {
        let bases: BTreeMap<String, i32> = [("eDP-1".to_string(), 0), ("DP-1".to_string(), 100)].into();
        let ws = [Ws { id: 5, monitor: "DP-1".into(), windows: 0 }];
        let active: BTreeMap<String, i32> = [("DP-1".to_string(), 5)].into();
        let ops = plan(&Plan { bases: &bases, workspaces: &ws, active: &active, known: &[], migrated: true, returns: false });
        assert_eq!(ops, vec![Op::Renumber { from: 5, to: 101 }]);
    }

    #[test]
    fn a_new_space_goes_after_the_last() {
        // 1, 2 and 5 in use: the new one is 6, not the gap at 3
        assert_eq!(after_last(0, &[1, 2, 5, 101]), 6);
        assert_eq!(after_last(100, &[1, 2, 5, 101]), 102);
        assert_eq!(after_last(0, &[]), 1);
        // the block's end: the first free number instead
        assert_eq!(after_last(0, &[1, 98]), 2);
    }

    #[test]
    fn a_new_space_goes_after_the_fixed_ones_shown() {
        // 1 to 5 always shown, only 1 and 2 used: the new one is 6, not 3
        assert_eq!(after_shown(0, &[1, 2, 101], 5), 6);
        assert_eq!(after_shown(100, &[1, 101], 5), 106);
        // more in use than always shown: after the last of them
        assert_eq!(after_shown(0, &[1, 7], 5), 8);
        // (only the open ones shown)
        assert_eq!(after_shown(0, &[1, 2], 0), 3);
    }

    #[test]
    fn inserting_a_space_moves_the_ones_after_it_along() {
        let w = |a: &str, ws: i32| (a.to_string(), ws);
        let wins = vec![w("a", 1), w("b", 2), w("c", 3), w("d", 3), w("x", 1)];
        // x dropped between 1 and 2: 2's windows to 3, 3's to the new 4, x to 2
        assert_eq!(insert_moves(&[1, 2, 3], 1, 4, &wins, "x"), vec![w("b", 3), w("c", 4), w("d", 4), w("x", 2)]);
        // in front of its own space: the rest of that space moves along, x stays
        assert_eq!(insert_moves(&[1, 2, 3], 0, 4, &wins, "x"), vec![w("a", 2), w("b", 3), w("c", 4), w("d", 4), w("x", 1)]);
    }

    fn ws(id: i32, monitor: &str, windows: i64) -> Ws {
        Ws { id, monitor: monitor.into(), windows }
    }

    #[test]
    fn spaces_go_home_when_their_display_comes_back_and_asked() {
        // (as space_map.test.cjs: the QML planner's own cases)
        let bases: BTreeMap<String, i32> = [("eDP-1".to_string(), 0), ("DP-1".to_string(), 100)].into();
        let list = [ws(1, "eDP-1", 1), ws(101, "eDP-1", 2), ws(102, "eDP-1", 1), ws(3, "DP-1", 0)];
        let active: BTreeMap<String, i32> = [("eDP-1".to_string(), 1), ("DP-1".to_string(), 3)].into();
        let known = [1, 101, 102];
        let p = |returns| plan(&Plan { bases: &bases, workspaces: &list, active: &active, known: &known, migrated: true, returns });
        // off: only the empty space Hyprland gave the display is renumbered
        assert_eq!(p(false), vec![Op::Renumber { from: 3, to: 103 }]);
        // on: its own spaces go back to it too
        assert_eq!(p(true), vec![Op::Move { id: 101, monitor: "DP-1".into() }, Op::Move { id: 102, monitor: "DP-1".into() }, Op::Renumber { from: 3, to: 103 }]);
    }

    #[test]
    fn spaces_of_a_display_that_is_away_arent_moved_here() {
        // (they join the list of the display they're on: dynspace's adopt)
        let bases: BTreeMap<String, i32> = [("eDP-1".to_string(), 0)].into();
        let list = [ws(1, "eDP-1", 1), ws(101, "eDP-1", 2), ws(201, "eDP-1", 1)];
        let active: BTreeMap<String, i32> = [("eDP-1".to_string(), 1)].into();
        assert!(plan(&Plan { bases: &bases, workspaces: &list, active: &active, known: &[1, 101, 201], migrated: true, returns: true }).is_empty());
        // (one display back, the other still away: only the first's go)
        let bases: BTreeMap<String, i32> = [("eDP-1".to_string(), 0), ("DP-1".to_string(), 100)].into();
        let ops = plan(&Plan { bases: &bases, workspaces: &list, active: &active, known: &[1, 101, 201], migrated: true, returns: true });
        assert_eq!(ops, vec![Op::Move { id: 101, monitor: "DP-1".into() }]);
        // (a space already home never moves)
        let home = [ws(101, "DP-1", 2)];
        assert!(plan(&Plan { bases: &bases, workspaces: &home, active: &active, known: &[101], migrated: true, returns: true }).is_empty());
    }

    #[test]
    fn spaces_return_only_on_the_look_a_display_arrived() {
        let lap = vec!["desc:Panel".to_string()];
        let dock = vec!["desc:Dell A".to_string(), "desc:Panel".to_string()];
        assert!(returns_now(true, true, &lap, &dock));
        // the setting off, the first look after a start, or nothing new: no
        assert!(!returns_now(false, true, &lap, &dock));
        assert!(!returns_now(true, false, &[], &dock));
        assert!(!returns_now(true, true, &dock, &dock));
        // (undocking brings nothing home)
        assert!(!returns_now(true, true, &dock, &lap));
    }

    #[test]
    fn only_the_display_that_arrived_gets_its_spaces_back() {
        // DP-1 was there; DP-2 just came: 101 (DP-1's, moved by hand to the
        // laptop) stays, 201 goes home to DP-2
        let keys: BTreeMap<String, String> = [("eDP-1", "desc:Panel"), ("DP-1", "desc:A"), ("DP-2", "desc:B")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let before = vec!["desc:A".to_string(), "desc:Panel".to_string()];
        let came = arrived(&before, &keys);
        assert_eq!(came, vec!["DP-2".to_string()]);
        let ops = vec![Op::Move { id: 101, monitor: "DP-1".into() }, Op::Move { id: 201, monitor: "DP-2".into() }, Op::Renumber { from: 3, to: 202 }];
        assert_eq!(only_to(ops, &came), vec![Op::Move { id: 201, monitor: "DP-2".into() }, Op::Renumber { from: 3, to: 202 }]);
    }

    #[test]
    fn the_set_of_displays_is_sorted_and_tells_twins_apart() {
        let a = vec![mon("DP-2", "Dell A", 2560), mon("eDP-1", "Panel", 0)];
        let b = vec![mon("eDP-1", "Panel", 0), mon("DP-1", "Dell A", 1920)];
        // (the same displays on other connectors, in another order: the same set)
        assert_eq!(set_of(&a), vec!["desc:Dell A".to_string(), "desc:Panel".to_string()]);
        assert_eq!(set_of(&a), set_of(&b));
        let twins = vec![mon("DP-1", "Dell A", 0), mon("DP-2", "Dell A", 2560)];
        assert_eq!(set_of(&twins), vec!["desc:Dell A".to_string(), "name:DP-2".to_string()]);
    }
}
