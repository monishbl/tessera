//! StageManager.qml: each space shows one stage (a group of windows) at a
//! time; the others wait as thumbnails in the strip. A new app opens in a new
//! stage, more windows of the same app join it. Hidden stages park their
//! windows on the special workspace "stage"; focusing a parked window brings
//! its stage forward. The waiting stages go to the stagemanager surface
//! (RustWindows.qml's sendStages), its clicks come back as wm stage.show /
//! stage.merge.
//!
//! (9 Dec) The groups outlast a restart of the shell: kept in state.json's
//! `stageGroups` with Hyprland's instance (window addresses mean nothing
//! to another one) and taken up again when the shell starts, the windows
//! that are gone left out and the ones it doesn't know grouped by app as
//! before. Turning Stages on afresh groups by app; turning it off forgets them.

use super::hx;
use super::Io;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tessera_core::host::Host;
use tessera_core::services::clients::{Client, Windows};

const PARK: &str = "special:stage";
/// state.json's key for the groups
const SAVED: &str = "stageGroups";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct St {
    id: i32,
    /// addresses without "0x", as Hyprland's events send them
    wins: Vec<String>,
}

pub enum To {
    Space(i32),
    Park,
}

/// What's kept for the next start
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// HYPRLAND_INSTANCE_SIGNATURE: another Hyprland, other windows
    hypr: String,
    stages: BTreeMap<i32, Vec<St>>,
    active: BTreeMap<i32, i32>,
    next_id: i32,
}

/// A window as group() needs it
#[derive(Clone, Debug, Default, PartialEq)]
struct W {
    /// address without "0x"
    key: String,
    ws: i32,
    parked: bool,
    class: String,
}

/// Each space's stages and the one shown, from the windows there are now:
/// the saved groups first (what's gone left out, and a window moved to
/// another space since: it's grouped again), then the rest by app (a parked
/// one onto the focused space, as before). Shown: the stage of the window
/// in front, else the one saved as shown, else the first with a window on
/// the space, else the first. Stage ids continue from `next_id`.
fn group(saved: Option<&Saved>, wins: &[W], active: &str, focused_ws: i32, next_id: &mut i32) -> (BTreeMap<i32, Vec<St>>, BTreeMap<i32, i32>) {
    let mut next: BTreeMap<i32, Vec<St>> = BTreeMap::new();
    let mut claimed: Vec<String> = Vec::new();
    let win = |k: &str| wins.iter().find(|w| w.key == k);
    if let Some(sv) = saved {
        *next_id = (*next_id).max(sv.next_id);
        for (ws, list) in &sv.stages {
            for st in list {
                let keep: Vec<String> = st.wins.iter().filter(|k| !claimed.contains(k) && win(k).is_some_and(|w| w.parked || w.ws == *ws)).cloned().collect();
                if keep.is_empty() {
                    continue;
                }
                claimed.extend(keep.iter().cloned());
                next.entry(*ws).or_default().push(St { id: st.id, wins: keep });
                *next_id = (*next_id).max(st.id + 1);
            }
        }
    }
    for t in wins.iter().filter(|w| !claimed.contains(&w.key)) {
        let wid = if t.parked { focused_ws } else { t.ws };
        if wid <= 0 { // (0: no number, a special workspace on Hyprland 0.57)
            continue;
        }
        let list = next.entry(wid).or_default();
        let idx = list.iter().position(|s| s.wins.first().is_some_and(|a| win(a).is_some_and(|w| w.class == t.class)));
        let idx = idx.unwrap_or_else(|| {
            list.push(St { id: *next_id, wins: vec![] });
            *next_id += 1;
            list.len() - 1
        });
        list[idx].wins.push(t.key.clone());
    }
    let mut act: BTreeMap<i32, i32> = BTreeMap::new();
    for (ws, list) in next.iter_mut() {
        let shows = |s: &St| s.wins.iter().any(|k| win(k).is_some_and(|w| !w.parked && w.ws == *ws));
        let front = list.iter().find(|s| s.wins.iter().any(|k| k == active) && win(active).is_some_and(|w| !w.parked)).map(|s| s.id);
        let kept = saved.and_then(|sv| sv.active.get(ws)).copied().filter(|id| list.iter().any(|s| s.id == *id));
        let a = front.or(kept).or_else(|| list.iter().find(|s| shows(s)).map(|s| s.id)).unwrap_or(list[0].id);
        // the shown stage first (a stable sort, as the QML's)
        list.sort_by_key(|s| if s.id == a { 0 } else { 1 });
        act.insert(*ws, a);
    }
    (next, act)
}

