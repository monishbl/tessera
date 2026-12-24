//! Smart window layouts (27 Nov, Rust only).
//!
//! - **Saved layouts:** a space's windows (their apps, floating or tiled,
//!   where each sat as fractions of its display's usable area and the snap
//!   layout it filled, the display) saved by name in
//!   ~/.config/tessera/layouts.json (tessera_core::wm::layouts). Saved from
//!   the Overview's space menu, the Window menu or Spotlight ("save layout
//!   Work"); restored from the Overview or Spotlight: onto the space you're
//!   on when it's empty, else a new space after the display's last (as
//!   dynamic spaces number them), the windows already open moved there and
//!   into place (tiling.rs' place, so Restore still knows their old size),
//!   the missing apps started and placed as their windows open.
//! - **Suggestions:** which apps share a space is learned here, on this
//!   computer only (each pair of apps counted at most once per space per
//!   half hour, at most MAX_PAIRS pairs, in the state folder's
//!   layout-learning.json; Settings clears it). Once apps on the space in
//!   front have been together THRESHOLD times, an island alert offers to
//!   arrange them by kind (editor large on the left, browser on the right,
//!   terminal bottom right), save them as a layout, or not now. At most one
//!   suggestion per space per hour; workspaces.layoutSuggestions turns the
//!   learning and the suggestions off.
//!
//! - **Layouts for these displays (9 Dec):** a layout keeps the set of
//!   displays connected when it was saved (their identities, spacemap's
//!   set_of) and its own display's identity. With
//!   workspaces.autoRestoreLayouts on (off by default), docking or undocking
//!   (spaces.rs sees the set change; AUTO_SETTLE_MS later) restores the
//!   newest layout saved for exactly that set on each display: only the
//!   windows already open are arranged, no app is started (the Overview's
//!   or Search's Restore still starts the missing ones).
//!
//! The planning is pure (capture, plan_restore, plan_many, Learner, Limiter,
//! arrange) and tested below; `Layouts` runs it with Hyprland's lists.

use super::hx::{self, Fresh};
use super::spacemap;
use super::tiling::{self, Area};
use super::{Io, Wm};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use tessera_core::host::Host;
use tessera_core::services::apps::{self as entries, Apps as Entries};
use tessera_core::services::clients::Client;
use tessera_core::wm::layouts::{self as store, Layout, SavedWin};

/// Times a pair of apps must have shared a space before they're suggested
pub const THRESHOLD: u32 = 3;
/// At most this many pairs are remembered (the least seen go first)
pub const MAX_PAIRS: usize = 60;
/// A pair counts once per space in this long
pub const SESSION_MS: i64 = 30 * 60_000;
/// At most one suggestion per space in this long
pub const HOUR_MS: i64 = 3_600_000;
/// A started app's window is waited for this long
const PENDING_MS: i64 = 45_000;
/// Docked or undocked: the displays' layouts are restored this long after
/// the last change (a dock's displays come one by one; a cable wiggles)
pub const AUTO_SETTLE_MS: u64 = 2000;
/// The snap layouts a saved window may have filled (not "center": it keeps a size)
const TILES: &[&str] = &["left", "right", "top", "bottom", "topLeft", "topRight", "bottomLeft", "bottomRight", "leftThird", "centerThird", "rightThird", "leftTwoThirds", "rightTwoThirds", "fill"];

// ── capture ─────────────────────────────────────────────────────────────────

/// A window as capture() needs it
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CapIn {
    pub app: String,
    pub class: String,
    pub title: String,
    pub floating: bool,
    pub at: (i32, i32),
    pub size: (i32, i32),
}

/// A rect as fractions of the area (clamped into it)
pub fn fractions(at: (i32, i32), size: (i32, i32), a: Area) -> [f64; 4] {
    let (aw, ah) = (a.w.max(1.0), a.h.max(1.0));
    let x = ((at.0 as f64 - a.x) / aw).clamp(0.0, 1.0);
    let y = ((at.1 as f64 - a.y) / ah).clamp(0.0, 1.0);
    let w = (size.0 as f64 / aw).min(1.0 - x).max(0.02);
    let h = (size.1 as f64 / ah).min(1.0 - y).max(0.02);
    let r = |v: f64| (v * 10_000.0).round() / 10_000.0;
    [r(x), r(y), r(w), r(h)]
}

/// The snap layout a rect fills (each edge within 3% of the area), "" none
pub fn tile_of(f: [f64; 4]) -> String {
    TILES
        .iter()
        .find(|n| tiling::layout(n).is_some_and(|l| (0..4).all(|i| (l[i] - f[i]).abs() < 0.03)))
        .map(|n| n.to_string())
        .unwrap_or_default()
}

/// A space's windows as a layout: left to right, then top to bottom
pub fn capture(name: &str, display: &str, now: i64, wins: &[CapIn], a: Area) -> Layout {
    let mut list: Vec<&CapIn> = wins.iter().collect();
    list.sort_by_key(|w| (w.at.0, w.at.1));
    let windows = list
        .into_iter()
        .map(|w| {
            let rect = fractions(w.at, w.size, a);
            SavedWin { app: w.app.clone(), class: w.class.clone(), title: w.title.clone(), floating: w.floating, rect, tile: tile_of(rect) }
        })
        .collect();
    Layout { name: name.to_string(), display: display.to_string(), saved: now, windows, ..Default::default() }
}

