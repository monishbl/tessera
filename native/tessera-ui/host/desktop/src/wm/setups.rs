//! Learned setups (24 Dec, Rust only): what core's wm/setups.rs learns, on
//! Hyprland's windows.
//!
//! - **Watching:** some seconds after a window opened, closed or moved (and
//!   when a space has rested long enough to count) the spaces are looked at.
//!   Nothing runs while nothing changes.
//! - **Placing:** an app you open goes to its usual space and place, once
//!   that's clear. Started by you, you go there with it; else it goes
//!   quietly and the island says where, with "Go there". Never: a dialog, a
//!   splash, an app that had a window, one a rule of yours is for, one a
//!   layout, a reopen or an automation is putting, one you said not to place.
//! - **Offering:** the usual setups in the Overview and Search (`setups` in
//!   the shell's state); `tiling.openSetup` brings one back as a saved layout
//!   would be.
//!
//! One switch: workspaces.learnSetups. `workspaces.neverPlace`: the apps
//! (entry ids) never placed.

use super::hx::{self, Fresh};
use super::layouts::{self, Layouts};
use super::spacemap::{self, Mon};
use super::{tiling, Io, Wm};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tessera_core::host::Host;
use tessera_core::services::apps::{self as entries, Apps as Entries};
use tessera_core::services::clients::{Client, Windows};
use tessera_core::wm::layouts::SavedWin;
use tessera_core::wm::setups::{self as model, Go, Learned, Opened, Space, Usual, Watcher};

/// The spaces are looked at this long after a change
const LOOK_MS: u64 = 20_000;
/// A window without a class yet is looked at again after this
const LATE_MS: u64 = 1200;
/// Hyprland has laid a placed tiled window out
const SIDE_MS: u64 = 600;
/// An app's window this long (s) after its splash is still the same start
const SPLASH: Duration = Duration::from_secs(20);
/// A window this long (s) after you started its app is the one you asked for
const YOURS: u64 = 30;
/// No cues while the session is starting
const SETTLING: Duration = Duration::from_secs(60);

/// Settings → Windows: Learn my setups
pub fn on(cfg: &Value) -> bool {
    cfg["workspaces"]["learnSetups"].as_bool().unwrap_or(true)
}
/// The apps never placed
pub fn never(cfg: &Value) -> Vec<String> {
    cfg["workspaces"]["neverPlace"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).map(String::from).collect()).unwrap_or_default()
}
/// The list with an app put in or taken out
pub fn with_never(list: &[String], app: &str, not: bool) -> Vec<String> {
    let mut l: Vec<String> = list.iter().filter(|a| !a.eq_ignore_ascii_case(app)).cloned().collect();
    if not {
        l.push(app.to_string());
    }
    l
}

/// Where an app usually is, in words (`with`: its companions' names)
pub fn where_text(u: &Usual, with: &[String]) -> String {
    let on = if u.label.is_empty() { String::new() } else { format!(" · {}", u.label) };
    match (with.is_empty(), u.alone) {
        (false, _) => format!("With {}{on}", layouts::joined(with)),
        (_, true) => format!("On a space of its own{on}"),
        _ if u.label.is_empty() => "Where it opens".into(),
        _ => format!("On {}", u.label),
    }
}

/// A window that just opened
#[derive(Clone, Debug)]
struct New {
    key: String,
    /// the space's name in the event: where it opened
    ws: String,
    awaited: bool,
    again: bool,
}

/// openwindow>>ADDRESS,WORKSPACE,CLASS,TITLE
fn new_of(data: &str, awaited: bool) -> Option<New> {
    let mut p = data.splitn(4, ',');
    let key = p.next().map(hx::key).filter(|k| !k.is_empty())?;
    Some(New { key, ws: p.next()?.to_string(), awaited, again: false })
}

#[derive(Default)]
pub struct Setups {
    data: Learned,
    watch: Watcher,
    /// the next look is due then
    due: Option<Instant>,
    began: Option<Instant>,
    late: Vec<New>,
    /// windows taken for a splash or a dialog, and when
    splashes: Vec<(String, Instant)>,
    sides: Vec<(String, [f64; 4])>,
    /// what the lists were made from, and Settings' part (`settings.feed`)
    made: String,
    rev: u64,
    pub feed: Value,
    sent: Value,
}

/// Events after which the spaces are looked at again
const LOOK_AGAIN: &[&str] = &["openwindow", "closewindow", "movewindowv2", "changefloatingmode", "workspacev2", "activewindowv2", "monitoraddedv2", "monitorremovedv2"];