/// Spaces took other numbers, (from, to) in order: their stages, and the one
/// shown, go along (a number left behind by a gone space may still have an
/// empty list; stages really there are kept)
fn renumber(stages: &mut BTreeMap<i32, Vec<St>>, active: &mut BTreeMap<i32, Option<i32>>, pairs: &[(i32, i32)]) {
    for (from, to) in pairs.iter().filter(|(f, t)| f != t) {
        let shown = active.remove(from).flatten();
        let mut list = stages.remove(from).unwrap_or_default();
        if list.is_empty() {
            continue;
        }
        list.extend(stages.remove(to).unwrap_or_default());
        stages.insert(*to, list);
        if shown.is_some() {
            active.insert(*to, shown);
        }
    }
}

/// Where the shown stage is gone, the space's next one is shown instead:
/// (space, stage), for its windows to come back
fn replace_gone(stages: &BTreeMap<i32, Vec<St>>, active: &mut BTreeMap<i32, Option<i32>>) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    for (ws, cur) in active.iter_mut() {
        let list = stages.get(ws).map(Vec::as_slice).unwrap_or_default();
        if !list.iter().any(|s| Some(s.id) == *cur) {
            *cur = list.first().map(|s| s.id);
            out.extend(cur.map(|id| (*ws, id)));
        }
    }
    out
}

#[derive(Default)]
pub struct Stage {
    enabled: bool,
    stages: BTreeMap<i32, Vec<St>>,
    active: BTreeMap<i32, Option<i32>>,
    next_id: i32,
    /// our own moves shift focus around; ignore focus events until they settle
    quiet_until: Option<Instant>,
    pending_open: String,
    sent: String,
    /// looks at the windows' classes before starting (a window whose class
    /// stays empty must not keep Stage Manager from starting for ever)
    start_tries: u32,
    /// grouped (start ran): only then are events followed and the groups kept
    started: bool,
    /// the next start takes up the saved groups (the shell started, not
    /// Stages turned on)
    take_saved: bool,
    /// what was last kept in state.json
    saved_sent: String,
}

/// Of a stage's windows, those it may move: a minimized one (or one put aside
/// by Show Desktop, or on a scratchpad) stays where it is and comes back when
/// you ask for it, not when its stage shows (24 Dec)
fn movable(w: Option<&Windows>, wins: &[String]) -> Vec<String> {
    let stays = |k: &str| w.is_some_and(|w| w.clients.iter().any(|c| hx::key(&c.address) == k && c.workspace.name.starts_with("special:") && !c.parked()));
    wins.iter().filter(|k| !stays(k)).cloned().collect()
}

fn class_of<'a>(w: &'a Windows, addr: &str) -> &'a str {
    let k = hx::key(addr);
    w.clients.iter().find(|c| hx::key(&c.address) == k).map(|c| c.class.as_str()).unwrap_or("")
}

impl Stage {
    pub fn new() -> Self {
        Self { next_id: 1, ..Default::default() }
    }

    fn quiet(&self) -> bool {
        self.quiet_until.is_some_and(|q| Instant::now() < q)
    }

    fn move_win(&mut self, addr: &str, to: To) {
        self.quiet_until = Some(Instant::now() + Duration::from_millis(500));
        let ws = match to {
            To::Space(i) => i.to_string(),
            To::Park => hx::q(PARK),
        };
        hx::window_action(&format!("0x{}", hx::key(addr)), "move", &[("workspace", ws), ("follow", "false".into())]);
    }

