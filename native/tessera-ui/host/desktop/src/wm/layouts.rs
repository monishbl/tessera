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
//!   (24 Dec) What made restoring miss in practice: a started app's window
//!   was matched by the class it opened with against the one it had when
//!   saved, and the first window won, a splash or a dialog too (`claims`, a
//!   second look, a last one); the space kept its number while the spaces
//!   closed up, so a late window made a space of its own (`renumbered`);
//!   tiled windows were never put in their order (`swaps`); dialogs were
//!   saved as windows of the app, which was then started twice.
//! - **Learned setups** are wm/setups.rs'; they come back through `bring`.
//!   (The island's "Arrange these apps?" and its pair counting went 24 Dec.)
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
//! The planning is pure (capture, plan_restore, plan_many, claims, swaps,
//! arrange) and tested below; `Layouts` runs it with Hyprland's lists.

use super::hx::{self, Fresh};
use super::spacemap;
use super::tiling::{self, Area};
use super::{Io, Wm};
use serde_json::{json, Value};
use tessera_core::host::Host;
use tessera_core::services::apps::{self as entries, Apps as Entries};
use tessera_core::services::clients::Client;
use tessera_core::wm::layouts::{self as store, Layout, SavedWin};
use tessera_core::wm::setups as learned;

/// A started app's window is waited for this long
const PENDING_MS: i64 = 45_000;
/// A window that wasn't one waited for is looked at again after this (its
/// class set late)
const LATE_MS: u64 = 1200;
/// Tiled windows are put in order this long after one arrives
const ORDER_MS: u64 = 600;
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
    /// the class it opened with
    pub initial: String,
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

/// A window as it's kept. Its opening class only when that's another.
pub fn saved(w: &CapIn, a: Area) -> SavedWin {
    let rect = fractions(w.at, w.size, a);
    let initial = if w.initial.eq_ignore_ascii_case(&w.class) { String::new() } else { w.initial.clone() };
    SavedWin { app: w.app.clone(), class: w.class.clone(), initial, title: w.title.clone(), floating: w.floating, rect, tile: tile_of(rect) }
}