/// Nothing is learned or placed now: the screen is locked, or Stage Manager
/// keeps the windows its own way
fn busy(h: &Host) -> bool {
    h.state("locked").as_bool().unwrap_or(false) || h.cfg()["stageManager"]["enabled"].as_bool().unwrap_or(false)
}

fn today() -> i64 {
    model::day_of(tessera_core::util::now_ms())
}

/// The regular spaces with their windows (`but`: without this one)
fn spaces_of(h: &Host, f: &Fresh, mons: &[Mon], but: &str) -> Vec<Space> {
    let gap = tiling::gaps(h.cfg()).1;
    let sandbox = tessera_core::env::sandboxed();
    let mut out = Vec::new();
    for id in layouts::space_ids(f) {
        let Some(raw) = layouts::monitor_of_ws(f, id) else { continue };
        let Some(m) = mons.iter().find(|m| Some(m.name.as_str()) == raw["name"].as_str()) else { continue };
        let a = tiling::area(Some(raw), gap);
        let wins = layouts::space_windows(h, f, id)
            .into_iter()
            .filter(|c| hx::key(&c.address) != but)
            .map(|c| (c, layouts::cap_of(h, c)))
            .filter(|(c, w)| !layouts::dialog(c, &w.app))
            .map(|(_, w)| layouts::saved(&w, a))
            .collect();
        out.push(Space { id, display: spacemap::key_in(m, mons), label: spacemap::label_of(m, sandbox), shown: m.active == id, wins });
    }
    out
}

impl Setups {
    pub fn begin(&mut self, io: &mut Io) {
        self.began = Some(Instant::now());
        io.thread_then(
            || {
                // (the pairs of apps counted until 24 Dec)
                let _ = std::fs::remove_file(model::old_path());
                model::parse(&std::fs::read_to_string(model::path()).unwrap_or_default())
            },
            |wm, h, io, l| {
                wm.setups.data = l;
                wm.setups.data.prune(today());
                wm.setups.rev += 1;
                wm.setups.publish(h);
                wm.setups.look_in(io, LOOK_MS);
            },
        );
    }

    /// Look at the spaces in `ms`, unless a look comes sooner
    fn look_in(&mut self, io: &mut Io, ms: u64) {
        let at = Instant::now() + Duration::from_millis(ms);
        if self.due.is_none_or(|d| d > at || d < Instant::now()) {
            self.due = Some(at);
            io.arm("setups.look", ms);
        }
    }

    /// `awaited`: a reopen waits for this window
    pub fn event(&mut self, h: &Host, io: &mut Io, name: &str, data: &str, awaited: bool) {
        if !on(h.cfg()) {
            return;
        }
        if name == "openwindow" {
            if let Some(n) = new_of(data, awaited) {
                io.fetch_then(move |wm, h, io, f| opened(wm, h, io, &f, n));
            }
        }
        if LOOK_AGAIN.contains(&name) {
            self.look_in(io, LOOK_MS);
        }
    }

    pub fn tick_look(&mut self, h: &Host, io: &mut Io) {
        self.due = None;
        if on(h.cfg()) && !busy(h) {
            io.fetch_then(|wm, h, io, f| wm.setups.look(h, io, &f));
        }
    }

    fn look(&mut self, h: &mut Host, io: &mut Io, f: &Fresh) {
        // (Show Desktop has the windows aside: they're where they were)
        if f.clients.iter().any(|c| c.workspace.name == "special:tessera-desktop") {
            return;
        }
        let mons = super::spaces::mons_of(f);
        if mons.is_empty() {
            return;
        }
        let spaces = spaces_of(h, f, &mons, "");
        let (changed, next) = self.watch.look(&mut self.data, &spacemap::set_of(&mons), &spaces, tessera_core::util::now_ms());
        if changed {
            self.changed(h);
        }
        if let Some(ms) = next {
            // (a little after: it has rested long enough then)
            self.look_in(io, ms.max(0) as u64 + 1000);
        }
    }

    /// What was learned is another: kept, and told
    fn changed(&mut self, h: &mut Host) {
        self.rev += 1;
        save(model::text(&self.data));
        self.publish(h);
    }

    pub fn tick_late(&mut self, io: &mut Io) {
        let l = std::mem::take(&mut self.late);
        if !l.is_empty() {
            io.fetch_then(move |wm, h, io, f| {
                for n in l {
                    opened(wm, h, io, &f, n);
                }
            });
        }
    }
    pub fn tick_side(&mut self, io: &mut Io) {
        for (k, r) in std::mem::take(&mut self.sides) {
            Layouts::side(io, &k, r);
        }
    }