    /// Stages for a space, other than the one shown: what the strip lists
    fn waiting(&self, ws: i32) -> Vec<&St> {
        let act = self.active.get(&ws).copied().flatten();
        self.stages.get(&ws).map(|l| l.iter().filter(|s| Some(s.id) != act).collect()).unwrap_or_default()
    }

    /// {"<ws>": [{id, wins}]}
    fn waiting_json(&self) -> Value {
        let mut out = serde_json::Map::new();
        for ws in self.stages.keys() {
            out.insert(ws.to_string(), Value::Array(self.waiting(*ws).iter().map(|s| json!({"id": s.id, "wins": s.wins})).collect()));
        }
        Value::Object(out)
    }

    pub fn publish(&mut self, h: &mut Host) {
        let w = self.waiting_json();
        let s = w.to_string();
        if s != self.sent {
            self.sent = s;
            h.tell("stagemanager", json!({"stage": {"waiting": w}}));
        }
        self.keep();
    }

    /// The groups into state.json, when they changed (once grouped: before
    /// that, what's there is the last run's, still to be taken up)
    fn keep(&mut self) {
        if !self.started {
            return;
        }
        let v = if self.stages.is_empty() {
            Value::Null
        } else {
            let sv = Saved {
                hypr: std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default(),
                stages: self.stages.clone(),
                active: self.active.iter().filter_map(|(k, v)| v.map(|v| (*k, v))).collect(),
                next_id: self.next_id,
            };
            serde_json::to_value(&sv).unwrap_or(Value::Null)
        };
        let s = v.to_string();
        if s != self.saved_sent {
            self.saved_sent = s;
            hx::state_set(SAVED, v);
        }
    }
    pub fn resend(&mut self, h: &mut Host) {
        self.sent.clear();
        self.publish(h);
    }

    /// Show stage `id` on space `ws`; park the current one
    pub fn show(&mut self, h: &mut Host, ws: i32, id: i32, focus: Option<&str>) {
        let list = self.stages.get(&ws).cloned().unwrap_or_default();
        let Some(target) = list.iter().find(|s| s.id == id).cloned() else { return };
        let act = self.active.get(&ws).copied().flatten();
        let win = h.st.shell.get::<Windows>();
        if let Some(cur) = list.iter().find(|s| Some(s.id) == act) {
            if cur.id != id {
                for a in movable(win, &cur.wins) {
                    self.move_win(&a, To::Park);
                }
            }
        }
        let mut coming = movable(win, &target.wins);
        if coming.is_empty() {
            // (nothing but minimized windows: the last one, or picking the
            // stage would show an empty space)
            coming.extend(target.wins.last().cloned());
        }
        for a in &coming {
            self.move_win(a, To::Space(ws));
        }
        self.active.insert(ws, Some(id));
        let mut reordered = vec![target.clone()];
        reordered.extend(list.into_iter().filter(|s| s.id != id));
        self.stages.insert(ws, reordered);
        if let Some(f) = focus.map(String::from).or_else(|| coming.last().cloned()) {
            hx::focus_window(&f);
        }
        self.publish(h);
    }

    /// The stage a window waits in comes forward, with that window in front;
    /// false when it isn't waiting in one (focused as any other then)
    pub fn bring(&mut self, h: &mut Host, address: &str) -> bool {
        let k = hx::key(address);
        if !self.started || !h.st.shell.get::<Windows>().is_some_and(|w| w.clients.iter().any(|c| hx::key(&c.address) == k && c.parked())) {
            return false;
        }
        let Some((ws, id)) = self.stage_of(&k) else { return false };
        self.show(h, ws, id, Some(&k));
        true
    }

    /// (space, stage) a window belongs to
    fn stage_of(&self, addr: &str) -> Option<(i32, i32)> {
        self.stages.iter().find_map(|(ws, l)| l.iter().find(|s| s.wins.iter().any(|a| a == addr)).map(|s| (*ws, s.id)))
    }

