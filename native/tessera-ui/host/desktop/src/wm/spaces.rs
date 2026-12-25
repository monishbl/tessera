//! Spaces.qml: spaces per display (blocks of 100 ids, SpaceMap.js), the moves
//! the Overview, Mission Control and the menu bar ask for (go, newSpace,
//! sendWindow, sendWindowToDisplay, moveSpaceTo, move), the blocks pushed to
//! Hyprland as workspace rules (spaces.lua) and the bookkeeping when a display
//! comes or goes. The views get {bases, labels, count} from here
//! (RustWindows.qml's sendSpaces) and the menu bar's state `spaces`.

use super::dynspace::{self as dynamic, Act};
use super::hx::{self, Fresh};
use super::spacemap::{self as map, Disp, Home, Mon, Op, Plan, Ws};
use super::{Io, Msg};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};
use tessera_core::host::Host;
use tessera_core::services::hypr::Snapshot;

/// How long a display must be gone before its spaces join another's list: one
/// that only blinks off (a mode change, a loose cable, waking up) changes no
/// number. A space key takes them in at once (dynspace::ready).
const ADOPT_MS: u64 = 2500;

#[derive(Default)]
pub struct Spaces {
    /// connected displays: connector -> base
    pub bases: BTreeMap<String, i32>,
    /// every display we know: base -> short name
    pub labels: BTreeMap<i32, String>,
    /// connected displays: connector -> identity key
    keys: BTreeMap<String, String>,
    show_on: Vec<String>,
    known: Vec<i32>,
    started: bool,
    chain: u8,
    pushed: bool,
    quiet_until: Option<Instant>,
    reading: bool,
    sent: String,
    /// menubar.spacesShown is "open" (told to the views): dynamic spaces,
    /// always 1..n with no gaps (dynspace.rs)
    open: bool,
    /// workspaces.numbering is "sequential": one sequence across the displays
    sequential: bool,
    /// the connected displays left to right (then top to bottom)
    pub order: Vec<String>,
    /// what was last said to the keybinds (TESSERA_SPACES_DYNAMIC)
    said_dynamic: Option<bool>,
    /// dynamic spaces: what's asked (keys, the Overview's drag, closing up),
    /// planned and done one at a time, each on a fresh look at Hyprland
    queue: VecDeque<Act>,
    busy: Option<Instant>,
    /// numbers spaces were given anew, (from, to), for all that is kept by
    /// space to follow (Wm::spaces_follow takes them)
    pub renamed: Vec<(i32, i32)>,
    /// names given to spaces and windows (names.rs), told with the rest
    pub names: BTreeMap<i32, String>,
    pub window_names: BTreeMap<String, String>,
    /// how large each is shown (1 medium, 2 large; small ones aren't here)
    pub name_sizes: BTreeMap<String, u8>,
    /// menubar.workspaceCount: how many always show with fixed numbers
    count: i32,
    /// every display we know, by identity (state.json's spaces.displays)
    displays: BTreeMap<String, Disp>,
    /// the connected ones, as last looked
    mons: Vec<Mon>,
    /// where the spaces taken in from a display that is gone came from
    /// (state.json's spaces.homes: the shell may start again meanwhile)
    homes: BTreeMap<i32, Home>,
    /// taking in is due (ADOPT_MS after the display went)
    adopt_due: bool,
    /// a display just left: the next look sees whether the keyboard stayed
    /// with a window nobody can see (stray_focus)
    display_left: bool,
    /// displays that arrived: (the space it showed when it left, the one
    /// Hyprland gave it), for its connect effect's hand-over
    came: BTreeMap<String, (i32, i32)>,
    /// Hyprland's keybinds.lua looked at (once a run: KEYS_CURRENT)
    keys_checked: bool,
    /// the displays connected at the first look (layouts.rs: a set restored
    /// for only once it changes from this)
    pub first_set: Vec<String>,
}

/// keybinds.lua as Hyprland last read it knows dynamic spaces: it defines
/// TESSERA_SPACE_FIXED (27 Nov) and its TESSERA_SPACE hands the keys here.
/// An update writes the new file, but Hyprland keeps the one it read until
/// its config is read again; the TESSERA_SPACE before 27 Nov took any op but
/// "focus" for a window move without following (`TESSERA_SPACE("new", 7)`
/// sent the window to space 7 and left you on the emptied one, which this
/// side then closed up: the window on a new space, you on a blank one).
/// The chunk fails (hyprctl eval says why) when the one Hyprland has is older.
pub const KEYS_CURRENT: &str = "assert(type(rawget(_G, \"TESSERA_SPACE_FIXED\")) == \"function\", \"Tessera: Hyprland has keybinds.lua from before dynamic spaces\")\n";

/// Lua that leaves the pointer and the focused display where they were
fn keep_wrap(lua: &str) -> String {
    format!("local c = hl.get_cursor_pos(); local m = hl.get_active_monitor()\n{lua}if m then hl.dispatch(hl.dsp.focus({{ monitor = m.name }})) end\nif c then hl.dispatch(hl.dsp.cursor.move({{ x = c.x, y = c.y }})) end\n")
}

/// What Hyprland has, for the planner: the connected displays (by `bases`),
/// every window, every regular space, what has focus
fn world_of(f: &Fresh, bases: &BTreeMap<String, i32>, sequential: bool, homes: Vec<(i32, i32, i32)>, fixed: Option<i32>) -> dynamic::World {
    let id_of = |w: &Value| w["id"].as_i64().map(|i| i as i32).filter(|i| *i > 0);
    let displays = f
        .monitors
        .iter()
        .filter_map(|m| {
            let name = m["name"].as_str()?;
            let base = *bases.get(name)?;
            Some(dynamic::Display { name: name.into(), base, x: m["x"].as_i64().unwrap_or(0) as i32, y: m["y"].as_i64().unwrap_or(0) as i32, active: m["activeWorkspace"]["id"].as_i64().unwrap_or(0) as i32 })
        })
        .collect();
    dynamic::World {
        displays,
        windows: f.clients.iter().map(|c| dynamic::Win { address: hx::addr(&c.address), ws: c.workspace.id, pinned: c.pinned }).collect(),
        workspaces: f.workspaces.iter().filter_map(id_of).collect(),
        on: f.workspaces.iter().filter_map(|w| Some((id_of(w)?, w["monitor"].as_str()?.to_string()))).collect(),
        homes,
        fixed,
        focused: f.focused_monitor().and_then(|m| m["name"].as_str()).unwrap_or("").into(),
        window: if f.active.is_empty() { String::new() } else { hx::addr(&f.active) },
        sequential,
    }
}