    /// The setups to offer (`setups` in the shell's state: the Overview,
    /// Search, the Window menu) and Settings' lists; said when they change
    pub fn publish(&mut self, h: &mut Host) {
        let (is_on, not) = (on(h.cfg()), never(h.cfg()));
        let day = today();
        let known = h.st.shell.get::<Entries>().map_or(0, |a| a.entries.len());
        let from = format!("{is_on} {not:?} {day} {known} {}", self.rev);
        if from != self.made {
            self.made = from;
            self.feed = self.lists(h, is_on, &not, day);
        }
        let offer = if is_on { self.offers(h, day) } else { Vec::new() };
        let v = json!({"on": is_on, "offer": offer, "never": not});
        if v != self.sent {
            self.sent = v.clone();
            h.set_state("setups", v);
        }
    }

    /// Not one whose apps are together on a space already, nor one with an
    /// app that's gone
    fn offers(&self, h: &Host, day: i64) -> Vec<Value> {
        let list = self.data.offered(day);
        if list.is_empty() {
            return Vec::new();
        }
        let open: Vec<(i32, String)> = h.st.shell.get::<Windows>().map(|w| w.clients.iter().filter(|c| c.workspace.id > 0).map(|c| (c.workspace.id, layouts::app_of_client(h, c))).collect()).unwrap_or_default();
        let entries = h.st.shell.get::<Entries>();
        list.into_iter()
            .filter(|s| {
                let apps = s.apps();
                !model::together(&apps, &open) && s.core().iter().all(|w| open.iter().any(|(_, a)| a.eq_ignore_ascii_case(&w.app)) || entries.is_some_and(|e| e.by_id(&w.app).or_else(|| e.entry_for(&w.class)).is_some()))
            })
            .map(|s| json!({"id": s.id, "name": name_of_setup(h, s), "apps": s.apps(), "display": s.label}))
            .collect()
    }

    fn lists(&self, h: &Host, is_on: bool, not: &[String], day: i64) -> Value {
        let mut apps: Vec<Value> = Vec::new();
        let mut unclear: Vec<&str> = Vec::new();
        for r in &self.data.apps {
            let Some(u) = r.usual() else {
                unclear.push(&r.app);
                continue;
            };
            let with: Vec<String> = u.with.iter().map(|a| layouts::name_of(h, a, a)).collect();
            let text = where_text(&u, &with);
            // (docked and undocked: one row, both places)
            match apps.iter_mut().find(|v| v["app"] == r.app.as_str()) {
                Some(v) => {
                    let had = v["where"].as_str().unwrap_or("").to_string();
                    if !had.contains(&text) {
                        v["where"] = json!(format!("{had}; {text}"));
                    }
                }
                None => apps.push(json!({"app": r.app, "name": layouts::name_of(h, &r.app, &r.app), "where": text})),
            }
        }
        unclear.retain(|a| !apps.iter().any(|v| v["app"] == *a));
        unclear.sort();
        unclear.dedup();
        apps.sort_by_key(|v| v["name"].as_str().unwrap_or("").to_lowercase());
        let setups: Vec<Value> = self.data.usual_setups(day).into_iter().map(|s| json!({"id": s.id, "name": name_of_setup(h, s), "display": s.label, "days": s.days.len()})).collect();
        let never: Vec<Value> = not.iter().map(|a| json!({"app": a, "name": layouts::name_of(h, a, a)})).collect();
        json!({"on": is_on, "apps": apps, "setups": setups, "never": never, "unclear": unclear.len()})
    }
}

fn name_of_setup(h: &Host, s: &model::Setup) -> String {
    layouts::joined(&s.core().iter().map(|w| layouts::name_of(h, &w.app, &w.class)).collect::<Vec<_>>())
}