    /// Bring another stage's windows into the one shown (Shift+click in the strip)
    pub fn merge(&mut self, h: &mut Host, ws: i32, id: i32) {
        let list = self.stages.get(&ws).cloned().unwrap_or_default();
        let act = self.active.get(&ws).copied().flatten();
        let (Some(from), Some(into)) = (list.iter().find(|s| s.id == id).cloned(), list.iter().find(|s| Some(s.id) == act).cloned()) else {
            return self.show(h, ws, id, None);
        };
        for a in movable(h.st.shell.get::<Windows>(), &from.wins) {
            self.move_win(&a, To::Space(ws));
        }
        let mut next = list;
        if let Some(i) = next.iter_mut().find(|s| s.id == into.id) {
            i.wins.extend(from.wins.clone());
        }
        next.retain(|s| s.id != from.id);
        self.stages.insert(ws, next);
        self.publish(h);
    }

    /// Bring stages in line with the windows that exist now
    pub fn reconcile(&mut self, h: &mut Host, opened: &str) {
        // (before start has grouped, start does it all)
        if !self.enabled || !self.started {
            return;
        }
        let Some(win) = h.st.shell.get::<Windows>().cloned() else { return };
        let tops: &Vec<Client> = &win.clients;
        let alive: std::collections::HashSet<String> = tops.iter().map(|t| hx::key(&t.address)).collect();
        let mut next: BTreeMap<i32, Vec<St>> = BTreeMap::new();
        for (ws, list) in &self.stages {
            let l: Vec<St> = list.iter().map(|s| St { id: s.id, wins: s.wins.iter().filter(|a| alive.contains(*a)).cloned().collect() }).filter(|s| !s.wins.is_empty()).collect();
            next.insert(*ws, l);
        }
        let mut known: BTreeMap<String, i32> = BTreeMap::new();
        for (ws, list) in &next {
            for s in list {
                for a in &s.wins {
                    known.insert(a.clone(), *ws);
                }
            }
        }
        let mut act = self.active.clone();
        let mut switch_to: Option<(i32, i32)> = None; // (space, the stage it replaced)
        let opened = hx::key(opened);

        for t in tops {
            let k = hx::key(&t.address);
            let (wid, wname) = (t.workspace.id, t.workspace.name.as_str());
            let parked = wname == PARK;
            // (by name too: Hyprland 0.57 gives them no number, read as 0)
            if (wid < 0 || wname.starts_with("special:")) && !parked {
                continue; // other special workspaces (minimized, scratchpads)
            }
            let home = known.get(&k).copied();
            if parked {
                if home.is_none() {
                    // Parked before a shell restart: give it a stage on the focused space
                    let fw = win.focused_monitor().map(|m| m.active.id).filter(|i| *i != 0).unwrap_or(1);
                    let id = self.next_id;
                    self.next_id += 1;
                    next.entry(fw).or_default().push(St { id, wins: vec![k] });
                }
                continue;
            }
            if home == Some(wid) {
                continue;
            }
            if let Some(hm) = home {
                // Moved to another space by hand: leave its old stage
                if let Some(l) = next.get_mut(&hm) {
                    for s in l.iter_mut() {
                        s.wins.retain(|a| *a != k);
                    }
                    l.retain(|s| !s.wins.is_empty());
                }
            }
            let cur_id = act.get(&wid).copied().flatten();
            let list = next.entry(wid).or_default();
            let cur_idx = list.iter().position(|s| Some(s.id) == cur_id);
            let same_app = cur_idx.is_some_and(|i| list[i].wins.iter().any(|a| class_of(&win, a) == t.class));
            if let Some(i) = cur_idx.filter(|_| same_app || k != opened) {
                list[i].wins.push(k.clone());
            } else {
                let id = self.next_id;
                self.next_id += 1;
                list.insert(0, St { id, wins: vec![k.clone()] });
                if let Some(c) = cur_id.filter(|_| cur_idx.is_some() && k == opened) {
                    switch_to = Some((wid, c));
                }
                act.insert(wid, Some(id));
            }
            known.insert(k, wid);
        }
        let forward = replace_gone(&next, &mut act);
        // A new app took over the space: park the stage it replaced
        let to_park: Vec<String> = switch_to.and_then(|(ws, id)| next.get(&ws).and_then(|l| l.iter().find(|s| s.id == id)).map(|s| s.wins.clone())).unwrap_or_default();
        self.stages = next;
        self.active = act;
        for a in movable(Some(&win), &to_park) {
            self.move_win(&a, To::Park);
        }
        // The shown stage's last window closed: the next one's windows come
        // back (they stayed parked, the space empty and the strip without
        // them, 24 Dec); focused only when it's the space you're on
        let here = win.focused_monitor().map(|m| m.active.id);
        for (ws, id) in forward {
            let wins = self.stages.get(&ws).and_then(|l| l.iter().find(|s| s.id == id)).map(|s| s.wins.clone()).unwrap_or_default();
            let parked: Vec<String> = wins.into_iter().filter(|a| tops.iter().any(|t| t.workspace.name == PARK && hx::key(&t.address) == *a)).collect();
            for a in &parked {
                self.move_win(a, To::Space(ws));
            }
            if let Some(a) = parked.last().filter(|_| here == Some(ws)) {
                hx::focus_window(a);
            }
        }
        self.publish(h);
    }

