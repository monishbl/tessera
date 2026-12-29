//! What every surface shares, and how surfaces plug in.
//!
//! A surface (the menu bar, the dock, the OSD…) is a `Part`: it lives in
//! src/surfaces/<name>/, makes its own layer surfaces and Slint components,
//! and hears about outputs, settings, data and its own messages through the
//! methods below. `Shell` is the common state: the look and settings from
//! config.json, the glass plugin, and the latest reading from every service
//! (src/services/), started the first time a part asks for it.
//!
//! Data: a service sends `Msg::Data(value)`; the shell keeps the newest value
//! of each type and calls every part's `data` with its TypeId; a part reads
//! it with `shell.get::<T>()`. Messages for one part: `Msg::Part(name, value)`.
//!
//! Talking with the QML shell (services/RustUi.qml), one JSON object a line
//! each way, so a panel drawn here opens and closes exactly as the QML one
//! did (its shortcut, IPC, Spotlight and Control Center all go through
//! Panels.show/toggle/close, and RustUi forwards those):
//!   stdin, commands for a part (`Part::command`), from the shell:
//!     {"cmd":"open","surface":"emoji","screen":"DP-1"}  Panels opened it there
//!     {"cmd":"close","surface":"emoji"}                 Panels closed it (another
//!                                                       panel opened, its shortcut again…)
//!     (any other "cmd" reaches the part too, the whole object in `Command::args`)
//!   stdout, events for the shell (`closed`, `ask`), besides surfaces/mod.rs's
//!   ready/unknown:
//!     {"src":"ui","kind":"closed","surface":"emoji"}    it closed itself (Esc, a
//!                                                       click outside, a pick):
//!                                                       Panels.close() if still open
//!     {"src":"ui","kind":"call","call":"clipboard.pin","args":[…]}
//!                                                       something only the shell
//!                                                       does (its state files,
//!                                                       Settings): RustUi.qml's
//!                                                       short list of calls
//! A panel moves with one line in its QML twin, its PanelLoader stepping aside
//! (`elsewhere: RustUi.drawing("<name>")`), and `command` here. stdin closing
//! still means the shell quit.