/// A window opened: to its app's usual space and place, when that's clear
fn opened(wm: &mut Wm, h: &mut Host, io: &mut Io, f: &Fresh, n: New) {
    if busy(h) {
        return;
    }
    let Some(c) = f.client(&n.key).cloned() else { return };
    if c.class.is_empty() && c.initial_class.is_empty() {
        if !n.again {
            wm.setups.late.push(New { again: true, ..n });
            io.arm("setups.late", LATE_MS);
        }
        return;
    }
    let app = layouts::app_of_client(h, &c);
    let mons = super::spaces::mons_of(f);
    let screens = spacemap::set_of(&mons);
    let Some(u) = wm.setups.data.usual(&app, &screens) else { return };

    let here = c.workspace.id;
    let (gap_in, gap_out) = tiling::gaps(h.cfg());
    let rect = layouts::fractions(c.at, c.size, tiling::area(tiling::monitor_of(f, &c), gap_out));
    wm.setups.splashes.retain(|(_, t)| t.elapsed() < SPLASH);
    let splash = |k: &str| wm.setups.splashes.iter().any(|(s, _)| s == k);
    let names = [&c.class, &c.initial_class, &app];
    let o = Opened {
        rule: super::rules::rules_of(h.cfg()).iter().any(|r| super::rules::has_effects(r) && names.iter().any(|x| x.eq_ignore_ascii_case(&r.class))),
        never: never(h.cfg()).iter().any(|a| a.eq_ignore_ascii_case(&app)),
        awaited: n.awaited || wm.layouts.has(h, &c),
        dialog: layouts::dialog(&c, &app),
        had: f.clients.iter().any(|x| hx::key(&x.address) != n.key && !splash(&hx::key(&x.address)) && layouts::app_of_client(h, x).eq_ignore_ascii_case(&app)),
        // (moved since it opened: an automation put it on a space)
        in_view: here > 0 && c.workspace.name == n.ws && f.monitors.iter().any(|m| m["activeWorkspace"]["id"].as_i64() == Some(here as i64)),
        special: c.pinned || c.fullscreen > 0 || c.grouped.len() > 1,
        floating: c.floating,
        floats: layouts::floats(h.cfg()),
        rect,
    };
    if !model::may_place(&o, &u) {
        if !o.had && (o.dialog || model::passing(o.floating, o.floats, o.rect, u.floating, u.rect)) {
            wm.setups.splashes.push((n.key, Instant::now()));
        }
        return;
    }

    let spaces = spaces_of(h, f, &mons, &n.key);
    let (ws, mon) = match model::resolve(&u, here, &spaces, &screens) {
        Go::Stay => (here, layouts::monitor_of_ws(f, here)),
        Go::To(id) => (id, layouts::monitor_of_ws(f, id)),
        Go::New(display) => {
            let Some(m) = mons.iter().find(|m| spacemap::key_in(m, &mons) == display) else { return };
            (spacemap::after_last(wm.spaces.base_of(&m.name), &layouts::space_ids(f)), f.monitors.iter().find(|x| x["name"].as_str() == Some(m.name.as_str())))
        }
    };
    if ws != here {
        let shown = f.monitors.iter().any(|m| m["activeWorkspace"]["id"].as_i64() == Some(ws as i64));
        wm.spaces.send_window(h, &c.address, ws);
        // (only while you're still where you started it)
        if entries::launched_lately(&app, YOURS) && f.focused_ws() == here {
            wm.spaces.go(h, ws);
            hx::focus_window(&c.address);
        } else if !shown && wm.setups.began.is_some_and(|t| t.elapsed() > SETTLING) {
            cue(h, &c, &app, &u);
        }
    }
    put(wm, io, &c, &app, &u, tiling::area(mon, gap_out), gap_in, ws != here || !u.rect.is_some_and(|r| model::near(r, rect)));
}

/// Its usual place on that space, as far as it has one
#[allow(clippy::too_many_arguments)]
fn put(wm: &mut Wm, io: &mut Io, c: &Client, app: &str, u: &Usual, a: tiling::Area, gap_in: f64, away: bool) {
    let Some(floating) = u.floating else { return };
    let win = SavedWin { app: app.into(), class: c.class.clone(), floating, rect: u.rect.unwrap_or_default(), tile: u.tile.clone(), ..Default::default() };
    match (floating, u.rect) {
        (true, Some(_)) if away || !c.floating => Layouts::put_in_place(&mut wm.tiling, c, &win, a, gap_in),
        (true, Some(_)) => {}
        (true, None) if !c.floating => hx::window_action(&c.address, "float", &[("action", hx::q("enable"))]),
        (true, None) => {}
        (false, r) => {
            Layouts::put_in_place(&mut wm.tiling, c, &win, a, gap_in);
            if let Some(r) = r {
                wm.setups.sides.push((hx::key(&c.address), r));
                io.arm("setups.side", SIDE_MS);
            }
        }
    }
}