    /// Spaces took other numbers (dynamic spaces closing up, a space moved)
    pub fn renumbered(&mut self, h: &mut Host, io: &mut Io, pairs: &[(i32, i32)]) {
        if !self.enabled || !self.started {
            return;
        }
        renumber(&mut self.stages, &mut self.active, pairs);
        self.publish(h);
        // (a look already due waits for the windows' list with the new numbers)
        io.arm("stage.refresh", 150);
    }

    /// Turning it on groups each space's windows by app and keeps the focused
    /// one; when the shell starts, the groups saved by the last run first
    pub fn start(&mut self, h: &mut Host) {
        self.stages.clear();
        self.active.clear();
        let Some(win) = h.st.shell.get::<Windows>().cloned() else { return };
        let saved: Option<Saved> = if std::mem::take(&mut self.take_saved) {
            let hypr = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
            serde_json::from_value::<Saved>(hx::state_get(SAVED)).ok().filter(|s| !s.hypr.is_empty() && s.hypr == hypr)
        } else {
            None
        };
        let focused_ws = win.focused_monitor().map(|m| m.active.id).filter(|i| *i != 0).unwrap_or(1);
        let wins: Vec<W> = win.clients.iter().map(|t| W { key: hx::key(&t.address), ws: t.workspace.id, parked: t.workspace.name == PARK, class: t.class.clone() }).collect();
        let (next, act) = group(saved.as_ref(), &wins, &hx::key(&win.active), focused_ws, &mut self.next_id);
        for (ws, stages) in &next {
            let a = act[ws];
            for s in stages {
                for addr in &s.wins {
                    let parked = wins.iter().find(|w| w.key == *addr).is_some_and(|w| w.parked);
                    if s.id != a && !parked {
                        self.move_win(addr, To::Park);
                    } else if s.id == a && parked {
                        self.move_win(addr, To::Space(*ws));
                    }
                }
            }
        }
        self.stages = next;
        self.active = act.into_iter().map(|(k, v)| (k, Some(v))).collect();
        self.started = true;
        self.publish(h);
    }