/// "Code", "Code and Firefox", "Code, Firefox and Terminal" (a layout's
/// name when none is given, the suggestion's words)
pub fn joined(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

// ── restore ─────────────────────────────────────────────────────────────────

/// An open window, for plan_restore()
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Open {
    pub address: String,
    pub app: String,
    pub class: String,
    pub title: String,
    pub ws: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestorePlan {
    /// (the saved window's index, the open window that takes its place)
    pub matched: Vec<(usize, String)>,
    /// the saved windows whose app has to be started
    pub launch: Vec<usize>,
}

fn same_app(s: &SavedWin, o: &Open) -> bool {
    (!s.app.is_empty() && s.app.eq_ignore_ascii_case(&o.app)) || (!s.class.is_empty() && s.class.eq_ignore_ascii_case(&o.class))
}

/// Which open window takes each saved one's place (the same app; the same
/// title first, then one on the space `here`, then any), and which apps are
/// started
pub fn plan_restore(l: &Layout, open: &[Open], here: i32) -> RestorePlan {
    let mut taken = vec![false; open.len()];
    let mut got: Vec<Option<usize>> = vec![None; l.windows.len()];
    // (three passes, so an exact title is never taken by a looser match first)
    for pass in 0..3 {
        for (i, s) in l.windows.iter().enumerate() {
            if got[i].is_some() {
                continue;
            }
            let pick = open.iter().enumerate().find(|(k, o)| {
                !taken[*k]
                    && same_app(s, o)
                    && match pass {
                        0 => !s.title.is_empty() && s.title == o.title,
                        1 => o.ws == here,
                        _ => true,
                    }
            });
            if let Some((k, _)) = pick {
                taken[k] = true;
                got[i] = Some(k);
            }
        }
    }
    let mut p = RestorePlan::default();
    for (i, g) in got.into_iter().enumerate() {
        match g {
            Some(k) => p.matched.push((i, open[k].address.clone())),
            None => p.launch.push(i),
        }
    }
    p
}

/// Several layouts at once (docking: one per display): each planned as
/// plan_restore, the windows a layout before it took left out, so no window
/// is claimed twice. `here`: the space each one's display shows.
pub fn plan_many(layouts: &[Layout], open: &[Open], here: &[i32]) -> Vec<RestorePlan> {
    let mut taken: Vec<String> = Vec::new();
    layouts
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let left: Vec<Open> = open.iter().filter(|o| !taken.contains(&o.address)).cloned().collect();
            let p = plan_restore(l, &left, here.get(i).copied().unwrap_or(0));
            taken.extend(p.matched.iter().map(|(_, a)| a.clone()));
            p
        })
        .collect()
}

/// The space a layout goes to: the one you're on when nothing else is on it
/// (its windows that the layout takes don't count), else a new one after
/// the display's last. (space, whether it's new)
pub fn target_space(here: i32, others_here: usize, after_last: i32) -> (i32, bool) {
    if here > 0 && others_here == 0 {
        (here, false)
    } else {
        (after_last, true)
    }
}

// ── learning ────────────────────────────────────────────────────────────────

fn pair_key(a: &str, b: &str) -> String {
    if a <= b {
        format!("{a}\t{b}")
    } else {
        format!("{b}\t{a}")
    }
}

/// What's kept: how often each pair of apps shared a space
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Learned {
    pub pairs: BTreeMap<String, u32>,
}

#[derive(Default)]
pub struct Learner {
    pub learned: Learned,
    /// (space, pair) -> when it was last counted (not kept)
    seen: HashMap<(i32, String), i64>,
}

impl Learner {
    pub fn count(&self, a: &str, b: &str) -> u32 {
        self.learned.pairs.get(&pair_key(a, b)).copied().unwrap_or(0)
    }

    /// The apps on one space now: each pair counted, at most once per space
    /// per SESSION_MS. Whether anything changed.
    pub fn observe(&mut self, space: i32, apps: &[String], now: i64) -> bool {
        let mut list: Vec<&String> = apps.iter().filter(|a| !a.is_empty()).collect();
        list.sort();
        list.dedup();
        list.truncate(6);
        let mut changed = false;
        for i in 0..list.len() {
            for j in i + 1..list.len() {
                let k = pair_key(list[i], list[j]);
                let fresh = self.seen.get(&(space, k.clone())).is_some_and(|t| now - *t < SESSION_MS);
                if fresh {
                    continue;
                }
                self.seen.insert((space, k.clone()), now);
                let c = self.learned.pairs.entry(k).or_insert(0);
                *c = c.saturating_add(1);
                changed = true;
            }
        }
        if changed {
            self.prune();
        }
        // (the session marks of long ago go)
        self.seen.retain(|_, t| now - *t < SESSION_MS);
        changed
    }

    fn renumbered(&mut self, from: i32, to: i32) {
        self.seen.retain(|(ws, _), _| *ws != to);
        self.seen = std::mem::take(&mut self.seen).into_iter().map(|((ws, k), t)| ((if ws == from { to } else { ws }, k), t)).collect();
    }

    fn prune(&mut self) {
        while self.learned.pairs.len() > MAX_PAIRS {
            let Some(k) = self.learned.pairs.iter().min_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0))).map(|(k, _)| k.clone()) else { break };
            self.learned.pairs.remove(&k);
        }
    }

    pub fn clear(&mut self) {
        self.learned = Learned::default();
        self.seen.clear();
    }

    /// The largest group (2 to 4) of these apps where every pair has been
    /// together THRESHOLD times or more (more times together wins a tie);
    /// in the order given. Empty when there's none.
    pub fn often_together(&self, apps: &[String]) -> Vec<String> {
        let mut list: Vec<&String> = Vec::new();
        for a in apps {
            if !a.is_empty() && !list.contains(&a) {
                list.push(a);
            }
        }
        list.truncate(8);
        let n = list.len();
        let mut best: (usize, u32, Vec<String>) = (0, 0, Vec::new());
        for mask in 1u32..(1 << n) {
            let pick: Vec<&String> = (0..n).filter(|i| mask & (1 << i) != 0).map(|i| list[i]).collect();
            if pick.len() < 2 || pick.len() > 4 {
                continue;
            }
            let mut total = 0;
            let mut ok = true;
            'pairs: for i in 0..pick.len() {
                for j in i + 1..pick.len() {
                    let c = self.count(pick[i], pick[j]);
                    if c < THRESHOLD {
                        ok = false;
                        break 'pairs;
                    }
                    total += c;
                }
            }
            if ok && (pick.len(), total) > (best.0, best.1) {
                best = (pick.len(), total, pick.into_iter().cloned().collect());
            }
        }
        best.2
    }
}

/// At most one suggestion per space per HOUR_MS
#[derive(Default)]
pub struct Limiter {
    last: HashMap<i32, i64>,
}

impl Limiter {
    pub fn allow(&self, space: i32, now: i64) -> bool {
        self.last.get(&space).is_none_or(|t| now - *t >= HOUR_MS)
    }
    fn renumbered(&mut self, from: i32, to: i32) {
        self.last.remove(&to);
        if let Some(t) = self.last.remove(&from) {
            self.last.insert(to, t);
        }
    }
    pub fn note(&mut self, space: i32, now: i64) {
        self.last.insert(space, now);
        self.last.retain(|_, t| now - *t < HOUR_MS);
    }
}