use crate::services::hypr::Glass;
use crate::theme::{self, Look};
use crate::wayland::{State, Surface};
use crate::Msg;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub struct Shell {
    pub look: Look,
    /// config.json, as last read
    pub cfg: serde_json::Value,
    pub glass: Glass,
    /// the glass plugin answered (Glass panels then draw on its glass)
    pub plugin: bool,
    pub tx: Sender<Msg>,
    /// what this process draws (--surfaces)
    pub surfaces: crate::surfaces::Surfaces,
    data: HashMap<TypeId, Box<dyn Any>>,
    started: HashSet<&'static str>,
    /// A service's reading while a window animates: handed to the parts a
    /// few per turn between frames instead of to all of them at once
    /// (runloop.rs; the binary's loop drains it). Off in loops that don't.
    pub defer_data: bool,
    pub deferred: std::collections::VecDeque<(&'static str, TypeId)>,
}

impl Shell {
    pub fn new(tx: Sender<Msg>, glass: Glass, surfaces: crate::surfaces::Surfaces) -> Self {
        set_loop_sender(tx.clone());
        let cfg = crate::saver::overlay(theme::read_json());
        crate::mainkey::set_config(&cfg);
        Self { look: theme::read(), cfg, glass, plugin: false, tx, surfaces, data: HashMap::new(), started: HashSet::new(), defer_data: false, deferred: Default::default() }
    }

    /// The newest reading of a service's type, if one came yet
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.data.get(&TypeId::of::<T>()).and_then(|b| b.downcast_ref())
    }

    /// Start a service (once, however many parts want it): its readings
    /// arrive as `data` calls. Names: crate::services::start
    pub fn want(&mut self, service: &'static str) {
        if self.started.insert(service) {
            crate::services::start(service, self.tx.clone());
            // (the tray's icons are looked up in the shell's icon index, icon_theme.rs)
            if service == "tray" || service == "hypr" {
                self.want("icons");
            }
        }
    }

    /// Fill a component's Theme global for the current look
    pub fn apply_theme(&self, t: &impl theme::ThemeGlobal) {
        theme::apply(t, &self.look, self.plugin);
    }

    /// A message to one part, from a callback (any thread)
    pub fn sender(&self, part: &'static str) -> impl Fn(Box<dyn Any + Send>) + Clone + 'static {
        let tx = self.tx.clone();
        move |m| {
            let _ = tx.send(Msg::Part(part, m));
        }
    }

    /// Every kind of reading held now (a part made again gets each:
    /// contain.rs). Events (is_event) aren't held: a part made again isn't
    /// handed the last notification or island call a second time.
    pub fn data_types(&self) -> Vec<TypeId> {
        self.data.keys().copied().filter(|t| !is_event(*t)).collect()
    }

    /// An event's value, gone once every part has had it (runloop.rs)
    pub fn forget(&mut self, id: TypeId) {
        self.data.remove(&id);
    }

    pub fn store(&mut self, value: Box<dyn Any + Send>) -> TypeId {
        let id = (*value).type_id();
        self.data.insert(id, value);
        id
    }
}

static LOOP_TX: std::sync::OnceLock<std::sync::Mutex<Sender<Msg>>> = std::sync::OnceLock::new();

/// The loop's channel, kept from the first Shell made (for work done on
/// the pool that answers by message without a State at hand: the
/// wallpaper's seed, theme.rs; a picture fetched for a part)
fn set_loop_sender(tx: Sender<Msg>) {
    let _ = LOOP_TX.set(std::sync::Mutex::new(tx));
}

/// A message to the loop from anywhere (None before a Shell was made)
pub fn loop_sender() -> Option<Sender<Msg>> {
    LOOP_TX.get().and_then(|t| t.lock().ok().map(|t| t.clone()))
}

/// Readings that are events, not states: each one counts, not only the
/// newest (a notification, a notification taken back, an island alert posted
/// then updated). They reach every part at once, in the order they came, even
/// while a window animates (runloop.rs): held back in the one-per-type store,
/// a second one in the same animation replaced the first, which was never
/// shown (audit #1)
pub fn is_event(id: TypeId) -> bool {
    id == TypeId::of::<crate::services::notify::Event>() || id == TypeId::of::<crate::services::bridge::IslandCall>()
}

/// A command from the shell for one part (a line on stdin)
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// what to do: "open", "close", or a part's own
    pub cmd: String,
    /// the part it's for (its name, as in the binary's surfaces::KNOWN)
    pub surface: String,
    /// the output it's for, when the shell said ("open": Panels.screen)
    pub screen: Option<String>,
    /// the whole object, for anything else a part's command carries
    pub args: serde_json::Value,
}

impl Command {
    /// One line from the shell; None for anything that isn't a command
    pub fn parse(line: &str) -> Option<Self> {
        Self::from_value(serde_json::from_str(line.trim()).ok()?).ok()
    }

    /// The same from a line already read as JSON (Err: not a command, the value back)
    pub fn from_value(v: serde_json::Value) -> Result<Self, serde_json::Value> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let (Some(cmd), Some(surface)) = (s("cmd"), s("surface")) else { return Err(v) };
        if cmd.is_empty() || surface.is_empty() {
            return Err(v);
        }
        let screen = s("screen").filter(|x| !x.is_empty());
        Ok(Self { cmd, surface, screen, args: v })
    }
}

/// Splits what comes on stdin into lines, keeping a partial last line for
/// the next read (a pipe can cut a line anywhere)
#[derive(Default)]
pub struct Lines(Vec<u8>);

impl Lines {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.0.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(i) = self.0.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.0.drain(..=i).collect();
            out.push(String::from_utf8_lossy(&line[..line.len() - 1]).into_owned());
        }
        // (a megabyte without a newline: not a protocol we speak)
        if self.0.len() > 1 << 20 {
            self.0.clear();
        }
        out
    }
}

/// An event for the shell: `{"src":"ui","kind":…, …}`
pub fn event(kind: &str, mut fields: serde_json::Value) -> String {
    let mut v = serde_json::json!({"src": "ui", "kind": kind});
    if let (Some(o), Some(f)) = (v.as_object_mut(), fields.as_object_mut()) {
        o.append(f);
    }
    v.to_string()
}