fn q(s: &str) -> String {
    hx::q(s)
}

/// The displays spaces are kept for (not disabled, not headless, not the
/// sandbox's own outside it), as the planner takes them
pub fn mons_of(f: &Fresh) -> Vec<Mon> {
    let sandbox = tessera_core::env::sandboxed();
    // (FALLBACK: what Hyprland shows everything on while no display is
    // connected; it was given a block of spaces of its own, 24 Dec)
    let ignored = |n: &str| n.is_empty() || n == "FALLBACK" || n.starts_with("HEADLESS") || (n.starts_with("TESSERA-") && !sandbox);
    f.monitors
        .iter()
        .filter(|m| m["disabled"] != true && !ignored(m["name"].as_str().unwrap_or("")))
        .map(|m| Mon {
            name: m["name"].as_str().unwrap_or("").into(),
            description: m["description"].as_str().unwrap_or("").into(),
            model: m["model"].as_str().unwrap_or("").into(),
            x: m["x"].as_i64().unwrap_or(0) as i32,
            y: m["y"].as_i64().unwrap_or(0) as i32,
            active: m["activeWorkspace"]["id"].as_i64().unwrap_or(0) as i32,
        })
        .collect()
}

/// Settings → Windows: Spaces return to their display (off: they stay in
/// the list they joined when it was unplugged)
/// The window to give the keyboard to when the focused one is on a space no
/// display shows: Hyprland leaves it there when the display it was on is
/// unplugged, and what's typed goes to a window you can't see (24 Dec).
/// Some(""): the space you're looking at has no window to take it.
fn stray_focus(f: &Fresh) -> Option<String> {
    let front = f.client(&f.active)?;
    let shown = |id: i32| f.monitors.iter().any(|m| m["activeWorkspace"]["id"] == id || (id != 0 && m["specialWorkspace"]["id"] == id));
    if front.pinned || shown(front.workspace.id) {
        return None;
    }
    // (a minimised window, or one on a scratchpad that's put away, stays there)
    let ws = f.focused_ws();
    let next = f.clients.iter().filter(|c| c.workspace.id == ws && c.mapped && !c.hidden).min_by_key(|c| if c.focus_history_id < 0 { i32::MAX } else { c.focus_history_id });
    match next {
        Some(c) => Some(c.address.clone()),
        None => (front.workspace.id > 0).then(String::new),
    }
}

pub fn spaces_return(cfg: &Value) -> bool {
    cfg["workspaces"]["spacesReturn"].as_bool().unwrap_or(true)
}

/// This Hyprland (another session's spaces have the same numbers)
fn session() -> String {
    std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default()
}

/// The homes kept in state.json by this session
fn homes_in(store: &Value, session: &str) -> BTreeMap<i32, Home> {
    let h = &store["homes"];
    if session.is_empty() || h["hypr"].as_str() != Some(session) {
        return BTreeMap::new();
    }
    serde_json::from_value(h["spaces"].clone()).unwrap_or_default()
}

/// The space each display showed (`shown`: identity -> id) after spaces took
/// other numbers: renumbered within a block, it goes along; taken into
/// another display's, the old number is what the display shows when it is back
fn shown_after(shown: &Value, pairs: &[(i32, i32)]) -> Value {
    let mut out = shown.clone();
    let Some(o) = out.as_object_mut() else { return out };
    for v in o.values_mut() {
        let Some(mut id) = v.as_i64().map(|i| i as i32) else { continue };
        for (from, to) in pairs {
            if id == *from && (*from < 0 || *to < 0 || map::base_of_id(*from) == map::base_of_id(*to)) {
                id = *to;
            }
        }
        *v = json!(id);
    }
    out
}

impl Spaces {
    pub fn base_of(&self, name: &str) -> i32 {
        self.bases.get(name).copied().unwrap_or(0)
    }
    /// The connected display a space belongs to ("" when it isn't connected)
    pub fn owner_name(&self, id: i32) -> String {
        let b = map::base_of_id(id);
        self.bases.iter().find(|(_, v)| **v == b).map(|(n, _)| n.clone()).unwrap_or_default()
    }
    /// Every regular space and the display it's on
    fn workspaces(h: &Host) -> Vec<(i32, String)> {
        let mut out: Vec<(i32, String)> = Vec::new();
        let Some(s) = h.st.shell.get::<Snapshot>() else { return out };
        for (m, id) in &s.active {
            if *id > 0 && !out.iter().any(|(i, _)| i == id) {
                out.push((*id, m.clone()));
            }
        }
        for w in &s.workspaces {
            if w.id > 0 && !out.iter().any(|(i, _)| *i == w.id) {
                out.push((w.id, w.monitor.clone()));
            }
        }
        out
    }
    fn exists(h: &Host, id: i32) -> bool {
        Self::workspaces(h).iter().any(|(i, _)| *i == id)
    }
    fn active_of(h: &Host, name: &str) -> i32 {
        h.st.shell.get::<Snapshot>().and_then(|s| s.active.get(name).copied()).unwrap_or(0)
    }
    fn next_free_on(&self, h: &Host, name: &str) -> i32 {
        let ids: Vec<i32> = Self::workspaces(h).iter().map(|w| w.0).collect();
        map::next_free(self.base_of(name), &ids)
    }

    // ── quiet: moves made from the Overview never take you anywhere ─────────
    fn hush(&mut self, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        self.quiet_until = Some(self.quiet_until.map_or(until, |q| q.max(until)));
    }
    pub fn quiet(&self) -> bool {
        self.quiet_until.is_some_and(|q| Instant::now() < q)
    }
    /// Lua that leaves the pointer and the focused display where they were
    fn keeping(&mut self, lua: &str) -> String {
        self.hush(1200);
        keep_wrap(lua)
    }