// ── the arrangement ─────────────────────────────────────────────────────────

/// What kind of app a window is, for where it goes (in this order: the
/// first takes the large place)
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Editor,
    Browser,
    Other,
    Terminal,
}

pub fn kind_of(app: &str, class: &str) -> Kind {
    let s = format!("{} {}", app.to_lowercase(), class.to_lowercase());
    let has = |l: &[&str]| s.split([' ', '.', '-', '_']).any(|w| l.contains(&w));
    if has(&["foot", "footclient", "kitty", "alacritty", "wezterm", "konsole", "terminal", "xterm", "ghostty", "terminator", "tilix", "ptyxis", "urxvt", "st", "rio", "warp"]) {
        Kind::Terminal
    } else if has(&["code", "codium", "vscodium", "zed", "sublime", "jetbrains", "idea", "pycharm", "clion", "goland", "webstorm", "rustrover", "neovide", "gvim", "emacs", "kate", "gedit", "texteditor", "mousepad", "geany", "lapce", "helix", "cursor", "windsurf"]) {
        Kind::Editor
    } else if has(&["firefox", "chromium", "chrome", "brave", "zen", "librewolf", "vivaldi", "epiphany", "opera", "floorp", "waterfox", "qutebrowser", "falkon", "midori", "web"]) {
        Kind::Browser
    } else {
        Kind::Other
    }
}

/// Where each window goes (in the order given), as fractions of the usable
/// area: the first by kind (editor, browser, other, terminal) large on the
/// left, the next on the right, a terminal at the bottom right. 1 to 4
/// windows (more: the first 4 by kind; the rest are left where they are).
pub fn arrange(kinds: &[Kind]) -> Vec<Option<[f64; 4]>> {
    let mut order: Vec<usize> = (0..kinds.len()).collect();
    order.sort_by_key(|i| kinds[*i]);
    order.truncate(4);
    let spots: Vec<[f64; 4]> = match order.len() {
        0 => vec![],
        1 => vec![[0.0, 0.0, 1.0, 1.0]],
        2 if kinds[order[1]] == Kind::Terminal => vec![[0.0, 0.0, 2.0 / 3.0, 1.0], [2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0]],
        2 => vec![[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 1.0]],
        3 => vec![[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 0.5], [0.5, 0.5, 0.5, 0.5]],
        _ => vec![[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 0.5], [0.5, 0.5, 0.25, 0.5], [0.75, 0.5, 0.25, 0.5]],
    };
    let mut out = vec![None; kinds.len()];
    for (k, i) in order.into_iter().enumerate() {
        out[i] = Some(spots[k]);
    }
    out
}

/// Whether the windows already sit where the plan puts them (each edge
/// within 4% of the area)
pub fn arranged_already(now: &[[f64; 4]], plan: &[Option<[f64; 4]>]) -> bool {
    now.len() == plan.len() && now.iter().zip(plan).all(|(n, p)| p.is_none_or(|p| (0..4).all(|i| (n[i] - p[i]).abs() < 0.04)))
}

// ── the service's half ──────────────────────────────────────────────────────

/// A started app whose window is waited for
#[derive(Clone, Debug)]
struct Pending {
    win: SavedWin,
    ws: i32,
    display: String,
    until: i64,
}

#[derive(Default)]
pub struct Layouts {
    learner: Learner,
    loaded: bool,
    limiter: Limiter,
    pending: Vec<Pending>,
    /// the set of displays layouts were last restored for (automatically)
    auto_last: Vec<String>,
}

fn learning_path() -> std::path::PathBuf {
    tessera_core::util::state_dir().join("layout-learning.json")
}

pub fn enabled(cfg: &Value) -> bool {
    cfg["workspaces"]["layoutSuggestions"].as_bool().unwrap_or(true)
}

/// Settings → Windows: Restore layouts when displays change
pub fn auto_enabled(cfg: &Value) -> bool {
    cfg["workspaces"]["autoRestoreLayouts"].as_bool().unwrap_or(false)
}

/// The monitor (raw j/monitors) a layout goes to: its display by identity
/// (another connector after docking), else by connector, else the one in front
fn monitor_for<'a>(f: &'a Fresh, l: &Layout) -> Option<&'a Value> {
    let by_key = if l.display_key.is_empty() {
        None
    } else {
        let mons = super::spaces::mons_of(f);
        mons.iter().find(|m| spacemap::key_in(m, &mons) == l.display_key).map(|m| m.name.clone())
    };
    by_key
        .and_then(|n| f.monitors.iter().find(|m| m["name"].as_str() == Some(n.as_str())))
        .or_else(|| f.monitors.iter().find(|m| m["name"].as_str() == Some(l.display.as_str())))
        .or_else(|| f.focused_monitor())
}

/// The windows a layout may take: not pinned, not the shell's, on a space
fn open_windows(h: &Host, f: &Fresh) -> Vec<Open> {
    f.clients
        .iter()
        .filter(|c| !c.pinned && !c.class.is_empty() && c.workspace.id != 0 && !c.workspace.name.starts_with("special:tessera"))
        .map(|c| Open { address: hx::addr(&c.address), app: app_of(h, &c.class), class: c.class.clone(), title: c.title.clone(), ws: c.workspace.id })
        .collect()
}

/// The entry id a window's class belongs to, else the class
fn app_of(h: &Host, class: &str) -> String {
    h.st.shell.get::<Entries>().and_then(|a| a.entry_for(class)).map(|e| e.id.clone()).unwrap_or_else(|| class.to_string())
}

/// An app's name as people know it ("Code", "Firefox")
fn name_of(h: &Host, app: &str, class: &str) -> String {
    let e = h.st.shell.get::<Entries>();
    e.and_then(|a| a.by_id(app).or_else(|| a.entry_for(class)))
        .map(|e| e.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| {
            let c = if class.is_empty() { app } else { class };
            let last = c.rsplit('.').next().unwrap_or(c);
            let mut ch = last.chars();
            ch.next().map(|f| f.to_uppercase().chain(ch).collect()).unwrap_or_default()
        })
}

/// The windows a space shows that a layout cares about: mapped, not
/// pinned, not hidden, not the shell's own; front-most first
fn space_windows<'a>(h: &Host, f: &'a Fresh, ws: i32) -> Vec<&'a Client> {
    let mut l: Vec<&Client> = f.clients.iter().filter(|c| c.workspace.id == ws && !c.hidden && !c.pinned && !c.class.is_empty() && !tessera_core::wm::own_window(&app_of(h, &c.class))).collect();
    l.sort_by_key(|c| c.focus_history_id);
    l
}

