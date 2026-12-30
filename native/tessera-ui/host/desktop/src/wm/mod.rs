//! The window-management half of the host (wave 4, host/desktop): the QML
//! services that keep windows, spaces and the desktop's shape, as ONE service
//! ("Wm") because they share Hyprland's events and each other's state:
//!
//!   Apps.qml            apps.rs        pin, recent, quit, minimize, show, tabs
//!   AppTheme.qml        apptheme.rs    Match apps, the Material look's windows, pointer
//!   Desktop.qml, Windows.qml  desk.rs  Show Desktop (the grouping is core's `Windows`)
//!   WindowRules.qml     rules.rs       per-app rules, default layout
//!   Spaces.qml, SpaceMap.js  spaces.rs, spacemap.rs
//!   StageManager.qml    stage.rs
//!   Tiling.qml          tiling.rs
//!   (Rust only)         layouts.rs     saved layouts, arrange by kind
//!   (Rust only)         setups.rs      where apps usually go, the usual setups
//!   Decorations.qml     decorations.rs
//!   Focus.qml           focusmodes.rs  (the Focus modes)
//!   FocusDecision.js, FocusHistory.qml  focushist.rs
//!   FindPointer.qml     findptr.rs
//!   DesktopFeed.qml     feed.rs        the desktop's feed and calls
//!   RustWindows.qml     here           the `wm` call and what the views are told
//!   Switcher.qml        here           step / commit for the Rust switcher
//!   (Rust only)         names.rs       names given to windows and spaces, for the session
//!   (Rust only)         reopen.rs      reopen a closed window, the recently closed list
//!
//! Hyprland's events (its socket2) arrive from one thread as `Msg::Ev`;
//! threads that fetch or run something answer with `Msg::Run`, a closure run
//! on the loop with the service and the host. Timers are `slint::Timer`s that
//! post `Msg::Tick(key)`.

#![allow(dead_code)]

mod apps;
mod apptheme;
mod decorations;
mod desk;
mod dynspace;
mod feed;
mod findptr;
mod focushist;
pub(crate) mod focusmodes;
pub mod hx;
mod layouts;
mod names;
mod reopen;
mod rules;
mod screentime;
mod setups;
mod spacemap;
mod spaces;
mod spaceswitch;
mod stage;
mod tiling;

use hx::Fresh;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tessera_core::host::{Host, Service};

/// A space key that takes the focused window to another space (send, move,
/// a new space with it): the tour's Windows & spaces task hears it (host
/// shell tour.rs). The same with fixed or dynamic spaces, numbered per
/// display or as one sequence: the key itself, never the ids it lands on
pub fn moves_window(op: &str) -> bool {
    matches!(op, "send" | "move" | "newmove")
}

fn tour_space_key(h: &mut Host, op: &str) {
    if moves_window(op) {
        h.ask("tour.event", json!(["movedToSpace"]));
    }
}

#[cfg(test)]
mod tour_tests {
    #[test]
    fn the_space_keys_that_move_a_window() {
        for op in ["send", "move", "newmove"] {
            assert!(super::moves_window(op), "{op}");
        }
        for op in ["focus", "new", ""] {
            assert!(!super::moves_window(op), "{op}");
        }
    }
}

pub type Post = Arc<dyn Fn(Msg) + Send + Sync>;