    /// Turning it off brings every parked window back to its space
    pub fn stop(&mut self, h: &mut Host) {
        // (forgotten: turned on again, it groups by app afresh)
        self.started = true;
        let stages = std::mem::take(&mut self.stages);
        let active = std::mem::take(&mut self.active);
        let win = h.st.shell.get::<Windows>().cloned();
        for (ws, list) in &stages {
            for s in list {
                if Some(s.id) != active.get(ws).copied().flatten() {
                    for a in movable(win.as_ref(), &s.wins) {
                        self.move_win(&a, To::Space(*ws));
                    }
                }
            }
        }
        if let Some(win) = win {
            let ws = win.focused_monitor().map(|m| m.active.id).filter(|i| *i != 0).unwrap_or(1);
            for t in &win.clients {
                let k = hx::key(&t.address);
                if t.workspace.name == PARK && !stages.values().any(|l| l.iter().any(|s| s.wins.contains(&k))) {
                    self.move_win(&k, To::Space(ws));
                }
            }
        }
        self.publish(h);
        self.started = false;
    }

    /// movewindowv2's window, when it came onto the space where its stage
    /// waits: (space, stage, window)
    fn waits_on(&self, data: &str) -> Option<(i32, i32, String)> {
        let mut f = data.split(',');
        let addr = hx::key(f.next()?);
        let to: i32 = f.next()?.trim().parse().ok()?;
        let (ws, id) = self.stage_of(&addr)?;
        (self.started && ws == to && self.active.get(&ws).copied().flatten() != Some(id)).then_some((ws, id, addr))
    }