/// Every regular space's id
fn space_ids(f: &Fresh) -> Vec<i32> {
    f.workspaces.iter().filter_map(|w| w["id"].as_i64()).map(|i| i as i32).filter(|i| *i > 0).collect()
}

/// The monitor (raw j/monitors) a space is on
fn monitor_of_ws<'a>(f: &'a Fresh, ws: i32) -> Option<&'a Value> {
    let name = f.workspaces.iter().find(|w| w["id"].as_i64() == Some(ws as i64)).and_then(|w| w["monitor"].as_str());
    name.and_then(|n| f.monitors.iter().find(|m| m["name"].as_str() == Some(n)))
        .or_else(|| f.monitors.iter().find(|m| m["activeWorkspace"]["id"].as_i64() == Some(ws as i64)))
        .or_else(|| f.focused_monitor())
}

fn island(h: &mut Host, title: &str, subtitle: &str) {
    let color = tessera_core::theme::accent_hex("blue", h.st.shell.look.dark);
    h.ask("island.post", json!([{"kind": "custom", "key": "layouts", "icon": "layout", "title": title, "subtitle": subtitle, "color": color}, 3500]));
}

impl Layouts {
    fn load_learning(&mut self) {
        if !self.loaded {
            self.loaded = true;
            if let Ok(t) = std::fs::read_to_string(learning_path()) {
                self.learner.learned = serde_json::from_str(&t).unwrap_or_default();
                self.learner.prune();
            }
        }
    }
    fn store_learning(&self) {
        let text = serde_json::to_string(&self.learner.learned).unwrap_or_default();
        tessera_core::cfgfile::write_later(learning_path(), text.into_bytes());
    }

    /// Settings → Windows: Clear what was learned
    pub fn clear_learning(&mut self, h: &mut Host) {
        self.loaded = true;
        self.learner.clear();
        self.store_learning();
        island(h, "Learned apps cleared", "Layout suggestions start again from nothing");
    }

    // ── saving ──