pub enum Msg {
    /// a Hyprland event: name, data
    Ev(String, String),
    Tick(&'static str),
    /// something to do on the loop (a thread's answer), named for the
    /// timing log's path
    Run(&'static str, Box<dyn FnOnce(&mut Wm, &mut Host, &mut Io) + Send>),
}

/// Timers and the way back to the service from threads and timers
#[derive(Default)]
pub struct Timers(HashMap<&'static str, slint::Timer>);

pub struct Io {
    post: Post,
    timers: Timers,
}

impl Io {
    fn new(post: Post) -> Self {
        Self { post, timers: Timers::default() }
    }
    /// A single-shot timer (started again if it was running: a debounce)
    pub fn arm(&mut self, key: &'static str, ms: u64) {
        let post = self.post.clone();
        self.timers.0.entry(key).or_default().start(slint::TimerMode::SingleShot, Duration::from_millis(ms), move || post(Msg::Tick(key)));
    }
    pub fn every(&mut self, key: &'static str, ms: u64) {
        let post = self.post.clone();
        self.timers.0.entry(key).or_default().start(slint::TimerMode::Repeated, Duration::from_millis(ms), move || post(Msg::Tick(key)));
    }
    pub fn stop(&mut self, key: &'static str) {
        if let Some(t) = self.timers.0.get(key) {
            t.stop();
        }
    }
    /// Hyprland's lists, asked on a thread, then `f` on the loop
    pub fn fetch_then(&self, f: impl FnOnce(&mut Wm, &mut Host, &mut Io, Fresh) + Send + 'static) {
        self.thread_then(hx::fetch, f);
    }
    /// `work` on the pool (tessera_core::work, never the loop), then `then`
    /// on the loop with its result
    pub fn thread_then<T: Send + 'static, F: FnOnce(&mut Wm, &mut Host, &mut Io, T) + Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static, then: F) {
        let post = self.post.clone();
        // (the answer's name in the timing log: the closure's, as
        // "…::wm::spaces::Spaces::reconcile::{{closure}}" → "spaces::Spaces::reconcile")
        let name = short_name(std::any::type_name::<F>());
        tessera_core::work::spawn(move || {
            let r = work();
            post(Msg::Run(name, Box::new(move |wm, h, io| then(wm, h, io, r))));
        });
    }
}

/// A closure's type name, short: its module path inside wm, without the closures
fn short_name(full: &'static str) -> &'static str {
    let s = full.split("::{{closure}}").next().unwrap_or(full);
    s.split_once("::wm::").map_or(s, |(_, rest)| rest)
}

/// Hyprland's events worth following, from its socket2
fn follow_events(post: Post) {
    const WANTED: &[&str] = &[
        "openwindow", "closewindow", "movewindow", "movewindowv2", "activewindowv2", "workspace", "workspacev2", "focusedmonv2", "activespecial",
        "monitoraddedv2", "monitorremovedv2", "createworkspacev2", "destroyworkspacev2", "moveworkspacev2", "configreloaded", "changefloatingmode", "fullscreen",
        "tessera-drag", "tessera-tag", "openlayer", "closelayer",
    ];
    std::thread::spawn(move || loop {
        use std::io::{BufRead, BufReader};
        // (not known yet: wait and look again, as for a failed connect;
        // returning here ended the thread for good)
        let Some(path) = tessera_core::services::hypr::dir().map(|d| d.join(".socket2.sock")) else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        let Ok(stream) = std::os::unix::net::UnixStream::connect(path) else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            if let Some((name, data)) = line.split_once(">>") {
                if WANTED.contains(&name) {
                    post(Msg::Ev(name.to_string(), data.to_string()));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    });
}

pub struct Wm {
    io: Io,
    spaces: spaces::Spaces,
    stage: stage::Stage,
    tiling: tiling::Tiling,
    layouts: layouts::Layouts,
    setups: setups::Setups,
    hist: focushist::FocusHistory,
    apps: apps::AppsSvc,
    desk: desk::Desk,
    rules: rules::WindowRules,
    apptheme: apptheme::AppTheme,
    deco: decorations::Decorations,
    modes: focusmodes::FocusModes,
    findp: findptr::FindPointer,
    feed: feed::Feed,
    screentime: screentime::ScreenTime,
    reopen: reopen::Reopen,
    names: names::Names,
    /// the window whose name is being typed in the bar ("": none)
    names_asked: String,
    /// the tag last clicked: its box on its display (its menu's Rename… types there)
    tag_rect: [f64; 4],
    /// the tags' look as last sent (light, dark, material)
    tags_look: Option<(bool, bool)>,
    locked_sent: Option<bool>,
    /// The panel open when last looked (Edit Widgets ends when another opens)
    open_seen: String,
    /// The glass plugin answering when last looked (its controls style is
    /// sent again when it comes up after the shell)
    plugin_seen: bool,
    /// what Settings' "notify" group was last told (`settings.feed`)
    settings_sent: String,
}

/// Every service of this module
pub fn services() -> Vec<Box<dyn Service>> {
    vec![Box::new(Wm::new())]
}

impl Wm {
    fn new() -> Self {
        // (the real post is made at start, when the host can hand out a sender)
        let none: Post = Arc::new(|_| {});
        Self {
            io: Io::new(none),
            spaces: Default::default(),
            stage: stage::Stage::new(),
            tiling: Default::default(),
            layouts: Default::default(),
            setups: Default::default(),
            hist: Default::default(),
            apps: Default::default(),
            desk: Default::default(),
            rules: Default::default(),
            apptheme: Default::default(),
            deco: Default::default(),
            modes: Default::default(),
            findp: Default::default(),
            feed: Default::default(),
            screentime: Default::default(),
            reopen: Default::default(),
            names: Default::default(),
            names_asked: String::new(),
            tag_rect: [0.0; 4],
            tags_look: None,
            locked_sent: None,
            open_seen: String::new(),
            plugin_seen: false,
            settings_sent: String::new(),
        }
    }

    fn event(&mut self, h: &mut Host, name: &str, data: &str) {
        self.hist.event(name, data);
        self.desk.event(name);
        self.tiling.event(&mut self.io, name, data);
        // (before layouts and reopen let go of what they wait for)
        let awaited = self.reopen.waits_for(name, data);
        self.setups.event(h, &mut self.io, name, data, awaited);
        self.layouts.event(&mut self.io, name, data);
        self.stage.event(h, &mut self.io, name, data);
        self.spaces.event(&mut self.io, name, data);
        spaceswitch::event(&self.spaces, h, name, data); // (the cue on the display you moved to)
        self.rules.event(h, &mut self.io, name);
        self.apptheme.event(h, &mut self.io, name);
        self.reopen.event(h, &mut self.io, name, data);
        self.names_event(h, name, data);
        if name == "activewindowv2" {
            self.io.arm("apps.recent", 300);
        }
        // A window is being moved (the glass plugin's drag line): the drop
        // shelf stops following the held button (Shelf.qml heard this itself;
        // 17 Nov: standalone nothing told host-sharing, so the pointer follower
        // ran through every window drag and its probes went up)
        if name == "tessera-drag" && !data.starts_with("drop") {
            h.ask("shelf.windowMove", serde_json::json!([]));
        }
    }

    /// Spaces took other numbers: everything kept by space goes with them:
    /// Stage Manager's groups (closing up a gap lost the stages waiting
    /// there, 24 Dec), the windows Show Desktop put aside, the recently
    /// closed ones, a restored layout's apps still starting
    fn spaces_follow(&mut self, h: &mut Host, io: &mut Io) {
        let pairs = std::mem::take(&mut self.spaces.renamed);
        if !pairs.is_empty() {
            self.stage.renumbered(h, io, &pairs);
            self.desk.renumbered(&pairs);
            self.reopen.renumbered(&pairs);
            self.layouts.renumbered(&pairs);
            if self.names.renumbered(&pairs) {
                self.names_changed(h);
            }
            io.arm("names.settle", 1500);
        }
    }

    // ── names given to windows and spaces (names.rs) ─────────────────────────
    /// The bar's field goes, and with it its hold of the keyboard
    fn names_unask(&mut self, h: &mut Host) {
        if !std::mem::take(&mut self.names_asked).is_empty() {
            h.set_state("names", Value::Null);
        }
    }
    fn names_event(&mut self, h: &mut Host, name: &str, data: &str) {
        // (typing a name: never on with the bar covered, or over another window)
        if !self.names_asked.is_empty() && names::ends_asking(&self.names_asked, name, data) {
            self.names_unask(h);
        }
        // (its tag, clicked twice or with the right button; or its border by the
        // top left corner, with the right button: no name yet, so it's typed)
        if name == "tessera-tag" {
            if let Some(c) = names::tag_click(data) {
                self.tag_clicked(h, c);
            }
            return;
        }
        let id = || data.split(',').next().and_then(|i| i.trim().parse::<i32>().ok()).unwrap_or(0);
        let changed = match name {
            "closewindow" => self.names.window_closed(data),
            "createworkspacev2" => self.names.space_new(id()),
            "destroyworkspacev2" => {
                // (it may only be taking another number: that's said just after)
                if self.names.space_gone(id()) {
                    self.io.arm("names.settle", 1500);
                }
                false
            }
            _ => false,
        };
        if changed {
            self.names_changed(h);
        }
    }

    /// Kept for the shell starting again, and told to all that show them
    fn names_changed(&mut self, h: &mut Host) {
        self.names.save();
        self.spaces.names = self.names.spaces.clone();
        self.spaces.window_names = self.names.windows.iter().map(|(a, w)| (a.clone(), w.name.clone())).collect();
        self.spaces.resend(h);
        self.names.send_tags(h.st.shell.look.dark, h.st.shell.look.material);
    }

    /// The name is typed, or its menu open, at `at`: "bar" (typed in the bar,
    /// as names.ask), "tag" (typed over its tag) or "menu" (the menu; `from`
    /// is where Rename… types it). x, y, w, h: the tag's box, or the menu's
    /// point, on that display. Never over the lock or a panel; ends as the
    /// bar's field does (names_unask: Esc, a click elsewhere, the window
    /// closed or covered, a minute)
    fn names_show(&mut self, h: &mut Host, address: &str, output: &str, at: &str, from: &str, r: [f64; 4]) {
        let hidden = names::hides_the_bar(h.state("open").as_str().unwrap_or("")) || h.state("locked").as_bool().unwrap_or(false);
        let named = self.names.windows.get(address).cloned();
        if hidden || output.is_empty() || (named.is_none() && at == "menu") {
            self.names_unask(h);
            return;
        }
        let w = named.unwrap_or_default();
        self.names_asked = address.to_string();
        h.set_state("names", json!({"window": address, "output": output, "at": at, "from": from, "x": r[0], "y": r[1], "w": r[2], "h": r[3], "name": w.name, "size": w.size}));
        self.io.arm("names.giveup", 60_000);
    }

    fn tag_clicked(&mut self, h: &mut Host, c: names::TagClick) {
        let Some(ws) = h.st.shell.get::<tessera_core::services::clients::Windows>() else { return };
        let (px, py) = c.pointer;
        let Some((out, mx, my)) = ws
            .monitors
            .iter()
            .find(|m| {
                let (w, h) = m.logical();
                px >= m.x as f64 && py >= m.y as f64 && px < m.x as f64 + w as f64 && py < m.y as f64 + h as f64
            })
            .map(|m| (m.name.clone(), m.x as f64, m.y as f64))
        else {
            return;
        };
        let [x, y, w, hh] = c.rect;
        self.tag_rect = [x - mx, y - my, w, hh];
        if c.menu {
            self.names_show(h, &c.address, &out, "menu", "tag", [px - mx, py - my, 0.0, 0.0]);
        } else {
            self.names_show(h, &c.address, &out, "tag", "tag", self.tag_rect);
        }
    }

    /// [what, name]: what a window ("0x…", "" the one in front) or a space (its id)
    fn name_window(&mut self, h: &mut Host, address: &str, name: &str) {
        let Some(w) = h.st.shell.get::<tessera_core::services::clients::Windows>() else { return };
        let a = if address.is_empty() { w.active.clone() } else { address.to_string() };
        let Some(pid) = w.clients.iter().find(|c| c.address == a).map(|c| c.pid) else { return };
        if self.names.set_window(&a, pid, name) {
            if !self.names.windows.contains_key(&a) {
                self.names.drop_tag(&a);
            }
            self.names_changed(h);
        }
    }

    fn tick(&mut self, h: &mut Host, key: &'static str) {
        let io = &mut self.io;
        match key {
            "spaces.reconcile" => self.spaces.tick_reconcile(io),
            "spaces.shown" => self.spaces.tick_shown(io),
            "spaces.tidy" => self.spaces.tick_tidy(io),
            "spaces.adopt" => self.spaces.tick_adopt(io),
            "stage.start" => self.stage.tick_start(h, io),
            "layouts.late" => self.layouts.tick_late(io, false),
            "layouts.last" => self.layouts.tick_late(io, true),
            "layouts.order" => layouts::Layouts::tick_order(io),
            "setups.look" => self.setups.tick_look(h, io),
            "setups.late" => self.setups.tick_late(io),
            "setups.side" => self.setups.tick_side(io),
            "tiling.settle" => self.tiling.tick_settle(io),
            "tiling.refit" => self.tiling.tick_refit(io),
            "layouts.auto" => layouts::Layouts::tick_auto(io),
            "stage.refresh" => self.stage.tick_refresh(h),
            "apps.recent" => self.apps.note_active(h),
            "rules.sync" => self.rules.tick_sync(h, io),
            "apptheme.settle" => self.apptheme.tick_settle(h, io),
            "apptheme.windows" => self.apptheme.tick_windows(h),
            "apptheme.cursor" => self.apptheme.tick_cursor(),
            "deco.refresh" => self.deco.refresh(io),
            "deco.controls" => self.deco.tick_controls(h),
            "focus.tick" => self.modes.tick(h, io),
            "focus.save" => self.modes.save(),
            "findptr.done" => self.findp.tick_done(h),
            "names.giveup" => self.names_unask(h),
            "names.settle" => io.fetch_then(|wm, h, _io, f| {
                let live = f.workspaces.iter().filter_map(|w| w["id"].as_i64().map(|i| i as i32)).collect();
                // (no spaces at all: no answer)
                if !f.workspaces.is_empty() && wm.names.settle(&live) {
                    wm.names_changed(h);
                }
            }),
            "reopen.look" => self.reopen.look(io),
            "reopen.timeout" => self.reopen.rule_off(io),
            "feed.send" => {
                // (read from Screen time's record; nothing counted here)
                self.feed.screen_time = self.screentime.feed(h);
                self.feed.send(h, false);
            }
            "wm.sendall" => {
                self.spaces.resend(h);
                self.stage.resend(h);
                self.locked_sent = None;
                self.watch(h);
                self.feed.send(h, true);
            }
            _ => {}
        }
    }

    /// What the views are told that changes without a call: whether the screen is locked
    fn watch(&mut self, h: &mut Host) {
        let locked = h.state("locked").as_bool().unwrap_or(false);
        if self.locked_sent != Some(locked) {
            self.locked_sent = Some(locked);
            for n in ["switcher", "stagemanager"] {
                h.tell(n, json!({"locked": locked}));
            }
            if locked {
                self.feed.stop_editing(h);
            }
        }
        // Edit Widgets ends when a panel opens over it (Launchpad, Spotlight…)
        let open = h.state("open").as_str().unwrap_or("").to_string();
        if locked || names::hides_the_bar(&open) {
            self.names_unask(h);
        }
        if open != self.open_seen {
            if !open.is_empty() {
                self.feed.stop_editing(h);
            }
            self.open_seen = open;
        }
        let plugin = h.st.shell.plugin;
        if plugin != self.plugin_seen {
            self.plugin_seen = plugin;
            if plugin {
                self.apptheme.plugin_ready(&self.io);
            }
            self.tags_look = None;
        }
        // (the plugin starts blank, and the tags follow the look)
        let look = (h.st.shell.look.dark, h.st.shell.look.material);
        if plugin && self.tags_look != Some(look) {
            self.tags_look = Some(look);
            self.names.send_tags(look.0, look.1);
        }
    }

    /// Settings → Focus, Windows (RustBridgeNotify.qml): the modes, the
    /// title-bar plugin, a rules error; told when they change
    fn settings_feed(&mut self, h: &mut Host) {
        let (plugin, controls) = self.deco.settings_feed(h);
        let f = json!({"focus": self.modes.settings_feed(), "decorationsPlugin": plugin, "pluginControls": controls, "rulesError": self.rules.error, "setups": self.setups.feed});
        let text = f.to_string();
        if text != self.settings_sent {
            self.settings_sent = text;
            h.ask("settings.feed", json!(["notify", f]));
        }
    }

    // ── the `wm` call (RustWindows.qml) and the rest of this module's calls ──
    fn wm_call(&mut self, h: &mut Host, name: &str, a: &[Value]) {
        // saved layouts, arrange by kind (layouts.rs), learned setups (setups.rs)
        if layouts::call(self, name, a) || setups::call(self, h, name, a) {
            return;
        }
        let s = |i: usize| a.get(i).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let n = |i: usize| a.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
        match name {
            "spaces.go" => self.spaces.go(h, n(0)),
            "spaces.newSpace" => self.spaces.new_space(h, &s(0)),
            "spaces.sendWindow" => self.spaces.send_window(h, &s(0), n(1)),
            "spaces.sendWindowToDisplay" => self.spaces.send_window_to_display(h, &s(0), &s(1)),
            // [address, n]: to space n of its own display (automations)
            "spaces.sendWindowTo" => {
                let mut io = self.io.take();
                self.spaces.send_window_to_number(h, &mut io, &s(0), n(1));
                self.io.restore(io);
            }
            "spaces.sendWindowNew" => {
                let order: Vec<i32> = a.get(2).and_then(|v| v.as_array()).map(|l| l.iter().map(|x| x.as_f64().unwrap_or(0.0) as i32).collect()).unwrap_or_default();
                let mut io = self.io.take();
                self.spaces.send_window_new(h, &mut io, &s(0), &s(1), &order, n(3));
                self.spaces_follow(h, &mut io);
                self.io.restore(io);
            }
            "spaces.moveSpaceTo" | "spaces.moveSpace" => {
                let id = n(0);
                let exists = h.st.shell.get::<tessera_core::services::hypr::Snapshot>().is_some_and(|sn| sn.workspaces.iter().any(|w| w.id == id) || sn.active.values().any(|i| *i == id));
                if exists {
                    self.spaces.move_space_to(h, id, &s(1));
                    let mut io = self.io.take();
                    self.spaces_follow(h, &mut io);
                    self.io.restore(io);
                }
            }
            "spaces.move" => {
                let order: Vec<i32> = a.first().and_then(|v| v.as_array()).map(|l| l.iter().map(|x| x.as_f64().unwrap_or(0.0) as i32).collect()).unwrap_or_default();
                self.spaces.reorder(h, &order, n(1), n(2));
                let mut io = self.io.take();
                self.spaces_follow(h, &mut io);
                self.io.restore(io);
            }
            // names for the session (names.rs): [address ("" in front), name], [space id, name]
            "names.window" => {
                self.name_window(h, &s(0), &s(1));
                self.names_unask(h);
            }
            // the bar on the screen in use asks for the front window's (menubar.slint)
            "names.ask" => {
                // (only where the bar is seen: the field has the keyboard, and
                // over a full-screen window or a panel it took it unseen)
                let hidden = names::hides_the_bar(h.state("open").as_str().unwrap_or("")) || h.state("locked").as_bool().unwrap_or(false);
                let ask = h.st.shell.get::<tessera_core::services::clients::Windows>().and_then(|w| {
                    let c = w.active_client().filter(|c| !hidden && c.fullscreen < 2)?;
                    Some((c.address.clone(), w.focused_monitor()?.name.clone()))
                });
                match ask {
                    Some((w, o)) => self.names_show(h, &w, &o, "bar", "bar", [0.0; 4]),
                    None => self.names_unask(h),
                }
            }
            // the bar's name, clicked with the right button: [address, output, x, y]
            "names.menu" => {
                let p = |i: usize| a.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
                self.names_show(h, &s(0), &s(1), "menu", "bar", [p(2), p(3), 0.0, 0.0]);
            }
            // its menu's Rename…: typed where the menu came from
            "names.rename" => {
                let was = h.state("names").clone();
                let t = |k: &str| was[k].as_str().unwrap_or("").to_string();
                if t("at") == "menu" {
                    let from = t("from");
                    self.names_show(h, &t("window"), &t("output"), &from, &from, if from == "tag" { self.tag_rect } else { [0.0; 4] });
                }
            }
            // [address ("" in front), small|medium|large]
            "names.size" => {
                let a = if s(0).is_empty() { h.st.shell.get::<tessera_core::services::clients::Windows>().map(|w| w.active.clone()).unwrap_or_default() } else { s(0) };
                if self.names.set_size(&a, &s(1)) {
                    self.names_changed(h);
                }
                self.names_unask(h);
            }
            "names.cancel" => self.names_unask(h),
            "names.space" => {
                if self.names.set_space(n(0), &s(1)) {
                    self.names_changed(h);
                }
            }
            // a display came (back), as its connect effect hands over (DisplayFx)
            "spaces.arrive" => self.spaces.arrive(&mut self.io, &s(0)),
            "spaces.reconcile" => self.spaces.reconcile(&mut self.io, 250),
            // a space key (keybinds.lua's TESSERA_SPACE, as the shortcut
            // tessera:space-<op>-<n>): op (focus, send, move, new, newmove)
            // and N, "next" or "prev"
            "spaces.key" => {
                let arg = a.get(1).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
                tour_space_key(h, &s(0));
                let mut io = self.io.take();
                self.spaces.key(&mut io, &s(0), &arg);
                self.io.restore(io);
            }
            // (a window in a stage that waits: its stage comes forward)
            "apps.show" => {
                if !self.stage.bring(h, &s(0)) {
                    self.apps.show(h, &mut self.desk, &s(0));
                }
            }
            "apps.pin" => self.apps.pin(h, &s(0)),
            "apps.unpin" => self.apps.unpin(h, &s(0)),
            "apps.quit" => self.apps.quit(h, &s(0), false),
            "apps.forceQuit" => self.apps.quit(h, &s(0), true),
            "apps.minimize" => self.apps.minimize(h, Some(s(0)).filter(|x| !x.is_empty()).as_deref()),
            "apps.restore" => self.apps.restore(h, &s(0)),
            "apps.activateOrLaunch" => self.apps.activate_or_launch(h, &mut self.desk, &mut self.stage, &s(0)),
            "apps.mergeIntoTabs" | "apps.mergeTabs" => self.apps.merge_into_tabs(h),
            // (by an entry id: focus its window, else start it; the shell's menus and Calls ask `apps.launch`)
            "apps.launch" => self.apps.activate_or_launch(h, &mut self.desk, &mut self.stage, &s(0)),
            "apps.windowAction" => self.apps.window_action(h, &s(0), a.get(1).unwrap_or(&Value::Null)),
            "desktop.showDesktop" => self.desk.show_desktop(h),
            "desktop.restoreDesktop" => self.desk.restore_desktop(),
            "desktop.add" => self.feed.add_widget(h, &s(0), &s(1)),
            "tiling.snap" => self.tiling.snap(&mut self.io, &s(0), Some(s(1)).filter(|x| !x.is_empty())),
            "tiling.arrange" => self.tiling.arrange(&mut self.io, &s(0)),
            "tiling.restore" => self.tiling.restore(&mut self.io),
            "tiling.pip" => self.tiling.pip(&mut self.io),
            "stage.show" => self.stage.show(h, n(0), n(1), None),
            "stage.merge" => self.stage.merge(h, n(0), n(1)),
            // Mission Control's App Exposé app (before Panels opens it)
            "overview.expose" => h.tell("missioncontrol", json!({"expose": s(0)})),
            "switcher.step" => h.command("step", "switcher", None, json!({"d": a.first().and_then(|v| v.as_i64()).unwrap_or(1)})),
            "switcher.commit" => h.command("commit", "switcher", None, json!({})),
            "switcher.cancel" => h.command("cancel", "switcher", None, json!({})),
            "focus.activate" => self.modes.activate(h, &mut self.io, &s(0), a.get(1).and_then(|v| v.as_i64()).unwrap_or(0), false),
            "focus.deactivate" => self.modes.deactivate(h, &mut self.io),
            "focus.toggle" => self.modes.toggle(h, &mut self.io, &s(0)),
            "focus.reload" => self.modes.reload(h, &mut self.io),
            "focus.setMode" => self.modes.set_mode(h, &mut self.io, &s(0), a.get(1).unwrap_or(&Value::Null)),
            "focus.addMode" => self.modes.add_mode(h, &mut self.io, &s(0)),
            // Undo of a removed mode (Settings -> Focus): the mode as it was
            "focus.restoreMode" => self.modes.restore_mode(h, &mut self.io, a.first().unwrap_or(&Value::Null)),
            "focus.removeMode" => self.modes.remove_mode(h, &mut self.io, &s(0)),
            "findpointer.find" | "findpointer.show" | "desktop.findPointer" => self.findp.show(h, &mut self.io),
            // the panels the views open are the host-shell's (RustWindows.qml forwards them to Panels)
            // Settings -> Windows: a terminal that builds the title-bar plugin (Decorations.installPlugin)
            "decorations.installPlugin" => h.ask("launch.terminal", json!([[crate::screen::util::script("install-hyprbars.sh")], false])),
            "panels.show" if s(0) == "switcher" => h.ask("panels.show", json!([s(0), s(1)])),
            "panels.closeOpen" | "panels.openAppStore" => h.ask(name, json!([])),
            // Reopen a closed window: the latest (Ctrl+Super+Shift+T), or one
            // of the recently closed by its id (the dock's menu, Search)
            "reopen.last" => {
                let mut io = self.io.take();
                self.reopen.reopen(h, &mut io, None);
                self.io.restore(io);
            }
            "reopen.open" => {
                let id = a.first().and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
                if id.is_some() {
                    let mut io = self.io.take();
                    self.reopen.reopen(h, &mut io, id);
                    self.io.restore(io);
                }
            }
            "reopen.clear" => self.reopen.forget_all(h),
            _ => eprintln!("tessera-ui: no wm call {name}"),
        }
    }
}

impl Service for Wm {
    fn name(&self) -> &'static str {
        "Wm"
    }
    fn calls(&self) -> &'static [&'static str] {
        // ("focus" and "findpointer" are asked by no surface today but by the
        // shell's own shortcuts and Control Center: nobody else lists them)
        &["apps", "desktop", "wm", "spaces", "tiling", "stacks", "overview", "switcher", "focus", "findpointer", "decorations", "names"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["tiling", "focus", "findpointer", "switcher", "spaces", "names"]
    }
    /// The desktop's feed (and the screen time in it) every 2 s, on the
    /// host's shared second (a timer of its own before 17 Nov)
    fn every_second(&mut self, h: &mut Host, n: u64) {
        // (locked, nobody sees the desktop and no window changes hands; one
        // without widgets shows nothing of its feed: the calendar was worked
        // out every 2 s and every window's process read every 5, all night, 24 Dec)
        let locked = h.state("locked").as_bool().unwrap_or(false);
        if n % 2 == 0 {
            if !locked && self.feed.wanted(h) {
                tessera_core::perf::time(|| "tick feed.send".to_string(),|| self.tick(h, "feed.send"));
            }
            // Focus modes that turn on by themselves (full screen, Game Mode,
            // a Wi-Fi network): looked at only when a mode has one
            if self.modes.wants_auto() {
                let f = focusmodes::Facts {
                    fullscreen: h.st.shell.get::<tessera_core::services::hypr::Snapshot>().is_some_and(focusmodes::fullscreen_now),
                    game_mode: h.state("gameMode.on").as_bool().unwrap_or(false),
                    ssid: h.st.shell.get::<tessera_core::services::status::Wifi>().map(|w| w.ssid.clone()).unwrap_or_default(),
                };
                let mut io = self.io.take();
                self.modes.auto(h, &mut io, &f);
                self.io.restore(io);
                self.settings_feed(h);
            }
        }
        // (the windows as last seen, for what closes: a floating window
        // moved or resized says nothing to Hyprland's events)
        if !locked && n % if tessera_core::saver::on() { 15 } else { 5 } == 0 {
            self.reopen.look(&mut self.io);
            // (names and icons once the apps are known; sent only when changed)
            self.reopen.publish(h);
            self.setups.publish(h);
            self.settings_feed(h);
        }
    }
    /// Whether the screen is locked, said as soon as it changes (polled
    /// once a second before 17 Nov)
    fn settled(&mut self, h: &mut Host) {
        self.watch(h);
    }

    fn start(&mut self, h: &mut Host) {
        for s in ["hypr", "clients", "apps", "calendar", "todos", "weather", "mpris", "status", "bluez"] {
            h.st.shell.want(s);
        }
        let send = h.sender("Wm");
        let send = Mutex::new(send);
        let post: Post = Arc::new(move |m| {
            if let Ok(s) = send.lock() {
                s(Box::new(m));
            }
        });
        self.io = Io::new(post.clone());
        follow_events(post);

        let mut io = self.io.take();
        self.stage.begin(h, &mut io);
        self.tiling.begin(h, &mut io);
        self.rules.begin(h, &mut io);
        self.deco.begin(h, &mut io);
        self.desk.recover();
        self.modes.begin(h, &mut io);
        self.spaces.read_cfg(h.cfg());
        self.spaces.reconcile(&mut io, 250);
        self.apptheme.config_changed(h, &mut io);
        self.findp.config_changed(h);
        // (the pointer staying put, at login too, not from the next change on)
        spaceswitch::config_changed(h);
        self.reopen.begin(h, &mut io);
        self.setups.begin(&mut io);
        // (the names from before the shell started again, of what is still there)
        self.names = names::Names::load();
        if !self.names.is_empty() {
            io.fetch_then(|wm, h, _io, f| {
                let windows = f.clients.iter().map(|c| (c.address.clone(), c.pid)).collect();
                let spaces = f.workspaces.iter().filter_map(|w| w["id"].as_i64().map(|i| i as i32)).collect();
                if !f.workspaces.is_empty() {
                    wm.names.only(&windows, &spaces);
                }
                wm.names_changed(h);
            });
        }
        io.arm("wm.sendall", 800);
        self.io.restore(io);
    }

    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let list: Vec<Value> = match args {
            Value::Array(a) => a.clone(),
            Value::Null => vec![],
            other => vec![other.clone()],
        };
        match call {
            // the desktop surface's own: ["what", …]
            "desktop" => {
                let mut io = self.io.take();
                self.feed.call(h, &mut io, &list);
                self.io.restore(io);
            }
            "stacks" => {
                let mut a = vec![json!("stacks")];
                a.extend(list);
                let mut io = self.io.take();
                self.feed.call(h, &mut io, &a);
                self.io.restore(io);
            }
            // the window-management surfaces: ["spaces.go", …]
            "wm" => {
                let name = list.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
                self.wm_call(h, &name, &list[list.len().min(1)..]);
            }
            other => self.wm_call(h, other, &list),
        }
        self.settings_feed(h);
    }

    fn ipc(&mut self, h: &mut Host, target: &str, func: &str, args: &[String]) -> Option<String> {
        match target {
            // (saveLayout [name], restoreLayout <name>, arrange smart: layouts.rs)
            "tiling" if matches!(func, "saveLayout" | "restoreLayout" | "deleteLayout") || (func == "arrange" && args.first().map(String::as_str) == Some("smart")) => {
                let a: Vec<Value> = args.iter().map(|x| json!(x)).collect();
                layouts::call(self, &format!("tiling.{func}"), &a);
                None
            }
            // (openSetup <id>, neverPlace <app>, clearLearning …: setups.rs)
            "tiling" if setups::CALLS.contains(&func) => {
                let a: Vec<Value> = args.iter().map(|x| json!(x)).collect();
                setups::call(self, h, &format!("tiling.{func}"), &a);
                None
            }
            "tiling" => self.tiling.ipc(&mut self.io, func, args),
            "focus" => {
                let mut io = self.io.take();
                let r = self.modes.ipc(h, &mut io, func, args);
                self.io.restore(io);
                self.settings_feed(h);
                r
            }
            // qs ipc call findpointer find (to try it)
            "findpointer" => {
                if func == "find" {
                    self.findp.show(h, &mut self.io);
                }
                None
            }
            // tessera-ui ipc call spaces <focus|send|move|new|newmove> <N|next|prev>
            // (keybinds.lua's TESSERA_SPACE past the keys' own names, N > 10)
            // … spaces sendTo <window address> <N> (the Window menu; you stay)
            // tessera-ui ipc call names window <address|active> [name…]
            // … names space <id> [name…] (no name: taken away); names ask (typed in the bar)
            // … names size <address|active> small|medium|large
            "names" => {
                let a = args.first().cloned().unwrap_or_default();
                let name = args.get(1..).unwrap_or_default().join(" ");
                match func {
                    "window" => self.wm_call(h, "names.window", &[json!(if a == "active" { String::new() } else { a }), json!(name)]),
                    "ask" => self.wm_call(h, "names.ask", &[]),
                    "size" => self.wm_call(h, "names.size", &[json!(if a == "active" { String::new() } else { a }), json!(name)]),
                    "space" => self.wm_call(h, "names.space", &[json!(a.parse::<i32>().unwrap_or(0)), json!(name)]),
                    _ => {}
                }
                None
            }
            "spaces" if func == "sendTo" => {
                let n: i32 = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(0);
                self.wm_call(h, "spaces.sendWindowTo", &[json!(args.first().cloned().unwrap_or_default()), json!(n)]);
                None
            }
            "spaces" => {
                let arg = args.first().cloned().unwrap_or_default();
                tour_space_key(h, func);
                let mut io = self.io.take();
                self.spaces.key(&mut io, func, &arg);
                self.io.restore(io);
                None
            }
            "switcher" => {
                match func {
                    "step" => self.wm_call(h, "switcher.step", &[json!(args.first().and_then(|d| d.parse::<i64>().ok()).unwrap_or(1))]),
                    "commit" => self.wm_call(h, "switcher.commit", &[]),
                    "cancel" => self.wm_call(h, "switcher.cancel", &[]),
                    _ => {}
                }
                None
            }
            _ => None,
        }
    }

    fn config_changed(&mut self, h: &mut Host) {
        let mut io = self.io.take();
        self.stage.config_changed(h, &mut io);
        self.tiling.config_changed(h, &mut io);
        self.rules.config_changed(h, &mut io);
        self.apptheme.config_changed(h, &mut io);
        self.deco.config_changed(h, &mut io);
        self.modes.config_changed(h);
        self.findp.config_changed(h);
        spaceswitch::config_changed(h);
        self.spaces.config_changed(h, &mut io);
        self.io.restore(io);
        self.setups.publish(h); // (its switch, the apps never placed)
        self.spaces.resend(h); // (the always-shown count may have changed)
        self.settings_feed(h);
    }

    /// The glass plugin was loaded, loaded again or taken out: a fresh one has
    /// neither the window controls nor their style (24 Dec)
    fn plugin_changed(&mut self, h: &mut Host) {
        self.plugin_seen = h.st.shell.plugin;
        if self.plugin_seen {
            self.apptheme.plugin_ready(&self.io);
            self.deco.apply_controls(h);
        }
        // (nor the names' tags)
        self.tags_look = None;
        self.watch(h);
    }

    fn outputs_changed(&mut self, _h: &mut Host) {
        self.spaces.reconcile(&mut self.io, 250);
        self.tiling.refit_soon(&mut self.io);
    }

    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<Msg>() else { return };
        // (each step named in the timing log: tessera_core::perf's tripwire)
        use tessera_core::perf::time;
        match *m {
            Msg::Ev(name, data) => time(|| format!("event {name}"), || self.event(h, &name, &data)),
            Msg::Tick(key) => time(|| format!("tick {key}"), || self.tick(h, key)),
            Msg::Run(name, f) => time(
                || format!("answer {name}"),
                || {
                    let mut io = self.io.take();
                    f(self, h, &mut io);
                    self.tiling.placed(&mut io);
                    self.io.restore(io);
                },
            ),
        }
        time(|| "settings feed".into(), || self.settings_feed(h));
    }

    fn quit(&mut self, h: &mut Host) {
        self.desk.restore_desktop();
        self.spaces.quit();
        let _ = h;
    }
}

impl Io {
    /// The timers move out while something runs with `&mut Io` beside the service
    fn take(&mut self) -> Io {
        Io { post: self.post.clone(), timers: std::mem::take(&mut self.timers) }
    }
    fn restore(&mut self, other: Io) {
        // (timers armed meanwhile on `self` keep; the taken ones come back)
        for (k, t) in other.timers.0 {
            self.timers.0.entry(k).or_insert(t);
        }
    }
}