    // ── wiring ───────────────────────────────────────────────────────────────
    pub fn begin(&mut self, h: &mut Host, io: &mut Io) {
        self.enabled = h.cfg()["stageManager"]["enabled"].as_bool().unwrap_or(false);
        self.take_saved = true;
        if self.enabled {
            io.arm("stage.start", 600);
        }
    }
    pub fn config_changed(&mut self, h: &mut Host, io: &mut Io) {
        let on = h.cfg()["stageManager"]["enabled"].as_bool().unwrap_or(false);
        if on == self.enabled {
            return;
        }
        self.enabled = on;
        if on {
            // (take_saved stays: the config may have come after begin; once
            // Stages was turned off, stop() has forgotten the groups anyway)
            io.arm("stage.start", 600);
        } else {
            self.stop(h);
        }
    }
    /// Window info (workspaces, classes) arrives a moment after the shell starts
    pub fn tick_start(&mut self, h: &mut Host, io: &mut Io) {
        if !self.enabled {
            return;
        }
        // (no windows yet may be the list not read yet: grouping nothing
        // would forget the saved groups, so that waits the ~2 s too)
        let ready = h.st.shell.get::<Windows>().is_some_and(|w| !w.clients.is_empty() && w.clients.iter().all(|c| !c.class.is_empty()));
        self.start_tries += 1;
        // (after ~2 s with what is known: an empty class is an app of its own)
        if ready || (self.start_tries >= 4 && h.st.shell.get::<Windows>().is_some()) {
            self.start_tries = 0;
            self.start(h);
        } else {
            io.arm("stage.start", 600);
        }
    }
    pub fn tick_refresh(&mut self, h: &mut Host) {
        let opened = std::mem::take(&mut self.pending_open);
        self.reconcile(h, &opened);
    }
    pub fn event(&mut self, h: &mut Host, io: &mut Io, name: &str, data: &str) {
        if !self.enabled {
            return;
        }
        match name {
            "openwindow" => {
                self.pending_open = data.split(',').next().unwrap_or("").to_string();
                io.arm("stage.refresh", 150);
            }
            "closewindow" => io.arm("stage.refresh", 150),
            // A minimized window of a waiting stage was brought back onto its
            // space: its stage comes forward with it ("address,space,name")
            "movewindowv2" if !self.quiet() && self.waits_on(data).is_some() => {
                if let Some((ws, id, addr)) = self.waits_on(data) {
                    self.show(h, ws, id, Some(&addr));
                }
            }
            "movewindow" | "movewindowv2" if !self.quiet() => io.arm("stage.refresh", 150),
            "activewindowv2" if !self.quiet() => {
                // Focused a parked window: bring its stage forward
                let addr = hx::key(data);
                let parked = h.st.shell.get::<Windows>().is_some_and(|w| w.clients.iter().any(|c| hx::key(&c.address) == addr && c.workspace.name == PARK));
                if parked {
                    if let Some((ws, id)) = self.stage_of(&addr) {
                        self.show(h, ws, id, Some(&addr));
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(key: &str, ws: i32, parked: bool, class: &str) -> W {
        W { key: key.into(), ws: if parked { -99 } else { ws }, parked, class: class.into() }
    }
    fn st(id: i32, wins: &[&str]) -> St {
        St { id, wins: wins.iter().map(|x| x.to_string()).collect() }
    }

    #[test]
    fn first_start_groups_each_space_by_app_with_the_front_one_shown() {
        let wins = vec![w("a", 1, false, "foot"), w("b", 1, false, "code"), w("c", 1, false, "foot"), w("d", 2, false, "gimp")];
        let mut id = 1;
        let (g, act) = group(None, &wins, "b", 1, &mut id);
        // code's stage (the window in front) first and shown; foot's windows together
        assert_eq!(g[&1], vec![st(2, &["b"]), st(1, &["a", "c"])]);
        assert_eq!(act[&1], 2);
        assert_eq!((g[&2].clone(), act[&2]), (vec![st(3, &["d"])], 3));
        assert_eq!(id, 4);
        // a parked window (from before) joins the focused space's
        let wins = vec![w("a", 1, false, "foot"), w("p", 0, true, "gimp")];
        let (g, act) = group(None, &wins, "a", 1, &mut 1);
        assert_eq!(g[&1], vec![st(1, &["a"]), st(2, &["p"])]);
        assert_eq!(act[&1], 1);
    }

    #[test]
    fn a_minimized_window_stays_minimized_when_its_stage_shows_or_parks() {
        use tessera_core::services::clients::WsRef;
        let c = |a: &str, id: i32, ws: &str| Client { address: format!("0x{a}"), workspace: WsRef { id, name: ws.into() }, ..Default::default() };
        let w = Windows { clients: vec![c("a", 1, "1"), c("m", 0, "special:minimized"), c("p", 0, "special:stage"), c("d", -96, "special:tessera-desktop")], ..Default::default() };
        let wins: Vec<String> = ["a", "m", "p", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(movable(Some(&w), &wins), ["a", "p"]);
        // the list not read yet: as they were
        assert_eq!(movable(None, &wins).len(), 4);
    }

    #[test]
    fn a_window_brought_back_calls_its_waiting_stage() {
        let s = Stage { started: true, stages: [(1, vec![st(2, &["a"]), st(3, &["b", "m"])])].into(), active: [(1, Some(2))].into(), ..Default::default() };
        assert_eq!(s.waits_on("m,1,1"), Some((1, 3, "m".to_string())));
        // the shown stage's own, one minimized, or one sent to another space
        assert_eq!(s.waits_on("a,1,1"), None);
        assert_eq!(s.waits_on("m,-98,special:minimized"), None);
        assert_eq!(s.waits_on("m,2,2"), None);
        assert_eq!(s.waits_on("x,1,1"), None);
    }

    #[test]
    fn stages_go_along_when_their_space_is_renumbered() {
        // space 3 emptied (its list too): 4 and 5 close up
        let mut stages: BTreeMap<i32, Vec<St>> = [(3, vec![]), (4, vec![st(1, &["a"]), st(2, &["b"])]), (5, vec![st(3, &["c"])])].into();
        let mut active: BTreeMap<i32, Option<i32>> = [(3, None), (4, Some(1)), (5, Some(3))].into();
        renumber(&mut stages, &mut active, &[(4, 3), (5, 4)]);
        assert_eq!(stages, BTreeMap::from([(3, vec![st(1, &["a"]), st(2, &["b"])]), (4, vec![st(3, &["c"])])]));
        assert_eq!(active, BTreeMap::from([(3, Some(1)), (4, Some(3))]));
        // two swapped, through a number no space has
        renumber(&mut stages, &mut active, &[(4, -1000), (3, -1001), (-1000, 3), (-1001, 4)]);
        assert_eq!((stages[&3][0].id, stages[&4][0].id), (3, 1));
        assert_eq!((active[&3], active[&4]), (Some(3), Some(1)));
    }

    #[test]
    fn the_next_stage_shows_when_the_shown_one_is_gone() {
        let stages: BTreeMap<i32, Vec<St>> = [(1, vec![st(2, &["b"]), st(3, &["c"])]), (2, vec![st(4, &["d"])]), (3, vec![])].into();
        let mut active: BTreeMap<i32, Option<i32>> = [(1, Some(1)), (2, Some(4)), (3, Some(9))].into();
        assert_eq!(replace_gone(&stages, &mut active), vec![(1, 2)]);
        assert_eq!(active, BTreeMap::from([(1, Some(2)), (2, Some(4)), (3, None)]));
    }

    #[test]
    fn saved_groups_come_back_without_the_windows_that_are_gone() {
        // before the restart: on space 1, stage 5 (a, b: two apps, merged)
        // shown, stage 7 (c) parked; on space 2 stage 9 (x, gone since)
        let saved = Saved {
            hypr: "h".into(),
            stages: [(1, vec![st(5, &["a", "b"]), st(7, &["c"])]), (2, vec![st(9, &["x"])])].into(),
            active: [(1, 5), (2, 9)].into(),
            next_id: 10,
        };
        let wins = vec![w("a", 1, false, "foot"), w("b", 1, false, "code"), w("c", 0, true, "gimp"), w("n", 1, false, "zed")];
        let mut id = 1;
        let (g, act) = group(Some(&saved), &wins, "zz", 1, &mut id);
        // the merged stage stays one; the parked one waits; the new window gets its own
        assert_eq!(g[&1], vec![st(5, &["a", "b"]), st(7, &["c"]), st(10, &["n"])]);
        assert_eq!(act[&1], 5);
        // space 2's only window is gone: no stage for it
        assert!(!g.contains_key(&2));
        // ids go on from the saved ones
        assert_eq!(id, 11);
    }

    #[test]
    fn a_window_moved_away_meanwhile_is_grouped_where_it_is() {
        let saved = Saved { hypr: "h".into(), stages: [(1, vec![st(5, &["a"]), st(6, &["b"])])].into(), active: [(1, 6)].into(), next_id: 7 };
        // b was shown; it's on space 3 now, and a is on space 1 (not parked)
        let wins = vec![w("a", 1, false, "foot"), w("b", 3, false, "code")];
        let (g, act) = group(Some(&saved), &wins, "", 1, &mut 1);
        assert_eq!(g[&1], vec![st(5, &["a"])]);
        // (the saved shown stage is gone: the one with a window on the space)
        assert_eq!(act[&1], 5);
        assert_eq!(g[&3], vec![st(7, &["b"])]);
        assert_eq!(act[&3], 7);
    }

    #[test]
    fn the_front_window_decides_what_shows_over_what_was_saved() {
        let saved = Saved { hypr: "h".into(), stages: [(1, vec![st(5, &["a"]), st(6, &["b"])])].into(), active: [(1, 5)].into(), next_id: 7 };
        let wins = vec![w("a", 0, true, "foot"), w("b", 1, false, "code")];
        let (g, act) = group(Some(&saved), &wins, "b", 1, &mut 1);
        assert_eq!(act[&1], 6);
        assert_eq!(g[&1][0].id, 6);
        // nothing in front: the saved one (its window parked) still shows
        let (_, act) = group(Some(&saved), &wins, "", 1, &mut 1);
        assert_eq!(act[&1], 5);
    }

    #[test]
    fn the_saved_groups_read_back_as_written() {
        let saved = Saved { hypr: "h".into(), stages: [(101, vec![st(5, &["a", "b"])])].into(), active: [(101, 5)].into(), next_id: 6 };
        let v = serde_json::to_value(&saved).unwrap();
        assert_eq!(serde_json::from_value::<Saved>(v).unwrap(), saved);
        // (what isn't one reads as nothing saved)
        assert!(serde_json::from_value::<Saved>(Value::Null).is_err());
    }
}