/// It opened on a space you aren't looking at: said, with the way there
fn cue(h: &mut Host, c: &Client, app: &str, u: &Usual) {
    let name = layouts::name_of(h, app, &c.class);
    let title = match u.with.first() {
        Some(w) => format!("{name} opened with {}", layouts::name_of(h, w, w)),
        None if u.alone => format!("{name} opened on its own space"),
        None => format!("{name} opened on {}", u.label),
    };
    let color = tessera_core::theme::accent_hex("blue", h.st.shell.look.dark);
    h.ask(
        "island.post",
        json!([{
            "kind": "custom", "key": "setups:placed", "icon": "layout", "color": color,
            "title": title, "subtitle": "Where you usually keep it",
            "action": "Go there", "onAction": {"call": "tiling.goWindow", "args": [hx::addr(&c.address)]}
        }, 6000]),
    );
}

/// Written whole, private (0600)
fn save(text: String) {
    tessera_core::work::spawn(move || {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let path = model::path();
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // (made 0600 before anything is in it: write_atomic keeps the mode)
        if !path.exists() {
            let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(&path);
        }
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        if let Err(e) = tessera_core::util::write_atomic(&path, text.as_bytes()) {
            eprintln!("tessera-ui: setups: can't write {}: {e}", path.display());
        }
    });
}

/// The calls (`tiling.openSetup` …) and `tiling` IPC functions this module
/// answers; false: not one of them
pub const CALLS: &[&str] = &["openSetup", "saveSetup", "forgetSetup", "forgetApp", "neverPlace", "goWindow", "clearLearning"];

pub fn call(wm: &mut Wm, h: &mut Host, name: &str, a: &[Value]) -> bool {
    let Some(what) = name.strip_prefix("tiling.").filter(|w| CALLS.contains(w)) else { return false };
    let s = |i: usize| a.get(i).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let id = a.first().and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)).or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0);
    match what {
        "openSetup" | "saveSetup" => {
            let Some(x) = wm.setups.data.setups.iter().find(|x| x.id == id).cloned() else { return true };
            let name = Some(s(1)).filter(|n| !n.is_empty()).unwrap_or_else(|| name_of_setup(h, &x));
            let layout = x.layout(&name, tessera_core::util::now_ms());
            let mut io = wm.io.take();
            if what == "openSetup" {
                Layouts::restore_this(&mut io, layout);
            } else {
                Layouts::keep(&mut io, layout, true);
            }
            wm.io.restore(io);
        }
        "forgetSetup" => {
            wm.setups.data.forget_setup(id);
            wm.setups.changed(h);
        }
        "forgetApp" => {
            wm.setups.data.forget_app(&s(0));
            wm.setups.changed(h);
        }
        // [app or class, true | false]: without the second, the other way round
        "neverPlace" => {
            let app = layouts::app_of(h, &s(0));
            if app.is_empty() || tessera_core::wm::own_window(&app) {
                return true;
            }
            let list = never(h.cfg());
            let had = list.iter().any(|x| x.eq_ignore_ascii_case(&app));
            let not = a.get(1).and_then(|v| v.as_bool().or_else(|| v.as_str().map(|s| s == "true"))).unwrap_or(!had);
            hx::set_cfg("workspaces", "neverPlace", json!(with_never(&list, &app, not)));
        }
        "goWindow" => {
            if !s(0).is_empty() {
                hx::focus_window(&s(0));
            }
        }
        _ => {
            wm.setups.data = Learned::default();
            wm.setups.watch.clear();
            wm.setups.changed(h);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_on_unless_turned_off() {
        assert!(on(&json!({})));
        assert!(on(&json!({"workspaces": {"learnSetups": true}})));
        assert!(!on(&json!({"workspaces": {"learnSetups": false}})));
    }

    #[test]
    fn an_app_is_put_on_the_list_once_and_taken_off() {
        let l = never(&json!({"workspaces": {"neverPlace": ["code", 3]}}));
        assert_eq!(l, vec!["code"]);
        let l = with_never(&l, "Code", true);
        assert_eq!(l, vec!["Code"]);
        assert!(with_never(&l, "code", false).is_empty());
        assert!(never(&json!({})).is_empty());
    }

    #[test]
    fn where_in_words() {
        let u = |label: &str, alone| Usual { label: label.into(), alone, ..Default::default() };
        let with = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(where_text(&u("Built-in", false), &with(&["Firefox", "Terminal"])), "With Firefox and Terminal · Built-in");
        assert_eq!(where_text(&u("Built-in", true), &[]), "On a space of its own · Built-in");
        assert_eq!(where_text(&u("Built-in", false), &[]), "On Built-in");
    }

    #[test]
    fn the_event_of_a_new_window() {
        let n = new_of("5A1,2,chat,Hello, you", true).unwrap();
        assert_eq!((n.key.as_str(), n.ws.as_str(), n.awaited, n.again), ("5a1", "2", true, false));
        assert!(new_of("", false).is_none());
    }
}