    /// Save a space (the one in front when `ws` is 0) as a layout; an empty
    /// name: the apps' names (made unique). A layout of that name is replaced.
    pub fn save(io: &mut Io, name: String, ws: i32) {
        io.fetch_then(move |_wm, h, io, f| {
            let ws = if ws > 0 { ws } else { f.focused_ws() };
            let wins = space_windows(h, &f, ws);
            if wins.is_empty() {
                return island(h, "Nothing to save", "This space has no windows");
            }
            let Some(mon) = monitor_of_ws(&f, ws).cloned() else { return };
            let a = tiling::area(Some(&mon), tiling::gaps(h.cfg()).1);
            let input: Vec<CapIn> = wins.iter().map(|c| CapIn { app: app_of(h, &c.class), class: c.class.clone(), title: c.title.clone(), floating: c.floating, at: c.at, size: c.size }).collect();
            let auto = name.trim().is_empty();
            let want = if auto {
                let mut names: Vec<String> = Vec::new();
                for w in &input {
                    let n = name_of(h, &w.app, &w.class);
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
                names.truncate(3);
                joined(&names)
            } else {
                name.trim().chars().take(60).collect()
            };
            let mut layout = capture(&want, mon["name"].as_str().unwrap_or(""), tessera_core::util::now_ms(), &input, a);
            // (the displays connected now: the set it's restored for when docking)
            let mons = super::spaces::mons_of(&f);
            let sandbox = tessera_core::env::sandboxed();
            layout.monitors = spacemap::set_of(&mons);
            layout.screens = layout.monitors.iter().filter_map(|k| mons.iter().find(|m| spacemap::key_in(m, &mons) == *k)).map(|m| spacemap::label_of(m, sandbox)).collect();
            layout.display_key = mons.iter().find(|m| Some(m.name.as_str()) == mon["name"].as_str()).map(|m| spacemap::key_in(m, &mons)).unwrap_or_default();
            io.thread_then(
                move || {
                    let mut list = store::load();
                    let mut layout = layout;
                    if auto {
                        let taken: Vec<String> = list.iter().map(|l| l.name.clone()).collect();
                        layout.name = store::unique_name(&layout.name, &taken);
                    }
                    let name = layout.name.clone();
                    store::put(&mut list, layout);
                    store::store(&list).map(|_| name).map_err(|e| e.to_string())
                },
                |_wm, h, _io, r| match r {
                    Ok(name) => island(h, "Layout saved", &format!("“{name}” · restore it from the Overview or Search")),
                    Err(e) => island(h, "Couldn't save the layout", &e),
                },
            );
        });
    }

    pub fn delete(io: &mut Io, name: String) {
        io.thread_then(
            move || {
                let mut list = store::load();
                let n = list.len();
                list.retain(|l| !l.name.eq_ignore_ascii_case(name.trim()));
                n != list.len() && store::store(&list).is_ok()
            },
            |_wm, _h, _io, _gone| {},
        );
    }

    // ── restoring ──

    pub fn restore(io: &mut Io, name: String) {
        io.thread_then(move || (store::load(), hx::fetch()), move |wm, h, io, (list, f)| {
            let Some(l) = store::find(&list, &name).cloned() else {
                return island(h, "No such layout", &format!("“{name}” isn't saved"));
            };
            if f.monitors.is_empty() {
                return;
            }
            let here = monitor_for(&f, &l).and_then(|m| m["activeWorkspace"]["id"].as_i64()).unwrap_or(0) as i32;
            let plan = plan_restore(&l, &open_windows(h, &f), here);
            let used: Vec<String> = plan.matched.iter().map(|(_, a)| hx::key(a)).collect();
            let mut ids = space_ids(&f);
            let started = wm.layouts.apply(&wm.spaces, &mut wm.tiling, h, io, &l, &f, &plan, &used, true, &mut ids);
            let missing = plan.launch.len() - started;
            let sub = match (started, missing) {
                (0, 0) => "Windows moved into place".to_string(),
                (n, 0) => format!("Opening {n} app{}", if n == 1 { "" } else { "s" }),
                (_, m) => format!("{m} app{} not installed", if m == 1 { " is" } else { "s are" }),
            };
            island(h, &format!("Restored “{}”", l.name), &sub);
        });
    }

    /// The displays changed (spaces.rs, AUTO_SETTLE_MS after): with
    /// workspaces.autoRestoreLayouts on, the layouts saved for exactly these
    /// displays, one per display, arranging the windows already open (no app
    /// is started). Once per set: the same set again (a display that
    /// flickered off and on) restores nothing.
    pub fn tick_auto(io: &mut Io) {
        io.thread_then(move || (store::load(), hx::fetch()), move |wm, h, io, (list, f)| {
            let mons = super::spaces::mons_of(&f);
            if mons.is_empty() {
                return;
            }
            let set = spacemap::set_of(&mons);
            if wm.layouts.auto_last.is_empty() {
                wm.layouts.auto_last = wm.spaces.first_set.clone();
            }
            if set == wm.layouts.auto_last {
                return;
            }
            wm.layouts.auto_last = set.clone();
            if !auto_enabled(h.cfg()) {
                return;
            }
            let layouts = store::for_set(&list, &set);
            if layouts.is_empty() {
                return;
            }
            let here: Vec<i32> = layouts.iter().map(|l| monitor_for(&f, l).and_then(|m| m["activeWorkspace"]["id"].as_i64()).unwrap_or(0) as i32).collect();
            let plans = plan_many(&layouts, &open_windows(h, &f), &here);
            // (a window any of them takes doesn't count as in the way)
            let used: Vec<String> = plans.iter().flat_map(|p| p.matched.iter().map(|(_, a)| hx::key(a))).collect();
            let mut ids = space_ids(&f);
            let mut done: Vec<String> = Vec::new();
            for (l, p) in layouts.iter().zip(&plans) {
                // (none of its windows open: nothing to arrange, no empty space made)
                if p.matched.is_empty() {
                    continue;
                }
                wm.layouts.apply(&wm.spaces, &mut wm.tiling, h, io, l, &f, p, &used, false, &mut ids);
                done.push(format!("“{}”", l.name));
            }
            if !done.is_empty() {
                island(h, if done.len() == 1 { "Layout restored" } else { "Layouts restored" }, &format!("{} · for these displays", joined(&done)));
            }
        });
    }

    /// A planned layout onto its display: the matched windows moved to its
    /// space (the one shown when nothing else is on it, else a new one after
    /// the display's last; `ids`: the spaces in use, a new one added) and put
    /// in place; with `launch`, the missing apps started and waited for.
    /// `used`: the windows the restore takes (not in the way). The apps started.
    #[allow(clippy::too_many_arguments)]
    fn apply(&mut self, spaces: &super::spaces::Spaces, tile: &mut tiling::Tiling, h: &mut Host, _io: &mut Io, l: &Layout, f: &Fresh, plan: &RestorePlan, used: &[String], launch: bool, ids: &mut Vec<i32>) -> usize {
        let mon = monitor_for(f, l).cloned().unwrap_or(Value::Null);
        let display = mon["name"].as_str().unwrap_or("").to_string();
        let here = mon["activeWorkspace"]["id"].as_i64().unwrap_or(0) as i32;
        let others = space_windows(h, f, here).into_iter().filter(|c| !used.contains(&hx::key(&c.address))).count();
        let base = if spaces.bases.contains_key(&display) { spaces.base_of(&display) } else { spacemap::base_of_id(here.max(1)) };
        let (ws, new) = target_space(here, others, spacemap::after_last(base, ids));
        if new {
            ids.push(ws);
        }
        let focused = f.focused_monitor().and_then(|m| m["name"].as_str()).unwrap_or("") == display;
        if ws != here || !focused {
            hx::eval(format!("hl.dispatch(hl.dsp.focus({{ monitor = {} }}))\nhl.dispatch(hl.dsp.focus({{ workspace = {ws} }}))\n", hx::q(&display)));
        }
        let (gap_in, gap_out) = tiling::gaps(h.cfg());
        let a = tiling::area(Some(&mon), gap_out);
        for (i, addr) in &plan.matched {
            let Some(c) = f.client(addr).cloned() else { continue };
            if c.workspace.id != ws {
                hx::window_action(&c.address, "move", &[("workspace", ws.to_string()), ("follow", "false".into())]);
            }
            Self::put_in_place(tile, &c, &l.windows[*i], a, gap_in);
        }
        if !launch {
            return 0;
        }
        let now = tessera_core::util::now_ms();
        self.pending.retain(|p| p.until > now);
        let mut started = 0;
        for i in &plan.launch {
            let s = &l.windows[*i];
            let e = h.st.shell.get::<Entries>().and_then(|x| x.by_id(&s.app).or_else(|| x.entry_for(&s.class))).cloned();
            if let Some(e) = e {
                entries::launch(&e);
                started += 1;
                self.pending.push(Pending { win: s.clone(), ws, display: display.clone(), until: now + PENDING_MS });
            }
        }
        started
    }

    /// One window where its saved one sat: floating into its rect (the snap
    /// layout's own when it filled one), or tiled again
    fn put_in_place(tile: &mut tiling::Tiling, c: &Client, s: &SavedWin, a: Area, gap_in: f64) {
        if s.floating {
            let r = if s.tile.is_empty() { tiling::rect_of(s.rect, a, 0.0) } else { tiling::rect(&s.tile, a, gap_in).unwrap_or_else(|| tiling::rect_of(s.rect, a, 0.0)) };
            tile.place(c, r);
        } else if c.floating {
            hx::window_action(&c.address, "float", &[("action", hx::q("disable"))]);
        }
    }

    /// Spaces took other numbers: the apps still starting go to theirs, and
    /// what was suggested or counted for a space stays that space's
    pub fn renumbered(&mut self, pairs: &[(i32, i32)]) {
        for (from, to) in pairs {
            for p in self.pending.iter_mut().filter(|p| p.ws == *from) {
                p.ws = *to;
            }
            self.limiter.renumbered(*from, *to);
            self.learner.renumbered(*from, *to);
        }
    }

    /// Hyprland's openwindow (ADDRESS,WORKSPACE,CLASS,TITLE): a window a
    /// restored layout started goes into place
    pub fn window_opened(&mut self, io: &mut Io, data: &str) {
        if self.pending.is_empty() {
            return;
        }
        let p: Vec<&str> = data.splitn(4, ',').collect();
        let (Some(addr), Some(class)) = (p.first(), p.get(2)) else { return };
        let now = tessera_core::util::now_ms();
        self.pending.retain(|x| x.until > now);
        let Some(k) = self.pending.iter().position(|x| x.win.class.eq_ignore_ascii_case(class) || x.win.app.eq_ignore_ascii_case(class)) else { return };
        let pend = self.pending.remove(k);
        let addr = hx::addr(addr);
        io.fetch_then(move |wm, h, _io, f| {
            let Some(c) = f.client(&addr).cloned() else { return };
            if c.workspace.id != pend.ws {
                hx::window_action(&c.address, "move", &[("workspace", pend.ws.to_string()), ("follow", "false".into())]);
            }
            let mon = f.monitors.iter().find(|m| m["name"].as_str() == Some(pend.display.as_str())).or_else(|| f.focused_monitor()).cloned();
            let (gap_in, gap_out) = tiling::gaps(h.cfg());
            let a = tiling::area(mon.as_ref(), gap_out);
            Self::put_in_place(&mut wm.tiling, &c, &pend.win, a, gap_in);
        });
    }

    // ── arranging ──

    /// Arrange windows by kind (the space in front's 4 most recent when no
    /// addresses are given)
    pub fn arrange_smart(io: &mut Io, addresses: Vec<String>) {
        io.fetch_then(move |wm, h, _io, f| {
            let wins: Vec<Client> = if addresses.is_empty() {
                space_windows(h, &f, f.focused_ws()).into_iter().take(4).cloned().collect()
            } else {
                addresses.iter().filter_map(|a| f.client(a).cloned()).collect()
            };
            if wins.is_empty() {
                return;
            }
            let (gap_in, gap_out) = tiling::gaps(h.cfg());
            let kinds: Vec<Kind> = wins.iter().map(|c| kind_of(&app_of(h, &c.class), &c.class)).collect();
            let plan = arrange(&kinds);
            for (c, spot) in wins.iter().zip(plan) {
                let Some(spot) = spot else { continue };
                let a = tiling::area(tiling::monitor_of(&f, c), gap_out);
                wm.tiling.place(c, tiling::rect_of(spot, a, gap_in));
            }
        });
    }

    // ── suggestions ──

    /// Something opened or moved: look again once things settle
    pub fn event(&mut self, h: &Host, io: &mut Io, name: &str, data: &str) {
        if name == "openwindow" {
            self.window_opened(io, data);
        }
        if matches!(name, "openwindow" | "movewindowv2" | "workspacev2") && enabled(h.cfg()) {
            io.arm("layouts.check", 6000);
        }
    }

    /// The timer: learn what shares each space, then perhaps suggest
    pub fn tick_check(io: &mut Io) {
        io.fetch_then(|wm, h, _io, f| wm.layouts.check(h, &f));
    }

    fn check(&mut self, h: &mut Host, f: &Fresh) {
        if !enabled(h.cfg()) || h.state("locked").as_bool().unwrap_or(false) {
            return;
        }
        self.load_learning();
        let now = tessera_core::util::now_ms();
        let mut by_space: BTreeMap<i32, Vec<String>> = BTreeMap::new();
        for c in f.clients.iter().filter(|c| c.workspace.id > 0 && !c.hidden && !c.pinned && !c.class.is_empty()) {
            let app = app_of(h, &c.class);
            if !tessera_core::wm::own_window(&app) {
                by_space.entry(c.workspace.id).or_default().push(app);
            }
        }
        let mut changed = false;
        for (ws, apps) in &by_space {
            changed |= self.learner.observe(*ws, apps, now);
        }
        if changed {
            self.store_learning();
        }
        // the space in front: its windows, front-most first
        let ws = f.focused_ws();
        let wins = space_windows(h, f, ws);
        let apps: Vec<String> = wins.iter().map(|c| app_of(h, &c.class)).collect();
        let group = self.learner.often_together(&apps);
        if group.len() < 2 || !self.limiter.allow(ws, now) {
            return;
        }
        // (each app's front-most window)
        let picked: Vec<&Client> = group.iter().filter_map(|g| wins.iter().find(|c| app_of(h, &c.class) == *g).copied()).collect();
        if picked.len() < 2 || picked.iter().any(|c| c.fullscreen > 0) {
            return;
        }
        let Some(mon) = monitor_of_ws(f, ws) else { return };
        let a = tiling::area(Some(mon), tiling::gaps(h.cfg()).1);
        let kinds: Vec<Kind> = picked.iter().map(|c| kind_of(&app_of(h, &c.class), &c.class)).collect();
        let plan = arrange(&kinds);
        let now_at: Vec<[f64; 4]> = picked.iter().map(|c| fractions(c.at, c.size, a)).collect();
        if arranged_already(&now_at, &plan) {
            return;
        }
        self.limiter.note(ws, now);
        // (named in the order they'll sit: the large one first)
        let mut order: Vec<usize> = (0..picked.len()).collect();
        order.sort_by_key(|i| kinds[*i]);
        let names: Vec<String> = order.iter().map(|i| name_of(h, &app_of(h, &picked[*i].class), &picked[*i].class)).collect();
        let addrs: Vec<String> = picked.iter().map(|c| hx::addr(&c.address)).collect();
        let color = tessera_core::theme::accent_hex("blue", h.st.shell.look.dark);
        h.ask(
            "island.post",
            json!([{
                "kind": "custom", "key": "layouts:suggest", "icon": "layout", "color": color,
                // (29 Nov: short enough to show whole; the apps on one line under it)
                "title": format!("Arrange these {} apps?", names.len()),
                "subtitle": joined(&names),
                "action": "Arrange", "onAction": {"call": "tiling.suggestArrange", "args": [ws, addrs]},
                "action2": "Save as layout", "onAction2": {"call": "tiling.saveLayout", "args": ["", ws]},
                "more": [{"text": "Not now", "act": {"call": "tiling.suggestNo", "args": [ws]}}]
            }, 15000]),
        );
    }

    /// "Not now": nothing more for this space this hour (already noted when
    /// it was shown; noted again from now)
    pub fn suggest_no(&mut self, ws: i32) {
        self.limiter.note(ws, tessera_core::util::now_ms());
    }
}

/// The calls (`tiling.saveLayout` …) and `tiling` IPC functions this module
/// answers; false: not one of them
pub fn call(wm: &mut Wm, h: &mut Host, name: &str, a: &[Value]) -> bool {
    let s = |i: usize| a.get(i).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let n = |i: usize| a.get(i).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0.0) as i32;
    let mut io = wm.io.take();
    match name {
        "tiling.saveLayout" => Layouts::save(&mut io, s(0), n(1)),
        "tiling.restoreLayout" => Layouts::restore(&mut io, s(0)),
        "tiling.deleteLayout" => Layouts::delete(&mut io, s(0)),
        "tiling.arrange" if s(0) == "smart" => Layouts::arrange_smart(&mut io, Vec::new()),
        "tiling.suggestArrange" => {
            let list: Vec<String> = a.get(1).and_then(|v| v.as_array()).map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            Layouts::arrange_smart(&mut io, list);
            h.ask("island.dismiss", json!([]));
        }
        "tiling.suggestNo" => wm.layouts.suggest_no(n(0)),
        "tiling.clearLearning" => wm.layouts.clear_learning(h),
        _ => {
            wm.io.restore(io);
            return false;
        }
    }
    wm.io.restore(io);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Area = Area { x: 0.0, y: 30.0, w: 1000.0, h: 600.0 };