/// Say it to the shell (a line on stdout)
pub fn tell(kind: &str, fields: serde_json::Value) {
    use std::io::Write;
    // (standalone: no QML reads stdout; the host gets every event. The
    // notifications surface's list and Notification Center's acts go to
    // host-desktop by their kind; the rest (closed, osd, session, lock,
    // ready…) to host-shell as "ui" with the kind inside)
    if crate::host::standalone() {
        let routed = if matches!(kind, "notifications" | "nc") {
            crate::host::route_ask(kind, &fields)
        } else {
            let mut e = if fields.is_object() { fields.clone() } else { serde_json::json!({ "value": fields }) };
            e["kind"] = serde_json::json!(kind);
            crate::host::route_ask("ui", &e)
        };
        if routed {
            return;
        }
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", event(kind, fields));
    let _ = out.flush();
}

/// A panel closed itself: the shell's Panels follows (Panels.close() while
/// it's still the open one)
pub fn closed(surface: &str) {
    crate::wayland::note_layer_change();
    tell("closed", serde_json::json!({"surface": surface}));
}

/// Ask the shell to do something it owns (RustUi.qml's list of calls)
pub fn ask(call: &str, args: serde_json::Value) {
    if crate::wayland::wakes_on() {
        eprintln!("ask {call} at {}", crate::util::now_ms());
    }
    // (standalone: the host answers, crate::host)
    if crate::host::route_ask(call, &args) {
        return;
    }
    tell("call", serde_json::json!({"call": call, "args": args}));
}

/// A surface of the shell, drawn in Rust. Every method has a default: a part
/// implements what it needs. `st` is the platform (layer surfaces, outputs,
/// the seat) and `st.shell` the shared state.
#[allow(unused_variables)]
pub trait Part {
    fn name(&self) -> &'static str;
    /// The platform is up: ask for services, make what doesn't follow outputs
    fn start(&mut self, st: &mut State) {}
    /// An output appeared (or one it skipped is wanted after a settings change)
    fn output_added(&mut self, st: &mut State, output: &WlOutput, name: &str) {}
    fn output_removed(&mut self, st: &mut State, name: &str) {}
    /// config.json changed (st.shell.cfg and .look are already the new ones);
    /// `look`: the look itself changed (colours, Glass/Material)
    fn config_changed(&mut self, st: &mut State, look: bool) {}
    /// The glass plugin was found or lost (st.shell.plugin). By default as a
    /// changed look: a window made ahead kept the theme it was made with, so
    /// without the plugin the power dialog had no card at all (24 Dec)
    fn plugin_changed(&mut self, st: &mut State) {
        self.config_changed(st, true);
    }
    /// A service's new reading (read it with st.shell.get::<T>())
    fn data(&mut self, st: &mut State, what: TypeId) {}
    /// This kind of reading can't wait while a window animates (runloop's
    /// deferral): the part gets it at once. The menu bar's highlight of the
    /// item whose panel is closing fades with the panel, as the QML's
    /// binding to Panels does, not two frames into it.
    fn urgent_data(&self, what: TypeId) -> bool {
        false
    }
    /// Its own message (Msg::Part with its name)
    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {}
    /// A command from the shell (stdin) with its name: "open" (on
    /// `cmd.screen`), "close", or its own
    fn command(&mut self, st: &mut State, cmd: &Command) {}
    /// One of its surfaces lost the keyboard (another window was clicked)
    fn keyboard_left(&mut self, st: &mut State, surface: &Rc<Surface>) {}
    /// Caps Lock or the keyboard layout changed (crate::keystate::now()):
    /// a password field's hint follows
    fn keys_changed(&mut self, st: &mut State) {}
    /// A button went down on one of the shell's surfaces (any part's), just
    /// before that surface hears it: a part's own popup closes on a press
    /// elsewhere without leaning on the compositor's popup grab (Hyprland's
    /// counts the popup's parent window as inside it)
    fn pointer_pressed(&mut self, st: &mut State, surface: &Rc<Surface>) {}
    /// A button went down outside the bounds of the surface that has the
    /// pointer: Hyprland 0.56 keeps the pointer with a layer that holds the
    /// keyboard exclusively (an open panel) even over another screen, and
    /// sends the press there, at a position off the window. Slint doesn't
    /// hear it; a part's popover closes (outside.rs)
    fn pointer_pressed_outside(&mut self, st: &mut State, surface: &Rc<Surface>) {}
    /// The compositor closed one of its surfaces
    fn surface_closed(&mut self, st: &mut State, surface: &Rc<Surface>) {}
    /// A drag and drop over one of its surfaces that takes drops
    /// (`State::accept_drops`, src/dnd.rs): it came, moved, left, or was let
    /// go. During the call `st.refuse_drop()` says "not here" (the drag shows
    /// it can't drop)
    fn drag(&mut self, st: &mut State, surface: &Rc<Surface>, ev: &crate::dnd::Drag) {}
    /// After each turn of the loop, once drawn: glass shapes, accessibility
    fn after_frame(&mut self, st: &mut State) {}
    /// Once, a few seconds after the first frame, with the loop idle: make
    /// the windows it keeps while closed (made, unmapped: `Surface::hide`), so
    /// the first open doesn't build them (the QML compiles its panels at
    /// start; making one here took a few hundred ms on the first open)
    fn prewarm(&mut self, st: &mut State) {}
    /// Its accessibility trees (for AT-SPI's actions)
    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        Vec::new()
    }
    /// SIGUSR1: frame statistics
    fn stats(&self) {}
    /// On the way out: leave nothing behind (glass shapes)
    fn quit(&mut self, st: &mut State) {}
    /// It panicked (contain.rs) and is about to be dropped and made again:
    /// what the new one should carry on with (`contain::take_handed` in its
    /// `start`). The lock hands over its session lock: dropping one that's
    /// locked would end the connection, and a locked session is never left
    /// without its screen
    fn hand_over(&mut self) -> Option<Box<dyn Any>> {
        None
    }
}