    // ── dynamic spaces (dynspace.rs) ─────────────────────────────────────────
    /// Whether spaces close up and number 1..n (menubar.spacesShown open)
    pub fn dynamic(&self) -> bool {
        self.open
    }
    /// The settings (menubar.spacesShown, workspaces.numbering); true when they changed
    pub fn read_cfg(&mut self, cfg: &Value) -> bool {
        let open = tessera_core::wm::spaces_open(cfg);
        let sequential = tessera_core::wm::spaces_sequential(cfg);
        self.count = tessera_core::wm::workspace_count(cfg);
        let changed = open != self.open || sequential != self.sequential;
        self.open = open;
        self.sequential = sequential;
        changed
    }
    /// The settings changed: the keybinds told, the gaps closed (switching
    /// the numbering renumbers nothing: the ids stay per display, only the
    /// numbers shown change)
    pub fn config_changed(&mut self, h: &Host, io: &mut Io) {
        if self.read_cfg(h.cfg()) {
            self.say_dynamic();
            if self.open {
                self.ask(io, Act::Tidy);
            }
        }
    }
    /// Tell keybinds.lua whether the space keys come here
    /// (TESSERA_SPACE hands them over as tessera:space-<op>-<n>)
    fn say_dynamic(&mut self) {
        if self.said_dynamic != Some(self.open) {
            self.said_dynamic = Some(self.open);
            hx::eval(format!("TESSERA_SPACES_DYNAMIC = {}\n", self.open));
            self.check_keys();
        }
    }
    /// With dynamic spaces, the keybinds.lua Hyprland has must be one that
    /// hands the keys here (KEYS_CURRENT); an older one is read again, once
    /// a run (the new file is on disk after an update; if it's still the old
    /// one, reading it again changes nothing and isn't tried twice). The
    /// reload's configreloaded says the blocks and TESSERA_SPACES_DYNAMIC again.
    fn check_keys(&mut self) {
        if !self.open || self.keys_checked {
            return;
        }
        self.keys_checked = true;
        tessera_core::services::hypr::IN_ORDER.run(|| {
            if !tessera_core::services::hypr::eval_logged(KEYS_CURRENT) {
                eprintln!("tessera-ui: spaces: Hyprland's keybinds.lua predates dynamic spaces; reading Hyprland's config again");
                let _ = std::process::Command::new("hyprctl").args(["reload", "config-only"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
            }
        });
    }
    /// The way out: the keybinds number spaces themselves again
    pub fn quit(&mut self) {
        if self.said_dynamic == Some(true) {
            tessera_core::services::hypr::eval_logged("TESSERA_SPACES_DYNAMIC = nil\n");
        }
    }
    /// A space key (Super+N …, the `spaces` ipc): op and "N", "next" or "prev"
    pub fn key(&mut self, io: &mut Io, op: &str, arg: &str) {
        if !self.open {
            // (fixed: the keybinds' own numbering, as before)
            let call = match arg {
                "next" => format!("TESSERA_SPACE_FIXED({}, nil, 1)", hx::q(op)),
                "prev" => format!("TESSERA_SPACE_FIXED({}, nil, -1)", hx::q(op)),
                n => match n.parse::<i32>() {
                    Ok(n) => format!("TESSERA_SPACE_FIXED({}, {n})", hx::q(op)),
                    Err(_) => return,
                },
            };
            hx::eval(format!("if TESSERA_SPACE_FIXED then {call} end\n"));
            return;
        }
        let Some(o) = dynamic::Op::parse(op) else { return };
        let act = match arg {
            "next" => Act::Step(o, 1),
            "prev" => Act::Step(o, -1),
            n => match n.parse::<i32>() {
                Ok(n) if n >= 1 => Act::At(o, n),
                _ => return,
            },
        };
        self.ask(io, act);
    }
    /// Spaces took other numbers: where they came from and what each display
    /// showed go along, then the rest (Wm::spaces_follow)
    fn took(&mut self, pairs: &[(i32, i32)]) {
        let here = self.keys.clone();
        self.took_with(pairs, &here);
    }
    /// (`here`: the displays connected as the spaces were renumbered: a key
    /// pressed right after an unplug comes before `apply` noticed it)
    fn took_with(&mut self, pairs: &[(i32, i32)], here: &BTreeMap<String, String>) {
        if pairs.is_empty() {
            return;
        }
        map::follow(&mut self.homes, pairs, &self.displays, here);
        self.renamed.extend_from_slice(pairs);
        let shown = hx::state_get("spaces")["shown"].clone();
        self.keep(Some(shown_after(&shown, pairs)));
    }
    /// The homes (and what the displays show) to state.json, when they changed
    fn keep(&self, shown: Option<Value>) {
        let store = hx::state_get("spaces");
        let mut next = if store.is_object() { store.clone() } else { json!({}) };
        if let Some(s) = shown.filter(Value::is_object) {
            next["shown"] = s;
        }
        if self.homes.is_empty() {
            if let Some(o) = next.as_object_mut() {
                o.remove("homes");
            }
        } else {
            next["homes"] = json!({"hypr": session(), "spaces": self.homes});
        }
        if next != store {
            hx::state_set("spaces", next);
        }
    }
    /// A display has been gone for ADOPT_MS: its spaces join the list
    pub fn tick_adopt(&mut self, io: &mut Io) {
        if std::mem::take(&mut self.adopt_due) {
            self.ask(io, Act::Adopt);
        }
    }
    /// Something changed: close up the gaps once things settle (a burst of
    /// events is one look)
    pub fn tick_tidy(&mut self, io: &mut Io) {
        if !self.open {
            return;
        }
        if self.quiet() {
            io.arm("spaces.tidy", 300);
            return;
        }
        self.ask(io, Act::Tidy);
    }
    pub fn ask(&mut self, io: &mut Io, act: Act) {
        if act == Act::Tidy && self.queue.contains(&Act::Tidy) {
            return;
        }
        self.queue.push_back(act);
        self.pump(io);
    }
    /// The next one asked: a fresh look, the plan, the steps in one chunk,
    /// all on Hyprland's own lane (after every dispatch queued before it);
    /// only then the one after (so two quick key presses never plan from
    /// the same, stale look)
    fn pump(&mut self, io: &mut Io) {
        // (an answer that never came back doesn't hold the queue for good)
        if self.busy.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) || self.bases.is_empty() {
            return;
        }
        self.busy = None;
        let Some(act) = self.queue.pop_front() else { return };
        self.busy = Some(Instant::now());
        let bases = self.bases.clone();
        let sequential = self.sequential;
        let homes: Vec<(i32, i32, i32)> = self.homes.iter().filter_map(|(id, h)| Some((*id, self.displays.get(&h.key)?.base, h.n))).collect();
        let fixed = (!self.open).then_some(self.count);
        // (the Overview's drag, a space going home: you stay where you were)
        let keep = matches!(&act, Act::Insert { follow: false, .. } | Act::Put { .. } | Act::Return { .. });
        if keep {
            self.hush(1200);
        }
        let post = io.post.clone();
        tessera_core::services::hypr::IN_ORDER.run(move || {
            let f = hx::fetch();
            let mut renamed = Vec::new();
            // (closed since: their numbers may be another space's next)
            let mut closed: Vec<i32> = Vec::new();
            let mut returned = None;
            let mut here: Vec<String> = Vec::new();
            if !f.monitors.is_empty() {
                let world = world_of(&f, &bases, sequential, homes, fixed);
                if !world.displays.is_empty() {
                    closed = world.homes.iter().map(|h| h.0).filter(|id| !world.is_space(*id)).collect();
                }
                here = world.displays.iter().map(|d| d.name.clone()).collect();
                let steps = dynamic::plan(&world, &act);
                renamed = dynamic::renumbered(&world, &act, &steps);
                if let Act::Return { display, .. } = &act {
                    returned = world.displays.iter().any(|d| d.name == *display).then(|| display.clone());
                }
                if !steps.is_empty() {
                    let lua = dynamic::lua(&steps, hx::q);
                    tessera_core::services::hypr::eval_logged(&if keep { keep_wrap(&lua) } else { lua });
                    tessera_core::services::hypr::refresh();
                }
            }
            post(Msg::Run(
                "spaces::Spaces::pump",
                Box::new(move |wm: &mut super::Wm, h: &mut Host, io: &mut Io| {
                    wm.spaces.busy = None;
                    if !closed.is_empty() {
                        wm.spaces.homes.retain(|id, _| !closed.contains(id));
                        wm.spaces.keep(None);
                    }
                    let mut keys = wm.spaces.keys.clone();
                    keys.retain(|n, _| here.contains(n));
                    wm.spaces.took_with(&renamed, &keys);
                    if let Some(key) = returned.and_then(|n| wm.spaces.keys.get(&n).cloned()) {
                        wm.spaces.homes.retain(|_, h| h.key != key);
                        wm.spaces.keep(None);
                        // (what they left behind closes up)
                        io.arm("spaces.tidy", 300);
                    }
                    wm.spaces_follow(h, io);
                    wm.spaces.pump(io);
                }),
            ));
        });
    }

    // ── actions ──────────────────────────────────────────────────────────────
    /// Go to a space (made on its own display if it doesn't exist yet)
    pub fn go(&mut self, h: &Host, id: i32) {
        let owner = self.owner_name(id);
        if !Self::exists(h, id) && !owner.is_empty() {
            hx::eval(format!("hl.dispatch(hl.dsp.focus({{ monitor = {} }}))\nhl.dispatch(hl.dsp.focus({{ workspace = {id} }}))\n", q(&owner)));
        } else {
            hx::dispatch(format!("hl.dsp.focus({{ workspace = {id} }})"));
        }
    }
    /// A new empty space on a display (after its last), and go there
    pub fn new_space(&mut self, h: &Host, name: &str) {
        let id = self.after_last_on(h, name);
        self.go(h, id);
    }
    fn after_last_on(&self, h: &Host, name: &str) -> i32 {
        let ids: Vec<i32> = Self::workspaces(h).iter().map(|w| w.0).collect();
        map::after_last(self.base_of(name), &ids)
    }
    /// A window dragged off the Overview's spaces: onto a new space on a
    /// display, after its last (`before` 0), or in front of `before` in
    /// `order` (the display's spaces as shown), which moves that space and
    /// the ones after it one along. You stay with what you were looking at.
    pub fn send_window_new(&mut self, h: &Host, io: &mut Io, address: &str, name: &str, order: &[i32], before: i32) {
        if !self.bases.contains_key(name) {
            return;
        }
        if self.open {
            // (dynamic spaces: the planner's insert, as Super+Shift+Alt+N but staying)
            let base = self.base_of(name);
            let list: Vec<i32> = order.iter().copied().filter(|i| *i > 0 && map::base_of_id(*i) == base).collect();
            let index = list.iter().position(|i| *i == before).filter(|_| before > 0).unwrap_or(usize::MAX);
            return self.ask(io, Act::Insert { display: name.to_string(), index, window: hx::addr(address), follow: false });
        }
        let new_id = self.after_last_on(h, name);
        let list: Vec<i32> = order.iter().copied().filter(|i| *i > 0).collect();
        let pos = list.iter().position(|i| *i == before).filter(|_| before > 0);
        let Some(pos) = pos else {
            self.send_window(h, address, new_id);
            return;
        };
        let Some(win) = h.st.shell.get::<tessera_core::services::clients::Windows>() else { return };
        let all: Vec<(String, i32)> = win.clients.iter().map(|c| (c.address.clone(), c.workspace.id)).collect();
        let moves = map::insert_moves(&list, pos, new_id, &all, address);
        let step = |a: &str, ws: &str| format!("hl.dispatch(hl.dsp.window.move({{ workspace = {ws}, follow = false, window = \"address:{}\" }}))\n", hx::addr(a));
        let mut lua = String::new();
        for (a, _) in &moves {
            lua += &step(a, "\"special:tessera-reorder\"");
        }
        for (a, ws) in &moves {
            lua += &step(a, &ws.to_string());
        }
        if moves.iter().any(|(_, ws)| *ws == new_id) {
            lua += &format!("hl.dispatch(hl.dsp.workspace.move({{ workspace = {new_id}, monitor = {} }}))\n", q(name));
        }
        // (from the end: each onto a number just left)
        let pairs: Vec<(i32, i32)> = (pos..list.len()).rev().map(|k| (list[k], list.get(k + 1).copied().unwrap_or(new_id))).collect();
        self.took(&pairs);
        // the space you were on moved along: go with it
        let here = win.monitor(name).map(|m| m.active.id).unwrap_or(0);
        if let Some(k) = list.iter().position(|x| *x == here).filter(|k| *k >= pos) {
            let had = all.iter().any(|(a, ws)| *ws == here && a != address);
            if had {
                lua += &format!("hl.dispatch(hl.dsp.focus({{ workspace = {} }}))\n", list.get(k + 1).copied().unwrap_or(new_id));
            }
        }
        let lua = self.keeping(&lua);
        hx::eval(lua);
    }
    /// A window to a space (on that space's own display, even if it doesn't exist yet)
    pub fn send_window(&mut self, h: &Host, address: &str, id: i32) {
        self.hush(1200);
        let mut lua = format!("hl.dispatch(hl.dsp.window.move({{ workspace = {id}, follow = false, window = {} }}))\n", q(&format!("address:{}", hx::addr(address))));
        let owner = self.owner_name(id);
        if !Self::exists(h, id) && !owner.is_empty() {
            let more = format!("{lua}hl.dispatch(hl.dsp.workspace.move({{ workspace = {id}, monitor = {} }}))\n", q(&owner));
            lua = self.keeping(&more);
        }
        hx::eval(lua);
    }
    /// A window to space `n` of the display it's on (as Super+Shift+n
    /// numbers it there: the display's base + n); you stay where you are.
    /// Automations' "open … on space n" and "move … to space n"
    /// (dynamic spaces: position n, as the keys count, planned with them)
    pub fn send_window_to_number(&mut self, h: &Host, io: &mut Io, address: &str, n: i32) {
        if !(1..map::STRIDE).contains(&n) {
            return;
        }
        if self.open {
            return self.ask(io, Act::Put { window: hx::addr(address), n });
        }
        let Some(w) = h.st.shell.get::<tessera_core::services::clients::Windows>() else { return };
        let Some(c) = w.clients.iter().find(|c| c.address == address) else { return };
        let mon = w.monitors.iter().find(|m| m.id == c.monitor).or_else(|| w.focused_monitor()).map(|m| m.name.clone()).unwrap_or_default();
        let id = self.base_of(&mon) + n;
        if c.workspace.id != id {
            self.send_window(h, address, id);
        }
    }
    /// A window to another display: onto the space it shows
    pub fn send_window_to_display(&mut self, h: &Host, address: &str, name: &str) {
        if !self.bases.contains_key(name) {
            return;
        }
        let a = Self::active_of(h, name);
        let id = if a > 0 { a } else { self.next_free_on(h, name) };
        self.send_window(h, address, id);
    }
    /// A whole space to another display: it becomes that display's next number there
    pub fn move_space_to(&mut self, h: &Host, id: i32, name: &str) {
        if id <= 0 || !self.bases.contains_key(name) {
            return;
        }
        let to = self.next_free_on(h, name);
        self.took(&[(id, to)]);
        // (moved by hand: it stays where you put it)
        if self.homes.remove(&to).is_some() {
            self.keep(None);
        }
        let lua = self.keeping(&format!("hl.dispatch(hl.dsp.workspace.change_id({{ workspace = {id}, id = {to} }}))\nhl.dispatch(hl.dsp.workspace.move({{ workspace = {to}, monitor = {} }}))\n", q(name)));
        hx::eval(lua);
    }
    /// Reordering (drag a space): the dropped space takes that one's place and
    /// the ones between shift by one; the windows move, through a hidden
    /// holding space, in one Lua chunk. If you were on a space that moved, you follow it.
    pub fn reorder(&mut self, h: &Host, order: &[i32], from: i32, to: i32) {
        let list: Vec<i32> = order.iter().copied().filter(|i| *i > 0).collect();
        let (Some(a), Some(b)) = (list.iter().position(|i| *i == from), list.iter().position(|i| *i == to)) else { return };
        if a == b {
            return;
        }
        let mut next = list.clone();
        next.remove(a);
        next.insert(b, from);
        let (lo, hi) = (a.min(b), a.max(b));
        let Some(win) = h.st.shell.get::<tessera_core::services::clients::Windows>() else { return };
        let mut moves: Vec<(String, i32)> = Vec::new();
        for i in lo..=hi {
            for c in win.clients.iter().filter(|c| c.workspace.id == next[i]) {
                moves.push((hx::addr(&c.address), list[i]));
            }
        }
        if moves.is_empty() {
            return;
        }
        self.hush(1200);
        // (they swap numbers among themselves: through ones no space has)
        let held = |i: usize| -1000 - i as i32;
        let pairs: Vec<(i32, i32)> = (lo..=hi).map(|i| (next[i], held(i))).chain((lo..=hi).map(|i| (held(i), list[i]))).collect();
        // (the one you dragged stays where you put it, also when the display
        // it came from is back; the ones that only made room still go)
        self.homes.remove(&from);
        self.took(&pairs);
        let step = |addr: &str, ws: &str| format!("hl.dispatch(hl.dsp.window.move({{ workspace = {ws}, follow = false, window = \"address:{addr}\" }}))\n");
        let mut lua = String::new();
        for (a, _) in &moves {
            lua += &step(a, "\"special:tessera-reorder\"");
        }
        for (a, ws) in &moves {
            lua += &step(a, &ws.to_string());
        }
        let here = win.focused_monitor().map(|m| m.active.id).unwrap_or(0);
        if let Some(i) = next.iter().position(|x| *x == here) {
            if here > 0 && i >= lo && i <= hi && list[i] != here {
                lua += &format!("hl.dispatch(hl.dsp.focus({{ workspace = {} }}))\n", list[i]);
            }
        }
        hx::eval(lua);
    }

    // ── keeping track of displays ────────────────────────────────────────────
    /// A display came (back), as its connect effect hands over: it shows the
    /// space it showed before
    pub fn arrive(&mut self, io: &mut Io, name: &str) {
        if !self.show_on.iter().any(|n| n == name) {
            self.show_on.push(name.to_string());
        }
        io.arm("spaces.reconcile", 1);
    }
    pub fn reconcile(&mut self, io: &mut Io, ms: u64) {
        io.arm("spaces.reconcile", ms);
    }
    pub fn tick_reconcile(&mut self, io: &mut Io) {
        if self.reading {
            io.arm("spaces.reconcile", 250);
            return;
        }
        self.reading = true;
        io.fetch_then(|wm, h, io, f| {
            wm.spaces.reading = false;
            wm.spaces.apply(h, io, f);
            wm.spaces_follow(h, io);
        });
    }

    fn apply(&mut self, h: &mut Host, io: &mut Io, f: Fresh) {
        if f.monitors.is_empty() {
            return;
        }
        let sandbox = tessera_core::env::sandboxed();
        let mons = mons_of(&f);
        if mons.is_empty() {
            return;
        }
        if std::mem::take(&mut self.display_left) {
            match stray_focus(&f).as_deref() {
                // (an empty space in front, and focusing its display again
                // changes nothing: the window you were in comes to the front
                // with its space, so what you type goes where you see it)
                Some("") => hx::focus_window(&f.active),
                Some(a) => hx::focus_window(a),
                None => {}
            }
        }
        // (the displays connected at the last look, for what arrived since)
        let mut set_before: Vec<String> = self.keys.values().cloned().collect();
        set_before.sort();
        set_before.dedup();
        let store = hx::state_get("spaces");
        if !self.started {
            self.homes = homes_in(&store, &session());
        }
        let mut before: BTreeMap<String, Disp> = serde_json::from_value(store["displays"].clone()).unwrap_or_default();
        before.remove("name:FALLBACK"); // (never one: mons_of)
        let next_keys = map::keys_of(&mons, &self.keys, &before);
        let mut set_now: Vec<String> = next_keys.values().cloned().collect();
        set_now.sort();
        let came = map::arrived(&set_before, &next_keys);
        let displays = map::assign(&before, &mons, &next_keys, sandbox);
        let next_bases = map::bases_by_name(&displays, &next_keys);
        let next_labels: BTreeMap<i32, String> = displays.values().map(|d| (d.base, d.label.clone())).collect();
        let changed = next_bases != self.bases || displays != before;
        let mut by_place: Vec<&Mon> = mons.iter().filter(|m| next_bases.contains_key(&m.name)).collect();
        by_place.sort_by(|a, b| (a.x, a.y, &a.name).cmp(&(b.x, b.y, &b.name)));
        let next_order: Vec<String> = by_place.into_iter().map(|m| m.name.clone()).collect();
        let moved = changed || next_labels != self.labels || next_order != self.order;
        self.order = next_order;
        self.bases = next_bases.clone();
        self.keys = next_keys.clone();
        self.labels = next_labels;
        self.displays = displays.clone();
        self.mons = mons.clone();
        if changed || !self.pushed {
            self.push(&displays);
        }

        let ws: Vec<Ws> = f
            .workspaces
            .iter()
            .filter(|w| w["id"].as_i64().unwrap_or(0) > 0)
            .map(|w| Ws { id: w["id"].as_i64().unwrap_or(0) as i32, monitor: w["monitor"].as_str().unwrap_or("").into(), windows: w["windows"].as_i64().unwrap_or(0) })
            .collect();
        let active: BTreeMap<String, i32> = mons.iter().map(|m| (m.name.clone(), m.active)).collect();
        let known: Vec<i32> = if self.started { self.known.clone() } else { ws.iter().map(|w| w.id).collect() };
        let migrated = store["migrated"] == true;
        // (a display that only blinked off: Hyprland's rules bring its spaces
        // back; Spaces return (workspaces.spacesReturn) also sends home the
        // ones the rules miss, on the look a display arrived only:
        // map::returns_now. The ones taken into another list go home below)
        let returns = map::returns_now(spaces_return(h.cfg()), self.started, &set_before, &set_now);
        let ops = map::plan(&Plan { bases: &next_bases, workspaces: &ws, active: &active, known: &known, migrated, returns });
        let ops = if returns { map::only_to(ops, &came) } else { ops };
        let shown_before = store["shown"].clone();
        let show: Vec<String> = self.show_on.iter().filter(|n| next_bases.contains_key(*n)).cloned().collect();
        self.show_on.clear();
        // (what a display showed before it left, kept until its connect
        // effect hands over: noted below, it is already what Hyprland gave it)
        self.came.retain(|n, _| next_bases.contains_key(n));
        for n in came.iter().filter(|_| self.started) {
            let id = shown_before[&next_keys[n]].as_i64().unwrap_or(0) as i32;
            self.came.insert(n.clone(), (id, active.get(n).copied().unwrap_or(0)));
        }

        let mut lua = String::new();
        let mut pairs: Vec<(i32, i32)> = Vec::new();
        let mut ids: Vec<i32> = ws.iter().map(|w| w.id).collect();
        for op in &ops {
            match op {
                Op::Renumber { from, to } => {
                    lua += &format!("hl.dispatch(hl.dsp.workspace.change_id({{ workspace = {from}, id = {to} }}))\n");
                    pairs.push((*from, *to));
                    ids.retain(|i| i != from);
                    ids.push(*to);
                }
                Op::Move { id, monitor } => lua += &format!("hl.dispatch(hl.dsp.workspace.move({{ workspace = {id}, monitor = {} }}))\n", q(monitor)),
            }
        }
        // A display that came back shows what it showed before (if that space is still there)
        for n in &show {
            // (only while it still shows what Hyprland gave it)
            let Some((id, given)) = self.came.remove(n) else { continue };
            if id > 0 && active.get(n) == Some(&given) && id != given && map::base_of_id(id) == next_bases[n] && ids.contains(&id) {
                lua += &format!("hl.dispatch(hl.dsp.focus({{ monitor = {} }}))\nhl.dispatch(hl.dsp.focus({{ workspace = {id} }}))\n", q(n));
            }
        }
        for (from, to) in &pairs {
            for c in self.came.values_mut().filter(|c| c.1 == *from) {
                c.1 = *to;
            }
        }
        self.took(&pairs);
        // Docked or undocked: the layouts saved for these displays, once
        // things settle (layouts.rs: workspaces.autoRestoreLayouts)
        if !self.started {
            self.first_set = map::set_of(&mons);
        }
        if self.started && set_now != set_before {
            io.arm("layouts.auto", super::layouts::AUTO_SETTLE_MS);
        }
        // Spaces on a display that doesn't number them (theirs is gone): into
        // its list once it stays gone (ADOPT_MS after the displays changed)
        let guests = ws.iter().any(|w| next_bases.get(&w.monitor).is_some_and(|b| map::base_of_id(w.id) != *b) && (w.windows > 0 || active.values().any(|a| *a == w.id)));
        if !guests {
            self.adopt_due = false;
        } else if !self.adopt_due || set_now != set_before {
            self.adopt_due = true;
            io.arm("spaces.adopt", ADOPT_MS);
        }
        self.known = ids;
        self.started = true;
        // (read again: what `took` kept)
        let store = hx::state_get("spaces");
        let mut next = if store.is_object() { store.clone() } else { json!({}) };
        next["displays"] = serde_json::to_value(&displays).unwrap_or(Value::Null);
        next["migrated"] = json!(true);
        if next != store {
            hx::state_set("spaces", next);
        }
        if !lua.is_empty() {
            let wrapped = self.keeping(&lua);
            hx::eval(wrapped);
            // (what Hyprland does in turn: a display left without a space gets one)
            if self.chain < 3 {
                self.chain += 1;
                io.arm("spaces.reconcile", 600);
            }
        } else {
            self.chain = 0;
        }
        self.note_shown(&f);
        if moved {
            self.tell(h);
        }
        // Spaces taken in from a display that is here (again): home, or with
        // the setting off they are this list's own now
        let back: Vec<(String, String)> = self.keys.iter().filter(|(_, k)| self.homes.values().any(|x| x.key == **k)).map(|(n, k)| (n.clone(), k.clone())).collect();
        for (display, key) in back {
            if spaces_return(h.cfg()) {
                let show = shown_before[&key].as_i64().unwrap_or(0) as i32;
                self.queue.push_back(Act::Return { display, show });
            } else {
                self.homes.retain(|_, x| x.key != key);
                self.keep(None);
            }
        }
        // (what was asked before the displays were known)
        self.pump(io);
    }

    /// The blocks to Hyprland: every display we know, by identity, as its
    /// workspace rules (now, and in spaces.lua for the next login), and the
    /// connected ones by connector for the keybinds
    pub fn push(&mut self, displays: &BTreeMap<String, Disp>) {
        let known = if displays.is_empty() { serde_json::from_value(hx::state_get("spaces")["displays"].clone()).unwrap_or_default() } else { displays.clone() };
        let mut b = String::from("TESSERA_SPACE_BASES = {");
        let mut rules: BTreeMap<String, i32> = known.iter().map(|(k, d)| (k.clone(), d.base)).collect();
        for (k, d) in &known {
            let as_rule = map::rule_key(k, d, &self.mons);
            if as_rule != *k && !known.contains_key(&as_rule) {
                rules.remove(k);
                rules.insert(as_rule, d.base);
            }
        }
        for (k, base) in &rules {
            b += &format!(" [{}] = {base},", q(k));
        }
        b += " }\n";
        let mut t = String::from("TESSERA_SPACES = {");
        for (n, base) in &self.bases {
            t += &format!(" [{}] = {base},", q(n));
        }
        t += " }\n";
        // (and whether the space keys come here: dynamic spaces)
        self.said_dynamic = Some(self.open);
        hx::eval(format!("{b}{t}TESSERA_SPACES_DYNAMIC = {}\nif TESSERA_SPACE_RULES then TESSERA_SPACE_RULES(TESSERA_SPACE_BASES) end\n", self.open));
        self.check_keys();
        if !tessera_core::env::sandboxed() || !known.is_empty() {
            let text = format!("-- Generated by Tessera (shell/services/Spaces.qml): which display each block of spaces\n-- belongs to. Loaded by hypr/tessera/keybinds.lua; changes here are overwritten.\n{b}");
            let path = hx::config_dir().join("spaces.lua");
            // (on the files lane: in order, waited for on the way out)
            tessera_core::cfgfile::write_later(path, text.into_bytes());
        }
        self.pushed = true;
    }
    pub fn rules_again(&mut self) {
        let d = BTreeMap::new();
        self.push(&d);
    }

    /// The space each display shows (its own ones only), kept for when it's
    /// unplugged and comes back
    fn note_shown(&mut self, f: &Fresh) {
        let store = hx::state_get("spaces");
        let mut shown = if store["shown"].is_object() { store["shown"].clone() } else { json!({}) };
        let mut changed = false;
        for m in &f.monitors {
            let name = m["name"].as_str().unwrap_or("");
            let id = m["activeWorkspace"]["id"].as_i64().unwrap_or(0) as i32;
            if let (Some(k), Some(base)) = (self.keys.get(name), self.bases.get(name)) {
                if id > 0 && map::base_of_id(id) == *base && shown[k] != json!(id) {
                    shown[k] = json!(id);
                    changed = true;
                }
            }
        }
        if changed {
            let mut next = if store.is_object() { store } else { json!({}) };
            next["shown"] = shown;
            hx::state_set("spaces", next);
        }
    }
    pub fn tick_shown(&mut self, io: &mut Io) {
        io.fetch_then(|wm, _h, _io, f| wm.spaces.note_shown(&f));
    }

    /// Hyprland's events (Spaces.qml's Connections)
    pub fn event(&mut self, io: &mut Io, name: &str, data: &str) {
        match name {
            // (fixed numbers: nothing else looks when a space closes)
            "destroyworkspacev2" if !self.open => {
                if data.split(',').next().and_then(|i| i.parse().ok()).is_some_and(|id: i32| self.homes.remove(&id).is_some()) {
                    self.keep(None);
                }
            }
            "configreloaded" => self.rules_again(), // (a reload starts Hyprland's Lua afresh)
            "workspacev2" | "focusedmonv2" => io.arm("spaces.shown", 150),
            "monitorremovedv2" => {
                self.display_left = true;
                self.reconcile(io, 250);
            }
            "monitoraddedv2" | "createworkspacev2" | "moveworkspacev2" => self.reconcile(io, 250),
            _ => {}
        }
        // dynamic spaces: a space may have emptied (or you left an empty one)
        if self.open && matches!(name, "openwindow" | "closewindow" | "movewindow" | "movewindowv2" | "workspacev2" | "destroyworkspacev2" | "createworkspacev2" | "moveworkspacev2" | "monitoraddedv2" | "monitorremovedv2") {
            io.arm("spaces.tidy", 200);
        }
    }

    // ── what the views get ───────────────────────────────────────────────────
    pub fn json(&self, count: i64) -> Value {
        let labels: serde_json::Map<String, Value> = self.labels.iter().map(|(b, l)| (b.to_string(), json!(l))).collect();
        json!({"bases": self.bases, "labels": labels, "count": count, "open": self.open, "order": self.order, "sequential": self.sequential && self.open, "names": self.names, "windows": self.window_names, "windowSizes": self.name_sizes})
    }
    /// To the views and the menu bar's state, when it changed
    pub fn tell(&mut self, h: &mut Host) {
        // (clamped as everywhere: tessera_core::wm::workspace_count)
        let count = tessera_core::wm::workspace_count(h.cfg()) as i64;
        self.read_cfg(h.cfg());
        let v = self.json(count);
        h.set_state("spaces", published(&v));
        self.sent = v.to_string();
        for n in ["overview", "missioncontrol", "switcher"] {
            h.tell(n, json!({"spaces": v}));
        }
    }
    /// Said again (a surface started drawing)
    pub fn resend(&mut self, h: &mut Host) {
        if !self.bases.is_empty() {
            self.tell(h);
        }
    }
}

/// What the shell's state carries of it (the menu bar and the dock read it there)
fn published(v: &Value) -> Value {
    json!({"bases": v["bases"], "labels": v["labels"], "order": v["order"], "sequential": v["sequential"], "names": v["names"], "windows": v["windows"], "windowSizes": v["windowSizes"]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_carries_the_names_sizes() {
        // (the bar's menu ticked Small whatever the size was)
        let v = json!({"windows": {"0x1": "Notes"}, "windowSizes": {"0x1": 2}, "count": 5});
        let p = published(&v);
        assert_eq!((&p["windows"]["0x1"], &p["windowSizes"]["0x1"]), (&json!("Notes"), &json!(2)));
        assert!(p.get("count").is_none());
    }

    #[test]
    fn hyprlands_stand_in_display_gets_no_spaces() {
        // (the lid shut and the monitor unplugged at once, or asleep)
        let mon = |n: &str| json!({"name": n, "description": "", "disabled": false, "activeWorkspace": {"id": 1}});
        let f = Fresh { monitors: vec![mon("FALLBACK"), mon("HEADLESS-1")], ..Default::default() };
        assert!(mons_of(&f).is_empty());
        let f = Fresh { monitors: vec![mon("FALLBACK"), mon("eDP-1")], ..Default::default() };
        assert_eq!(mons_of(&f).iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["eDP-1"]);
    }

    #[test]
    fn the_keyboard_never_stays_with_a_window_on_a_space_not_shown() {
        let win = |a: &str, ws: i32, hist: i32| tessera_core::services::clients::Client { address: a.into(), workspace: tessera_core::services::clients::WsRef { id: ws, ..Default::default() }, mapped: true, focus_history_id: hist, ..Default::default() };
        let mon = json!({"name": "eDP-1", "focused": true, "activeWorkspace": {"id": 3}, "specialWorkspace": {"id": 0}});
        let mut f = Fresh { clients: vec![win("0xa", 3, 4), win("0xb", 3, 2), win("0xc", 102, 0)], monitors: vec![mon], active: "0xc".into(), ..Default::default() };
        // (the last used one on the space in front)
        assert_eq!(stray_focus(&f).as_deref(), Some("0xb"));
        f.active = "0xa".into();
        assert_eq!(stray_focus(&f), None);
        f.active = String::new();
        assert_eq!(stray_focus(&f), None);
        // a scratchpad that's open, a pinned window: seen
        f.active = "0xc".into();
        f.clients[2].workspace.id = -98;
        f.monitors[0]["specialWorkspace"]["id"] = json!(-98);
        assert_eq!(stray_focus(&f), None);
        f.clients[2].workspace.id = 102;
        f.clients[2].pinned = true;
        assert_eq!(stray_focus(&f), None);
        // nothing on the space in front
        f.clients = vec![win("0xc", 102, 0)];
        assert_eq!(stray_focus(&f).as_deref(), Some(""));
        // … nor there: minimised, it isn't brought out
        f.clients = vec![win("0xc", -97, 0)];
        f.monitors[0]["specialWorkspace"]["id"] = json!(0);
        assert_eq!(stray_focus(&f), None);
    }

    #[test]
    fn where_spaces_came_from_is_kept_for_this_session_only() {
        let homes = BTreeMap::from([(3, Home { key: "desc:A".into(), n: 1 })]);
        let store = json!({"homes": {"hypr": "s1", "spaces": homes}});
        assert_eq!(homes_in(&store, "s1"), homes);
        assert!(homes_in(&store, "s2").is_empty() && homes_in(&store, "").is_empty() && homes_in(&Value::Null, "s1").is_empty());
    }

    #[test]
    fn what_a_display_showed_goes_along_within_its_block() {
        let shown = json!({"desc:Panel": 4, "desc:A": 102});
        // closing up: 4 is 3 now; the monitor's 102 taken in as 5: still 102 for when it's back
        assert_eq!(shown_after(&shown, &[(4, 3), (102, 5)]), json!({"desc:Panel": 3, "desc:A": 102}));
        assert_eq!(shown_after(&shown, &[(4, -1000), (3, -1001), (-1000, 3), (-1001, 4)]), json!({"desc:Panel": 3, "desc:A": 102}));
        assert_eq!(shown_after(&Value::Null, &[(1, 2)]), Value::Null);
    }

    #[test]
    fn spaces_return_unless_turned_off() {
        assert!(spaces_return(&json!({})));
        assert!(!spaces_return(&json!({"workspaces": {"spacesReturn": false}})));
    }

    #[test]
    fn the_keybinds_check_knows_the_current_file_from_the_old_one() {
        // (the laptop, 27 Nov: Hyprland still had the keybinds.lua from before
        // dynamic spaces, whose TESSERA_SPACE("new", 7) moved the window to 7
        // without following; KEYS_CURRENT is what tells the two apart)
        let now = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../../hypr/tessera/keybinds.lua"));
        assert!(KEYS_CURRENT.contains("\"TESSERA_SPACE_FIXED\""));
        assert!(now.contains("\nfunction TESSERA_SPACE_FIXED("), "keybinds.lua defines what the check looks for");
        // its TESSERA_SPACE hands the dynamic keys over, and a "new" never moves a window
        let space = &now[now.find("\nfunction TESSERA_SPACE(").unwrap()..];
        let space = &space[..space.find("\nend\n").unwrap()];
        assert!(space.contains("TESSERA_SPACES_DYNAMIC") && space.contains("tessera:space-"));
        let fixed = &now[now.find("\nfunction TESSERA_SPACE_FIXED(").unwrap()..];
        assert!(fixed.contains(r#"if op == "new" then op = "focus""#));
    }
}