    fn cap(app: &str, floating: bool, at: (i32, i32), size: (i32, i32)) -> CapIn {
        CapIn { app: app.into(), class: app.into(), title: format!("{app} window"), floating, at, size }
    }
    fn open(addr: &str, app: &str, title: &str, ws: i32) -> Open {
        Open { address: addr.into(), app: app.into(), class: app.into(), title: title.into(), ws }
    }
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn what_is_kept_by_space_follows_its_number() {
        let mut l = Limiter::default();
        l.note(4, 1000);
        l.renumbered(4, 3);
        assert!(!l.allow(3, 2000) && l.allow(4, 2000));
        let mut n = Learner::default();
        let apps = ["a".to_string(), "b".to_string()];
        assert!(n.observe(4, &apps, 1000));
        n.renumbered(4, 3);
        assert!(!n.observe(3, &apps, 2000), "the same space, not counted twice");
    }

    #[test]
    fn capture_keeps_the_order_the_place_and_the_snap() {
        let wins = vec![cap("foot", true, (500, 330), (500, 300)), cap("code", true, (0, 30), (497, 600)), cap("firefox", false, (503, 30), (497, 297))];
        let l = capture("Work", "DP-1", 7, &wins, A);
        assert_eq!(l.windows.iter().map(|w| w.app.as_str()).collect::<Vec<_>>(), vec!["code", "foot", "firefox"]);
        assert_eq!(l.windows[0].tile, "left");
        assert_eq!(l.windows[1].tile, "bottomRight");
        assert_eq!(l.windows[2].tile, "topRight");
        assert!(!l.windows[2].floating);
        assert_eq!(l.windows[1].rect, [0.5, 0.5, 0.5, 0.5]);
        assert_eq!((l.name.as_str(), l.display.as_str(), l.saved), ("Work", "DP-1", 7));
        // (a rect off the area is clamped into it; a free one fills no snap)
        assert_eq!(fractions((-50, 0), (2000, 100), A)[0], 0.0);
        assert_eq!(fractions((-50, 0), (2000, 100), A)[2], 1.0);
        assert_eq!(tile_of([0.2, 0.2, 0.4, 0.4]), "");
    }