impl State {
    /// Call every part, each with the whole state (parts are taken out while
    /// they run, so a part can use the platform freely). One that panics is
    /// caught, skipped and made again (contain.rs)
    pub fn each_part(&mut self, mut f: impl FnMut(&mut dyn Part, &mut State)) {
        let mut parts = std::mem::take(&mut self.parts);
        for p in parts.iter_mut() {
            let n = p.name();
            crate::perf::time(|| format!("part {n}"), || crate::contain::guard(n, || f(p.as_mut(), self)));
        }
        parts.append(&mut self.parts);
        self.parts = parts;
    }

    /// Where a panel opens when nothing says: the focused output (Hyprland's),
    /// else the first (for Part::prewarm)
    pub fn likely_output(&self) -> Option<String> {
        let outs = self.outputs_now();
        let focused = self.shell.get::<crate::services::hypr::Snapshot>().map(|s| s.focused.clone()).unwrap_or_default();
        outs.iter().find(|(_, n)| *n == focused).or(outs.first()).map(|(_, n)| n.clone())
    }

    /// The `i`th part's prewarm (src/main.rs runs them one per idle turn)
    pub fn prewarm_part(&mut self, i: usize) -> bool {
        let Some(name) = self.parts.get(i).map(|p| p.name()) else { return false };
        let t = std::time::Instant::now();
        self.part(name, |p, st| p.prewarm(st));
        if crate::perf::on() && t.elapsed().as_millis() > 2 {
            eprintln!("debug: prewarm {name} {} ms", t.elapsed().as_millis());
        }
        true
    }

    pub fn part(&mut self, name: &str, f: impl FnOnce(&mut dyn Part, &mut State)) {
        let mut parts = std::mem::take(&mut self.parts);
        if let Some(p) = parts.iter_mut().find(|p| p.name() == name) {
            let n = p.name();
            crate::perf::time(|| format!("part {name}"), || crate::contain::guard(n, || f(p.as_mut(), self)));
        } else if parts.is_empty() && crate::env::is_set("DEBUG") {
            // (the list is out while a part runs: a part calling this from its
            // own code reaches nothing; State::send_part does)
            eprintln!("debug: part {name} not found (called from inside a part? use send_part)");
        }
        parts.append(&mut self.parts);
        self.parts = parts;
    }

    /// A message for the part `name`, handed over right after the current
    /// call (from inside a part, where State::part reaches no other part)
    pub fn send_part(&self, name: &'static str, m: Box<dyn std::any::Any + Send>) {
        let _ = self.tx.send(Msg::Part(name, m));
    }

    /// Every output there is now, by name (not one that is being removed)
    pub fn outputs_now(&self) -> Vec<(WlOutput, String)> {
        self.outputs.outputs().filter(|o| self.output_going.as_ref() != Some(o)).filter_map(|o| self.outputs.info(&o).and_then(|i| i.name).map(|n| (o, n))).collect()
    }