/// A space's windows as a layout: left to right, then top to bottom
pub fn capture(name: &str, display: &str, now: i64, wins: &[CapIn], a: Area) -> Layout {
    let mut list: Vec<&CapIn> = wins.iter().collect();
    list.sort_by_key(|w| (w.at.0, w.at.1));
    let windows = list
        .into_iter()
        .map(|w| saved(w, a))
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
    pub initial: String,
    pub title: String,
    pub ws: i32,
    pub floating: bool,
    /// its place, fractions of its display's usable area
    pub rect: [f64; 4],
    /// a dialog or a picker, by its class and title
    pub dialog: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestorePlan {
    /// (the saved window's index, the open window that takes its place)
    pub matched: Vec<(usize, String)>,
    /// the saved windows whose app has to be started
    pub launch: Vec<usize>,
}

/// The same app: its entry, else a class it has or opened with (a class many
/// programs share says nothing of an app known by its entry)
fn same_app(s: &SavedWin, o: &Open) -> bool {
    let same = |a: &str, b: &str| !a.is_empty() && a.eq_ignore_ascii_case(b) && (!learned::generic(a) || learned::generic(&s.app));
    same(&s.app, &o.app) || [&s.class, &s.initial].iter().any(|a| same(a, &o.class) || same(a, &o.initial))
}

/// Which of the windows waited for a newly opened one is. A dialog is none;
/// a splash (`setups::passing`) isn't either, unless it's the `last` look and
/// nothing better came. `floats`: new windows float.
pub fn claims(waiting: &[SavedWin], o: &Open, floats: bool, last: bool) -> Option<usize> {
    if o.dialog {
        return None;
    }
    waiting.iter().position(|s| same_app(s, o) && (last || !learned::passing(o.floating, floats, o.rect, Some(s.floating), s.floating.then_some(s.rect))))
}

/// Tiled windows into the order they were saved in, as swaps of two:
/// (address, place) now and as wanted; left to right, then top to bottom
pub fn swaps(now: &[(String, [f64; 4])], want: &[(String, [f64; 4])]) -> Vec<(String, String)> {
    let order = |l: &[(String, [f64; 4])], among: &[(String, [f64; 4])]| -> Vec<String> {
        let mut v: Vec<&(String, [f64; 4])> = l.iter().filter(|(a, _)| among.iter().any(|(b, _)| a == b)).collect();
        v.sort_by_key(|(_, r)| ((r[0] * 20.0).round() as i64, (r[1] * 20.0).round() as i64));
        v.into_iter().map(|(a, _)| a.clone()).collect()
    };
    let (mut cur, to) = (order(now, want), order(want, now));
    let mut out = Vec::new();
    for k in 0..to.len().min(cur.len()) {
        if cur[k] != to[k] {
            let Some(j) = cur.iter().position(|a| *a == to[k]) else { continue };
            out.push((to[k].clone(), cur[k].clone()));
            cur.swap(k, j);
        }
    }
    out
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
                    && !o.dialog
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
/// (its windows that the layout takes don't count), else the one its windows
/// already share (`together`), else a new one after the display's last.
/// (space, whether it's new)
pub fn target_space(here: i32, others_here: usize, together: Option<i32>, after_last: i32) -> (i32, bool) {
    match together {
        _ if here > 0 && others_here == 0 => (here, false),
        Some(id) => (id, false),
        None => (after_last, true),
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

// ── the service's half ──────────────────────────────────────────────────────

/// A started app whose window is waited for
#[derive(Clone, Debug)]
struct Pending {
    win: SavedWin,
    ws: i32,
    display: String,
    until: i64,
    /// the windows open before it was started (never its window)
    had: Vec<String>,
}

/// The tiled windows put on a space, for their order: (address key, place)
#[derive(Clone, Debug)]
struct Order {
    ws: i32,
    want: Vec<(String, [f64; 4])>,
    until: i64,
}

#[derive(Default)]
pub struct Layouts {
    pending: Vec<Pending>,
    orders: Vec<Order>,
    /// the windows put in place lately (setups.rs leaves them alone)
    took: Vec<String>,
    /// the set of displays layouts were last restored for (automatically)
    auto_last: Vec<String>,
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

/// A window as the planning takes it
fn open_of(h: &Host, f: &Fresh, c: &Client) -> Open {
    let app = app_of_client(h, c);
    let a = tiling::area(tiling::monitor_of(f, c), tiling::gaps(h.cfg()).1);
    Open {
        address: hx::addr(&c.address),
        dialog: dialog(c, &app),
        app,
        class: c.class.clone(),
        initial: c.initial_class.clone(),
        title: c.title.clone(),
        ws: c.workspace.id,
        floating: c.floating,
        rect: fractions(c.at, c.size, a),
    }
}

/// The windows a layout may take: not pinned, not the shell's, on a space
/// (minimized or put aside by Show Desktop too: it comes back)
fn open_windows(h: &Host, f: &Fresh) -> Vec<Open> {
    f.clients
        .iter()
        .filter(|c| !c.pinned && !(c.class.is_empty() && c.initial_class.is_empty()) && c.workspace.id != 0 && (!c.workspace.name.starts_with("special:tessera") || c.aside()))
        .map(|c| open_of(h, f, c))
        .collect()
}

/// A dialog, a picker, a password prompt or the shell's own window, by its
/// class and title (reopen.rs' list)
pub(super) fn dialog(c: &Client, app: &str) -> bool {
    let s = super::reopen::Seen {
        class: c.class.clone(),
        initial_class: c.initial_class.clone(),
        title: c.title.clone(),
        initial_title: c.initial_title.clone(),
        workspace_name: c.workspace.name.clone(),
        ..Default::default()
    };
    !super::reopen::worth_keeping(&s, Some(app).filter(|a| !a.is_empty()))
}

/// New windows float (Settings → Windows)
pub(super) fn floats(cfg: &Value) -> bool {
    cfg["windowRules"]["defaultLayout"].as_str().unwrap_or("tiled") == "floating"
}

/// The entry id of a window's app, by its class, else by the one it opened
/// with; else the class
pub(super) fn app_of_client(h: &Host, c: &Client) -> String {
    let apps = h.st.shell.get::<Entries>();
    let class = if c.class.is_empty() { &c.initial_class } else { &c.class };
    apps.and_then(|a| a.entry_for(&c.class).or_else(|| a.entry_for(&c.initial_class))).map(|e| e.id.clone()).unwrap_or_else(|| class.clone())
}

pub(super) fn cap_of(h: &Host, c: &Client) -> CapIn {
    CapIn { app: app_of_client(h, c), class: c.class.clone(), initial: c.initial_class.clone(), title: c.title.clone(), floating: c.floating, at: c.at, size: c.size }
}

/// The entry id a window's class belongs to, else the class
pub(super) fn app_of(h: &Host, class: &str) -> String {
    h.st.shell.get::<Entries>().and_then(|a| a.entry_for(class)).map(|e| e.id.clone()).unwrap_or_else(|| class.to_string())
}

/// An app's name as people know it ("Code", "Firefox")
pub(super) fn name_of(h: &Host, app: &str, class: &str) -> String {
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
pub(super) fn space_windows<'a>(h: &Host, f: &'a Fresh, ws: i32) -> Vec<&'a Client> {
    let mut l: Vec<&Client> = f.clients.iter().filter(|c| c.workspace.id == ws && !c.hidden && !c.pinned && !c.class.is_empty() && !tessera_core::wm::own_window(&app_of(h, &c.class))).collect();
    l.sort_by_key(|c| c.focus_history_id);
    l
}

/// Every regular space's id
pub(super) fn space_ids(f: &Fresh) -> Vec<i32> {
    f.workspaces.iter().filter_map(|w| w["id"].as_i64()).map(|i| i as i32).filter(|i| *i > 0).collect()
}

/// The monitor (raw j/monitors) a space is on
pub(super) fn monitor_of_ws<'a>(f: &'a Fresh, ws: i32) -> Option<&'a Value> {
    let name = f.workspaces.iter().find(|w| w["id"].as_i64() == Some(ws as i64)).and_then(|w| w["monitor"].as_str());
    name.and_then(|n| f.monitors.iter().find(|m| m["name"].as_str() == Some(n)))
        .or_else(|| f.monitors.iter().find(|m| m["activeWorkspace"]["id"].as_i64() == Some(ws as i64)))
        .or_else(|| f.focused_monitor())
}

pub(super) fn island(h: &mut Host, title: &str, subtitle: &str) {
    let color = tessera_core::theme::accent_hex("blue", h.st.shell.look.dark);
    h.ask("island.post", json!([{"kind": "custom", "key": "layouts", "icon": "layout", "title": title, "subtitle": subtitle, "color": color}, 3500]));
}

/// Two tiled windows change places
fn swap(a: &str, b: &str) {
    hx::window_action(a, "swap", &[("target", hx::q(&format!("address:{}", hx::addr(b))))]);
}

/// Two windows side by side, saved side by side: the left one and the place
/// it had, when its width is another now
pub fn split(now: &[(String, [f64; 4])], want: &[(String, [f64; 4])]) -> Option<(String, [f64; 4])> {
    let beside = |l: &[(String, [f64; 4])]| l.len() == 2 && (l[0].1[0] - l[1].1[0]).abs() > 0.15 && l.iter().all(|(_, r)| r[3] > 0.9);
    if !beside(now) || !beside(want) || !now.iter().all(|(a, _)| want.iter().any(|(b, _)| a == b)) {
        return None;
    }
    let left = |l: &[(String, [f64; 4])]| if l[0].1[0] < l[1].1[0] { l[0].clone() } else { l[1].clone() };
    let w = left(want);
    ((left(now).1[2] - w.1[2]).abs() > 0.04).then_some(w)
}

/// The window in the way of `k` sitting at `rect`: the tiled one whose
/// middle is nearest that place's, when `k`'s own isn't
pub fn on_side(now: &[(String, [f64; 4])], k: &str, rect: [f64; 4]) -> Option<String> {
    let mid = |r: [f64; 4]| (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    let (x, y) = mid(rect);
    let far = |r: [f64; 4]| (mid(r).0 - x).hypot(mid(r).1 - y);
    let own = now.iter().find(|(a, _)| a == k).map(|(_, r)| far(*r))?;
    now.iter().filter(|(a, _)| a != k).map(|(a, r)| (a, far(*r))).filter(|(_, d)| *d + 0.1 < own).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(a, _)| a.clone())
}

impl Layouts {
    // ── saving ──

    /// Save a space (the one in front when `ws` is 0) as a layout; an empty
    /// name: the apps' names (made unique). A layout of that name is replaced.
    pub fn save(io: &mut Io, name: String, ws: i32) {
        io.fetch_then(move |_wm, h, io, f| {
            let ws = if ws > 0 { ws } else { f.focused_ws() };
            // (an app's dialogs aren't windows of its own: restoring started the app for each)
            let wins: Vec<&Client> = space_windows(h, &f, ws).into_iter().filter(|c| !dialog(c, &app_of_client(h, c))).collect();
            if wins.is_empty() {
                return island(h, "Nothing to save", "This space has no windows");
            }
            let Some(mon) = monitor_of_ws(&f, ws).cloned() else { return };
            let a = tiling::area(Some(&mon), tiling::gaps(h.cfg()).1);
            let input: Vec<CapIn> = wins.iter().map(|c| cap_of(h, c)).collect();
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
            Self::keep(io, layout, auto);
        });
    }

    /// A layout into the file; `unique`: another of that name stays, this one
    /// is "… 2"
    pub fn keep(io: &mut Io, layout: Layout, unique: bool) {
        io.thread_then(
            move || {
                let mut list = store::load();
                let mut layout = layout;
                if unique {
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
            let title = format!("Restored “{}”", l.name);
            wm.layouts.bring(&wm.spaces, &mut wm.tiling, h, io, &l, &f, &title);
        });
    }

    /// A layout that isn't saved (a learned setup), by its apps' names
    pub fn restore_this(io: &mut Io, l: Layout) {
        io.fetch_then(move |wm, h, io, f| {
            let title = l.name.clone();
            wm.layouts.bring(&wm.spaces, &mut wm.tiling, h, io, &l, &f, &title);
        });
    }

    /// The open windows into place, the missing apps started
    #[allow(clippy::too_many_arguments)]
    fn bring(&mut self, spaces: &super::spaces::Spaces, tile: &mut tiling::Tiling, h: &mut Host, io: &mut Io, l: &Layout, f: &Fresh, title: &str) {
        if f.monitors.is_empty() {
            return;
        }
        let here = monitor_for(f, l).and_then(|m| m["activeWorkspace"]["id"].as_i64()).unwrap_or(0) as i32;
        let plan = plan_restore(l, &open_windows(h, f), here);
        let used: Vec<String> = plan.matched.iter().map(|(_, a)| hx::key(a)).collect();
        let mut ids = space_ids(f);
        let started = self.apply(spaces, tile, h, io, l, f, &plan, &used, true, &mut ids);
        let missing = plan.launch.len() - started;
        let sub = match (started, missing) {
            (0, 0) => "Windows moved into place".to_string(),
            (n, 0) => format!("Opening {n} app{}", if n == 1 { "" } else { "s" }),
            (_, m) => format!("{m} app{} not installed", if m == 1 { " is" } else { "s are" }),
        };
        island(h, title, &sub);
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
    fn apply(&mut self, spaces: &super::spaces::Spaces, tile: &mut tiling::Tiling, h: &mut Host, io: &mut Io, l: &Layout, f: &Fresh, plan: &RestorePlan, used: &[String], launch: bool, ids: &mut Vec<i32>) -> usize {
        let mon = monitor_for(f, l).cloned().unwrap_or(Value::Null);
        let display = mon["name"].as_str().unwrap_or("").to_string();
        let here = mon["activeWorkspace"]["id"].as_i64().unwrap_or(0) as i32;
        let others_on = |ws: i32| space_windows(h, f, ws).into_iter().filter(|c| !used.contains(&hx::key(&c.address))).count();
        // (its windows share a space of their own on that display already: there)
        let mut on: Vec<i32> = plan.matched.iter().filter_map(|(_, a)| f.client(a)).map(|c| c.workspace.id).collect();
        on.sort();
        on.dedup();
        let on_display = |ws: i32| monitor_of_ws(f, ws).and_then(|m| m["name"].as_str()) == Some(display.as_str());
        let together = match on.as_slice() {
            [ws] if *ws > 0 && on_display(*ws) && others_on(*ws) == 0 => Some(*ws),
            _ => None,
        };
        let others = others_on(here);
        let base = if spaces.bases.contains_key(&display) { spaces.base_of(&display) } else { spacemap::base_of_id(here.max(1)) };
        let (ws, new) = target_space(here, others, together, spacemap::after_last(base, ids));
        if new {
            ids.push(ws);
        }
        let focused = f.focused_monitor().and_then(|m| m["name"].as_str()).unwrap_or("") == display;
        if ws != here || !focused {
            hx::eval(format!("hl.dispatch(hl.dsp.focus({{ monitor = {} }}))\nhl.dispatch(hl.dsp.focus({{ workspace = {ws} }}))\n", hx::q(&display)));
        }
        let (gap_in, gap_out) = tiling::gaps(h.cfg());
        let a = tiling::area(Some(&mon), gap_out);
        let now = tessera_core::util::now_ms();
        for (i, addr) in &plan.matched {
            let Some(c) = f.client(addr).cloned() else { continue };
            if c.workspace.id != ws {
                hx::window_action(&c.address, "move", &[("workspace", ws.to_string()), ("follow", "false".into())]);
            }
            Self::put_in_place(tile, &c, &l.windows[*i], a, gap_in);
            self.arrived(io, &c, &l.windows[*i], ws, now);
        }
        if !launch {
            return 0;
        }
        self.pending.retain(|p| p.until > now);
        let had: Vec<String> = f.clients.iter().map(|c| hx::key(&c.address)).collect();
        let mut started = 0;
        for i in &plan.launch {
            let s = &l.windows[*i];
            let e = h.st.shell.get::<Entries>().and_then(|x| x.by_id(&s.app).or_else(|| x.entry_for(&s.class))).cloned();
            if let Some(e) = e {
                entries::launch(&e);
                started += 1;
                self.pending.push(Pending { win: s.clone(), ws, display: display.clone(), until: now + PENDING_MS, had: had.clone() });
            }
        }
        if started > 0 {
            io.arm("layouts.last", PENDING_MS as u64);
        }
        started
    }

    /// One window where its saved one sat: floating into its rect (the snap
    /// layout's own when it filled one), or tiled again
    pub(super) fn put_in_place(tile: &mut tiling::Tiling, c: &Client, s: &SavedWin, a: Area, gap_in: f64) {
        if s.floating {
            let r = if s.tile.is_empty() { tiling::rect_of(s.rect, a, 0.0) } else { tiling::rect(&s.tile, a, gap_in).unwrap_or_else(|| tiling::rect_of(s.rect, a, 0.0)) };
            tile.place(c, r);
        } else if c.floating {
            hx::window_action(&c.address, "float", &[("action", hx::q("disable"))]);
        }
    }

    /// A window of a layout is on its space: remembered, and the tiled ones
    /// put in order once Hyprland has laid them out
    fn arrived(&mut self, io: &mut Io, c: &Client, s: &SavedWin, ws: i32, now: i64) {
        let k = hx::key(&c.address);
        self.took.retain(|x| *x != k);
        self.took.push(k.clone());
        if self.took.len() > 40 {
            self.took.remove(0);
        }
        self.orders.retain(|o| o.until > now);
        if s.floating {
            return;
        }
        let until = now + PENDING_MS + 5000;
        match self.orders.iter_mut().find(|o| o.ws == ws) {
            Some(o) => {
                o.want.retain(|(x, _)| *x != k);
                o.want.push((k, s.rect));
                o.until = until;
            }
            None => self.orders.push(Order { ws, want: vec![(k, s.rect)], until }),
        }
        io.arm("layouts.order", ORDER_MS);
    }

    /// Whether a window is a layout's, or may be one it waits for
    pub fn has(&self, h: &Host, c: &Client) -> bool {
        let k = hx::key(&c.address);
        if self.took.contains(&k) {
            return true;
        }
        let now = tessera_core::util::now_ms();
        let o = Open { app: app_of_client(h, c), class: c.class.clone(), initial: c.initial_class.clone(), ..Default::default() };
        self.pending.iter().any(|p| p.until > now && !p.had.contains(&k) && same_app(&p.win, &o))
    }

    /// Spaces took other numbers, (from, to) in order: what's waited for
    /// still goes to the same space
    pub fn renumbered(&mut self, pairs: &[(i32, i32)]) {
        for (from, to) in pairs {
            self.pending.iter_mut().filter(|p| p.ws == *from).for_each(|p| p.ws = *to);
            self.orders.iter_mut().filter(|o| o.ws == *from).for_each(|o| o.ws = *to);
        }
    }

    /// Hyprland's openwindow (ADDRESS,WORKSPACE,CLASS,TITLE): a window a
    /// restored layout started goes into place
    pub fn window_opened(&mut self, io: &mut Io, data: &str) {
        if self.pending.is_empty() {
            return;
        }
        let Some(addr) = data.split(',').next().map(hx::key).filter(|a| !a.is_empty()) else { return };
        io.fetch_then(move |wm, h, io, f| wm.layouts.claim(&mut wm.tiling, h, io, &f, Some(addr.as_str()), false));
        io.arm("layouts.late", LATE_MS);
    }

    /// The windows opened since, looked at again; `last`: the wait is over
    pub fn tick_late(&mut self, io: &mut Io, last: bool) {
        if !self.pending.is_empty() {
            io.fetch_then(move |wm, h, io, f| wm.layouts.claim(&mut wm.tiling, h, io, &f, None, last));
        }
    }

    fn claim(&mut self, tile: &mut tiling::Tiling, h: &mut Host, io: &mut Io, f: &Fresh, only: Option<&str>, last: bool) {
        let now = tessera_core::util::now_ms();
        if !last {
            self.pending.retain(|x| x.until > now);
        }
        let free = floats(h.cfg());
        let mut list: Vec<&Client> = f.clients.iter().filter(|c| only.is_none_or(|a| hx::key(&c.address) == a)).collect();
        // (the largest first: the app's own window before what came with it)
        list.sort_by_key(|c| std::cmp::Reverse(c.size.0 as i64 * c.size.1 as i64));
        for c in list {
            let k = hx::key(&c.address);
            if self.took.contains(&k) || c.pinned {
                continue;
            }
            let at: Vec<usize> = (0..self.pending.len()).filter(|i| !self.pending[*i].had.contains(&k)).collect();
            let waiting: Vec<SavedWin> = at.iter().map(|i| self.pending[*i].win.clone()).collect();
            let Some(i) = claims(&waiting, &open_of(h, f, c), free, last) else { continue };
            let p = self.pending.remove(at[i]);
            if c.workspace.id != p.ws {
                hx::window_action(&c.address, "move", &[("workspace", p.ws.to_string()), ("follow", "false".into())]);
            }
            let mon = f.monitors.iter().find(|m| m["name"].as_str() == Some(p.display.as_str())).or_else(|| f.focused_monitor());
            let (gap_in, gap_out) = tiling::gaps(h.cfg());
            Self::put_in_place(tile, c, &p.win, tiling::area(mon, gap_out), gap_in);
            self.arrived(io, c, &p.win, p.ws, now);
        }
        if last {
            self.pending.retain(|x| x.until > now);
        }
    }

    /// Hyprland has laid the tiled windows out: into their saved order, and
    /// two side by side to their saved widths
    pub fn tick_order(io: &mut Io) {
        io.fetch_then(|wm, h, _io, f| {
            let gap_out = tiling::gaps(h.cfg()).1;
            for o in &wm.layouts.orders {
                let Some(mon) = monitor_of_ws(&f, o.ws) else { continue };
                let a = tiling::area(Some(mon), gap_out);
                let now: Vec<(String, [f64; 4])> = f.clients.iter().filter(|c| c.workspace.id == o.ws && !c.floating && !c.hidden && c.fullscreen == 0).map(|c| (hx::key(&c.address), fractions(c.at, c.size, a))).collect();
                for (x, y) in swaps(&now, &o.want) {
                    swap(&x, &y);
                }
                if let Some((k, rect)) = split(&now, &o.want) {
                    let r = tiling::rect_of(rect, a, 0.0);
                    hx::window_action(&k, "resize", &[("x", r.w.to_string()), ("y", r.h.to_string())]);
                }
            }
        });
    }

    /// One app's window among the tiled ones on its space (setups.rs): on
    /// the side it's usually on, by changing places with the one there
    pub fn side(io: &mut Io, address: &str, rect: [f64; 4]) {
        let k = hx::key(address);
        io.fetch_then(move |_wm, h, _io, f| {
            let Some(c) = f.client(&k).filter(|c| !c.floating) else { return };
            let a = tiling::area(tiling::monitor_of(&f, c), tiling::gaps(h.cfg()).1);
            let now: Vec<(String, [f64; 4])> = f.clients.iter().filter(|x| x.workspace.id == c.workspace.id && !x.floating && !x.hidden && x.fullscreen == 0).map(|x| (hx::key(&x.address), fractions(x.at, x.size, a))).collect();
            if let Some(other) = on_side(&now, &k, rect) {
                swap(&k, &other);
            }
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

    pub fn event(&mut self, io: &mut Io, name: &str, data: &str) {
        if name == "openwindow" {
            self.window_opened(io, data);
        }
    }
}

/// The calls (`tiling.saveLayout` …) and `tiling` IPC functions this module
/// answers; false: not one of them
pub fn call(wm: &mut Wm, name: &str, a: &[Value]) -> bool {
    let s = |i: usize| a.get(i).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let n = |i: usize| a.get(i).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0.0) as i32;
    let mut io = wm.io.take();
    match name {
        "tiling.saveLayout" => Layouts::save(&mut io, s(0), n(1)),
        "tiling.restoreLayout" => Layouts::restore(&mut io, s(0)),
        "tiling.deleteLayout" => Layouts::delete(&mut io, s(0)),
        "tiling.arrange" if s(0) == "smart" => Layouts::arrange_smart(&mut io, Vec::new()),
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
        CapIn { app: app.into(), class: app.into(), initial: app.into(), title: format!("{app} window"), floating, at, size }
    }
    fn open(addr: &str, app: &str, title: &str, ws: i32) -> Open {
        Open { address: addr.into(), app: app.into(), class: app.into(), title: title.into(), ws, ..Default::default() }
    }
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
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
        let o2 = vec![Open { address: "0xd".into(), app: "org.codeberg.foot".into(), class: "FOOT".into(), ws: 9, ..Default::default() }];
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
        assert_eq!(target_space(3, 0, Some(2), 5), (3, false));
        assert_eq!(target_space(3, 1, None, 5), (5, true));
        assert_eq!(target_space(0, 0, None, 5), (5, true));
        // its windows already share a space: that one, no new one
        assert_eq!(target_space(3, 1, Some(2), 5), (2, false));
    }

    /// "Chat left, Files right", as the user saved it
    fn chat_and_files(floating: bool) -> Layout {
        capture("Chat left, Files right", "eDP-1", 0, &[cap("chat", floating, (0, 30), (500, 600)), cap("files", floating, (500, 30), (500, 600))], A)
    }

    #[test]
    fn a_started_apps_window_is_known_by_any_of_its_names() {
        let mut l = chat_and_files(false);
        // (an app that opens as "electron" or "chat-desktop" and renames itself)
        l.windows[0] = SavedWin { app: "com.example.Chat".into(), class: "Chat".into(), initial: "chat-desktop".into(), ..l.windows[0].clone() };
        let o = |app: &str, class: &str, initial: &str| Open { app: app.into(), class: class.into(), initial: initial.into(), ..Default::default() };
        assert_eq!(claims(&l.windows, &o("chat-desktop", "chat-desktop", "chat-desktop"), false, false), Some(0));
        assert_eq!(claims(&l.windows, &o("com.example.chat", "", ""), false, false), Some(0));
        assert_eq!(claims(&l.windows, &o("CHAT", "CHAT", "electron"), false, false), Some(0));
        assert_eq!(claims(&l.windows, &o("mail", "mail", "mail"), false, false), None);
        // a name many programs share is nobody's
        l.windows[0] = SavedWin { app: "com.example.Chat".into(), class: "electron".into(), ..Default::default() };
        assert_eq!(claims(&l.windows, &o("other", "electron", "electron"), false, true), None);
    }

    #[test]
    fn a_splash_or_a_dialog_doesnt_take_the_apps_place() {
        let tiled = chat_and_files(false).windows;
        let o = |floating: bool, rect: [f64; 4]| Open { app: "chat".into(), class: "chat".into(), floating, rect, ..Default::default() };
        let (small, whole) = ([0.4, 0.4, 0.2, 0.2], [0.0, 0.0, 1.0, 1.0]);
        // floats by itself among tiled windows: the one after it is meant
        assert_eq!(claims(&tiled, &o(true, small), false, false), None);
        assert_eq!(claims(&tiled, &o(false, whole), false, false), Some(0));
        // where windows float: much smaller than its place
        let free = chat_and_files(true).windows;
        assert_eq!(claims(&free, &o(true, small), true, false), None);
        assert_eq!(claims(&free, &o(true, [0.2, 0.2, 0.5, 0.7]), true, false), Some(0));
        // nothing better came: the last look takes it, never a dialog
        assert_eq!(claims(&free, &o(true, small), true, true), Some(0));
        assert_eq!(claims(&free, &Open { dialog: true, ..o(true, small) }, true, true), None);
    }

    #[test]
    fn tiled_windows_go_back_to_their_sides() {
        let l = |v: &[(&str, [f64; 4])]| v.iter().map(|(a, r)| (a.to_string(), *r)).collect::<Vec<_>>();
        let (left, right) = ([0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 1.0]);
        let want = l(&[("chat", left), ("files", right)]);
        assert_eq!(swaps(&l(&[("files", left), ("chat", right)]), &want), vec![("chat".to_string(), "files".to_string())]);
        assert!(swaps(&l(&[("chat", left), ("files", right)]), &want).is_empty());
        // one isn't there yet: nothing to do; three in a circle: two swaps
        assert!(swaps(&l(&[("files", left)]), &want).is_empty());
        let third = |i: usize| [i as f64 / 3.0, 0.0, 1.0 / 3.0, 1.0];
        let three = swaps(&l(&[("c", third(0)), ("a", third(1)), ("b", third(2))]), &l(&[("a", third(0)), ("b", third(1)), ("c", third(2))]));
        assert_eq!(three, vec![("a".to_string(), "c".to_string()), ("b".to_string(), "c".to_string())]);
        // a third and two thirds: the left one's width again
        let thirds = l(&[("chat", third(0)), ("files", [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0])]);
        assert_eq!(split(&want, &thirds), Some(("chat".to_string(), third(0))));
        assert_eq!(split(&thirds, &thirds), None);
        // one app to its usual side: changes places with the one there
        assert_eq!(on_side(&want, "files", left), Some("chat".to_string()));
        assert_eq!(on_side(&want, "files", right), None);
        assert_eq!(on_side(&want, "mail", right), None);
    }

    #[test]
    fn a_window_waited_for_follows_its_space_when_numbers_change() {
        // (Chat came from space 2 to the new space 3; 2 closed up, and Files
        // opened on a space 3 of its own)
        let l = chat_and_files(false);
        let mut s = Layouts::default();
        s.pending.push(Pending { win: l.windows[1].clone(), ws: 3, display: "eDP-1".into(), until: i64::MAX, had: Vec::new() });
        s.orders.push(Order { ws: 3, want: vec![("chat".into(), l.windows[0].rect)], until: i64::MAX });
        s.renumbered(&[(3, 2)]);
        assert_eq!((s.pending[0].ws, s.orders[0].ws), (2, 2));
        // (two that change places, through numbers no space has)
        s.renumbered(&[(2, -1000), (4, -1001), (-1000, 4), (-1001, 2)]);
        assert_eq!(s.pending[0].ws, 4);
    }

    #[test]
    fn the_class_it_opened_with_is_kept_when_its_another() {
        let mut w = cap("chat", false, (0, 30), (500, 600));
        assert_eq!(saved(&w, A).initial, "");
        w.initial = "electron".into();
        assert_eq!(saved(&w, A).initial, "electron");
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
    fn names_join_as_a_sentence() {
        assert_eq!(joined(&s(&["Code"])), "Code");
        assert_eq!(joined(&s(&["Code", "Firefox"])), "Code and Firefox");
        assert_eq!(joined(&s(&["Code", "Firefox", "Terminal"])), "Code, Firefox and Terminal");
    }
}