    #[test]
    fn restore_matches_titles_then_this_space_then_any_and_starts_the_rest() {
        let l = capture("Work", "DP-1", 0, &[cap("code", true, (0, 30), (500, 600)), cap("code", true, (500, 30), (500, 600)), cap("foot", true, (600, 30), (100, 100))], A);
        let mut l = l;
        l.windows[1].title = "notes.md".into();
        let o = vec![open("0xa", "code", "other", 2), open("0xb", "code", "something", 1), open("0xc", "code", "notes.md", 3)];
        let p = plan_restore(&l, &o, 1);
        // the titled one takes 0xc; the other code window prefers space 1's
        assert_eq!(p.matched, vec![(0, "0xb".to_string()), (1, "0xc".to_string())]);
        assert_eq!(p.launch, vec![2]);
        // a class match counts too (an app id that differs)
        let o2 = vec![Open { address: "0xd".into(), app: "org.codeberg.foot".into(), class: "FOOT".into(), title: String::new(), ws: 9 }];
        assert_eq!(plan_restore(&l, &o2, 1).matched, vec![(2, "0xd".to_string())]);
        assert_eq!(plan_restore(&l, &o2, 1).launch, vec![0, 1]);
    }

    #[test]
    fn several_layouts_never_take_the_same_window() {
        let a = capture("Desk", "DP-1", 0, &[cap("code", true, (0, 30), (500, 600)), cap("foot", true, (500, 30), (500, 600))], A);
        let b = capture("Side", "eDP-1", 0, &[cap("foot", true, (0, 30), (500, 600)), cap("firefox", true, (500, 30), (500, 600))], A);
        // one foot window: the first layout's; the second's foot has none
        let o = vec![open("0x1", "foot", "", 1), open("0x2", "code", "", 101), open("0x3", "firefox", "", 1)];
        let p = plan_many(&[a.clone(), b.clone()], &o, &[101, 1]);
        assert_eq!(p[0].matched, vec![(0, "0x2".to_string()), (1, "0x1".to_string())]);
        assert_eq!(p[1].matched, vec![(1, "0x3".to_string())]);
        assert_eq!(p[1].launch, vec![0]);
        // two foot windows: one each, the one on a layout's own space first
        let o2 = vec![open("0x1", "foot", "", 101), open("0x4", "foot", "", 1)];
        let p2 = plan_many(&[b, a], &o2, &[1, 101]);
        assert_eq!(p2[0].matched, vec![(0, "0x4".to_string())]);
        assert_eq!(p2[1].matched, vec![(1, "0x1".to_string())]);
        // nothing open: nothing matched (docking makes no empty space for it)
        assert!(plan_many(&[capture("X", "DP-1", 0, &[cap("gimp", true, (0, 30), (10, 10))], A)], &[], &[1])[0].matched.is_empty());
    }

    #[test]
    fn a_layout_goes_to_the_space_you_are_on_only_when_it_is_empty() {
        assert_eq!(target_space(3, 0, 5), (3, false));
        assert_eq!(target_space(3, 1, 5), (5, true));
        assert_eq!(target_space(0, 0, 5), (5, true));
    }