    pub fn output_named(&self, name: &str) -> Option<WlOutput> {
        self.outputs_now().into_iter().find(|(_, n)| n == name).map(|(o, _)| o)
    }

    /// config.json changed (or battery saver came or went, saver.rs: the
    /// settings shown with Reduce motion on): read it, tell every part
    pub fn config_changed(&mut self) {
        self.shell.cfg = crate::saver::overlay(theme::read_json());
        crate::mainkey::set_config(&self.shell.cfg);
        let look = theme::read();
        let changed = look != self.shell.look;
        // (Material draws no glass: what Glass left on screen goes first)
        if changed && look.material && !self.shell.look.material {
            self.shell.glass.clear_all();
        }
        self.shell.look = look;
        self.each_part(|p, st| p.config_changed(st, changed));
        // (a new look: every window drawn whole once, not only what its
        // tracking says changed: egl.rs's partial redraw has a safety net)
        if changed {
            self.redraw_everything();
        }
    }

    /// Every window's next frame drawn whole
    pub fn redraw_everything(&self) {
        for s in &self.surfaces {
            s.redraw_all();
        }
    }

    /// A line from the shell: a command, to the part it names
    pub fn command(&mut self, cmd: Command) {
        if crate::env::is_set("DEBUG") {
            eprintln!("debug: command {} {}", cmd.cmd, cmd.surface);
        }
        let name = cmd.surface.clone();
        if cmd.cmd == "open" || cmd.cmd == "close" {
            crate::wayland::note_layer_change();
        }
        crate::perf::time(|| format!("command {} {}", cmd.cmd, cmd.surface), || self.part(&name, |p, st| p.command(st, &cmd)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn commands_from_the_shell() {
        let c = Command::parse(r#"{"cmd":"open","surface":"emoji","screen":"DP-1"}"#).unwrap();
        assert_eq!((c.cmd.as_str(), c.surface.as_str(), c.screen.as_deref()), ("open", "emoji", Some("DP-1")));
        let c = Command::parse(r#" {"cmd":"close","surface":"clipboard"} "#).unwrap();
        assert_eq!((c.cmd.as_str(), c.screen), ("close", None));
        // a part's own command keeps everything it carried
        let c = Command::parse(r#"{"cmd":"query","surface":"emoji","text":"cat","screen":""}"#).unwrap();
        assert_eq!((c.args["text"].as_str(), c.screen), (Some("cat"), None));
        for bad in ["", "open emoji", "{}", r#"{"cmd":"open"}"#, r#"{"surface":"emoji"}"#, r#"{"cmd":"","surface":"emoji"}"#, r#"{"cmd":1,"surface":"emoji"}"#, "[1]"] {
            assert_eq!(Command::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn lines_cut_anywhere_come_out_whole() {
        let mut l = Lines::default();
        assert!(l.feed(br#"{"cmd":"op"#).is_empty());
        assert_eq!(l.feed(b"en\"}\n{\"a\":1}\n{\"b"), vec![r#"{"cmd":"open"}"#.to_string(), r#"{"a":1}"#.to_string()]);
        assert_eq!(l.feed(b"\":2}\n"), vec![r#"{"b":2}"#.to_string()]);
        assert!(l.feed(b"").is_empty());
        // (not UTF-8: replaced, never a panic)
        assert_eq!(l.feed(b"\xff\n").len(), 1);
    }

    #[test]
    fn events_are_every_one_not_the_newest() {
        // (notifications and island calls: each reaches every part, and a
        // part made again isn't handed the last one again)
        assert!(is_event(TypeId::of::<crate::services::notify::Event>()));
        assert!(is_event(TypeId::of::<crate::services::bridge::IslandCall>()));
        assert!(!is_event(TypeId::of::<crate::services::bridge::ShellState>()));
        assert!(!is_event(TypeId::of::<crate::services::mpris::Players>()));
    }

    #[test]
    fn events_for_the_shell() {
        let e: serde_json::Value = serde_json::from_str(&event("closed", json!({"surface": "emoji"}))).unwrap();
        assert_eq!(e, json!({"src": "ui", "kind": "closed", "surface": "emoji"}));
        let e: serde_json::Value = serde_json::from_str(&event("call", json!({"call": "clipboard.pin", "args": [{"id": "3"}]}))).unwrap();
        assert_eq!((e["src"].as_str(), e["args"][0]["id"].as_str()), (Some("ui"), Some("3")));
    }
}