    #[test]
    fn learning_counts_a_pair_once_per_space_per_session() {
        let mut l = Learner::default();
        let apps = s(&["code", "firefox", "foot"]);
        assert!(l.observe(1, &apps, 0));
        assert!(!l.observe(1, &apps, 60_000));
        assert_eq!(l.count("firefox", "code"), 1);
        // another space counts at once; the same one after the session
        assert!(l.observe(2, &apps, 60_000));
        assert!(l.observe(1, &apps, SESSION_MS + 1));
        assert_eq!(l.count("code", "foot"), 3);
        // one app alone, or the same twice, is no pair
        assert!(!l.observe(3, &s(&["code", "code"]), 0));
        l.clear();
        assert_eq!(l.count("code", "foot"), 0);
    }

    #[test]
    fn apps_are_suggested_only_past_the_threshold() {
        let mut l = Learner::default();
        let three = s(&["code", "firefox", "foot"]);
        for i in 0..(THRESHOLD as i64 - 1) {
            l.observe(1, &three, i * SESSION_MS);
        }
        assert!(l.often_together(&three).is_empty());
        l.observe(1, &three, 10 * SESSION_MS);
        assert_eq!(l.often_together(&three), three);
        // a fourth app seen with only one of them stays out of the group
        for i in 0..5 {
            l.observe(1, &s(&["code", "gimp"]), (20 + i) * SESSION_MS);
        }
        assert_eq!(l.often_together(&s(&["gimp", "code", "firefox", "foot"])), three);
        // (the largest group wins; a pair alone when that's all there is)
        assert_eq!(l.often_together(&s(&["gimp", "code"])), s(&["gimp", "code"]));
        assert!(l.often_together(&s(&["gimp", "foot"])).is_empty());
    }

    #[test]
    fn learning_stays_small() {
        let mut l = Learner::default();
        l.observe(0, &s(&["a0", "b0"]), 0);
        l.observe(0, &s(&["a0", "b0"]), SESSION_MS);
        for i in 1..200 {
            l.observe(i, &[format!("a{i}"), format!("b{i}")], SESSION_MS);
        }
        assert_eq!(l.learned.pairs.len(), MAX_PAIRS);
        // (the pair seen twice is kept)
        assert_eq!(l.count("a0", "b0"), 2);
        let text = serde_json::to_string(&l.learned).unwrap();
        assert!(text.len() < 4096, "{}", text.len());
    }

    #[test]
    fn one_suggestion_per_space_per_hour() {
        let mut r = Limiter::default();
        assert!(r.allow(1, 0));
        r.note(1, 0);
        assert!(!r.allow(1, 1000));
        assert!(!r.allow(1, HOUR_MS - 1));
        assert!(r.allow(2, 1000));
        assert!(r.allow(1, HOUR_MS));
    }

    #[test]
    fn kinds_by_app() {
        assert_eq!(kind_of("code", "Code"), Kind::Editor);
        assert_eq!(kind_of("dev.zed.Zed", "dev.zed.Zed"), Kind::Editor);
        assert_eq!(kind_of("firefox", "firefox"), Kind::Browser);
        assert_eq!(kind_of("org.codeberg.dnkl.foot", "foot"), Kind::Terminal);
        assert_eq!(kind_of("com.mitchellh.ghostty", "com.mitchellh.ghostty"), Kind::Terminal);
        assert_eq!(kind_of("org.gnome.Nautilus", "org.gnome.Nautilus"), Kind::Other);
        // ("st" is a word of its own, not a part of one)
        assert_eq!(kind_of("steam", "steam"), Kind::Other);
    }

    #[test]
    fn the_arrangement_for_two_to_four_windows() {
        use Kind::*;
        let half_l = [0.0, 0.0, 0.5, 1.0];
        // 2: halves; a terminal beside takes a third
        assert_eq!(arrange(&[Browser, Editor]), vec![Some([0.5, 0.0, 0.5, 1.0]), Some(half_l)]);
        assert_eq!(arrange(&[Terminal, Editor]), vec![Some([2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0]), Some([0.0, 0.0, 2.0 / 3.0, 1.0])]);
        // 3: editor large left, browser right, terminal bottom right
        assert_eq!(arrange(&[Terminal, Browser, Editor]), vec![Some([0.5, 0.5, 0.5, 0.5]), Some([0.5, 0.0, 0.5, 0.5]), Some(half_l)]);
        // 4: the bottom right shared, the terminal last
        let p = arrange(&[Other, Terminal, Editor, Browser]);
        assert_eq!(p[2], Some(half_l));
        assert_eq!(p[3], Some([0.5, 0.0, 0.5, 0.5]));
        assert_eq!(p[0], Some([0.5, 0.5, 0.25, 0.5]));
        assert_eq!(p[1], Some([0.75, 0.5, 0.25, 0.5]));
        // more than 4: the fifth stays where it is; one alone fills
        assert_eq!(arrange(&[Other, Other, Other, Other, Terminal])[4], None);
        assert_eq!(arrange(&[Other]), vec![Some([0.0, 0.0, 1.0, 1.0])]);
        // the spots tile the area without overlapping
        for n in 1..=4 {
            let p: Vec<[f64; 4]> = arrange(&vec![Other; n]).into_iter().flatten().collect();
            let total: f64 = p.iter().map(|r| r[2] * r[3]).sum();
            assert!((total - 1.0).abs() < 1e-9, "{n}: {total}");
        }
    }

    #[test]
    fn already_arranged_windows_are_not_suggested_again() {
        let plan = arrange(&[Kind::Editor, Kind::Browser]);
        assert!(arranged_already(&[[0.0, 0.0, 0.49, 1.0], [0.51, 0.0, 0.49, 1.0]], &plan));
        assert!(!arranged_already(&[[0.1, 0.1, 0.5, 0.5], [0.51, 0.0, 0.49, 1.0]], &plan));
    }

    #[test]
    fn names_join_as_a_sentence() {
        assert_eq!(joined(&s(&["Code"])), "Code");
        assert_eq!(joined(&s(&["Code", "Firefox"])), "Code and Firefox");
        assert_eq!(joined(&s(&["Code", "Firefox", "Terminal"])), "Code, Firefox and Terminal");
    }
}
