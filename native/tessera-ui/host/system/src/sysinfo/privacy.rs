//! shell/services/Privacy.qml: who is using the microphone, the camera or
//! your location, and who is sharing the screen (the menu bar's privacy dots
//! and the island's "Sharing screen" activity).
//!   mic       PipeWire/PulseAudio recording streams (not monitors), looked at
//!             again 150 ms after `pactl subscribe` reports a change
//!   camera    assets/scripts/camera.sh (watch.sh), or `privacy.camera [apps]`
//!             from the events service
//!   location  assets/scripts/location.sh, or `privacy.location [apps]`
//!   screen    assets/scripts/screenshare.sh (PipeWire's graph), or
//!             `privacy.screenshare [graph]`; Hyprland's screencast event only
//!             hints at WHAT is shared (resolved with hyprctl on a thread)
//! Published on the bus as "privacy" (the QML property names, computed ones
//! too) and into the shell's state as privacy.{any,camera,mic,location,share}
//! (the menu bar's bridge says the same).
//! Calls: privacy.stopSharing, privacy.camera, privacy.location,
//! privacy.screenshare, privacy.pulseEvent [line], privacy.stopMic [app]
//! (its recording streams cut: pactl kill-source-output), privacy.quitApp
//! [mic|camera, app] (SIGTERM to the app, only yours and never the shell or
//! the session), privacy.clearHistory.
//! Each change is written to the 7-day history (privacy_log.rs), published
//! as the bus's privacy.recent (Settings → Privacy & Security), and an app
//! starting on the microphone or camera pops the island for a moment
//! (island kind "privacy": Settings → Notifications & Island).

use super::helpers::{self, Tick, Ticker, Tx};
use super::privacy_log::{self, Entry};
use crate::util;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::time::Duration;
use tessera_core::host::{Host, Service};

/// A name as the dots show it: "Firefox", "An app" when empty
pub fn nice(name: &str) -> String {
    let n = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".bin")).unwrap_or(name);
    let mut c = n.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => "An app".into(),
    }
}

/// A location client as the dot names it ("?" is unknown)
pub fn location_name(a: &str) -> String {
    location_name_with(a, &|id| tessera_core::util::desktop_name(id))
}

/// location_name, `desktop` naming a desktop file id (its Name=): GeoClue's
/// DesktopId is the app's desktop file, so "org.gnome.Maps" says "Maps" and
/// "firefox" "Firefox" as the app calls itself; an id with no desktop file
/// is named from its last part. (GeoClue says nothing else of a client: no
/// pid, and it refuses to start one without a DesktopId, so "?" is only a
/// client seen before it had said its id.)
pub fn location_name_with(a: &str, desktop: &dyn Fn(&str) -> Option<String>) -> String {
    let id = a.trim();
    if id == "?" || id.is_empty() {
        return "An app".into();
    }
    let id = id.strip_suffix(".desktop").unwrap_or(id);
    if let Some(n) = desktop(id).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
        return n;
    }
    nice(id.rsplit('.').next().unwrap_or(""))
}

/// What a camera.sh / location.sh line says: "[a,b]" -> ["a","b"]
pub fn list_line(line: &str) -> Vec<String> {
    line.trim_start_matches('[').trim_end_matches(']').split(',').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// The shell's own programs: their recording streams aren't "an app"
const OURS: &[&str] = &["tessera-ui", "tessera-shell", "quickshell", "qs"];
/// Volume controls whose level meters ("Peak detect" streams) aren't recording
const MIXERS: &[&str] = &["pavucontrol", "pavucontrol-qt", "pwvucontrol", "plasmashell", "systemsettings", "kmix", "gnome-control-center", "gnome-shell", "mate-volume-control", "xfce4-panel"];
/// The sound servers and portals themselves: a pid that's theirs says nothing of the app
const SERVERS: &[&str] = &["pipewire", "pipewire-pulse", "wireplumber", "pulseaudio", "xdg-desktop-portal", "xdg-desktop-portal-hyprland", "xdg-desktop-portal-gnome", "xdg-desktop-portal-kde", "xdg-desktop-portal-wlr"];

/// The real program behind a process: /proc/<pid>/exe's file name (None:
/// gone, or not ours to read)
pub fn exe_name(pid: i64) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let p = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let n = p.file_name()?.to_string_lossy().into_owned();
    Some(n.strip_suffix(" (deleted)").map(str::to_string).unwrap_or(n))
}

/// A pid property, as a string or a number (0: none)
fn pid_prop(p: &Value, k: &str) -> i64 {
    p[k].as_str().and_then(|s| s.trim().parse::<i64>().ok()).or_else(|| p[k].as_i64()).unwrap_or(0)
}

/// The program behind a stream: what the sound server saw on the socket
/// (pipewire.sec.pid, which a client can't set; the stream's, then its
/// client's), else what the client says (application.process.id); a
/// server's or portal's own pid is passed over. None: not known.
fn real_program(props: &[&Value], exe: &dyn Fn(i64) -> Option<String>) -> Option<String> {
    real_process(props, exe).map(|r| r.1)
}

/// real_program, with the pid it was found by
fn real_process(props: &[&Value], exe: &dyn Fn(i64) -> Option<String>) -> Option<(i64, String)> {
    for k in ["pipewire.sec.pid", "application.process.id"] {
        for p in props {
            let pid = pid_prop(p, k);
            if let Some(n) = exe(pid) {
                if !SERVERS.contains(&n.as_str()) {
                    return Some((pid, n));
                }
            }
        }
    }
    None
}

/// The recording streams of `pactl -f json list source-outputs` + `list
/// sources short` + `list clients` output: (apps, streams [{name, bin, pid}])
pub fn parse_mic(text: &str) -> (Vec<String>, Vec<Value>) {
    parse_mic_with(text, &exe_name)
}

/// parse_mic, `exe` naming a pid's program. Whether a stream is the shell's
/// own, or a volume control's level meter, is decided by the program really
/// behind it, never by names the client chose (media.name,
/// application.process.binary: #617)
pub fn parse_mic_with(text: &str, exe: &dyn Fn(i64) -> Option<String>) -> (Vec<String>, Vec<Value>) {
    let parts: Vec<&str> = text.split('\n').filter(|l| l.trim().starts_with('[')).collect();
    let outs: Vec<Value> = parts.first().and_then(|p| serde_json::from_str(p).ok()).unwrap_or_default();
    let sources: Vec<Value> = parts.get(1).and_then(|p| serde_json::from_str(p).ok()).unwrap_or_default();
    let clients: Vec<Value> = parts.get(2).and_then(|p| serde_json::from_str(p).ok()).unwrap_or_default();
    let monitors: Vec<&Value> = sources.iter().filter(|s| s["name"].as_str().unwrap_or("").ends_with(".monitor")).map(|s| &s["index"]).collect();
    let null = Value::Null;
    let mut apps: Vec<String> = Vec::new();
    let mut streams = Vec::new();
    for o in &outs {
        let p = &o["properties"];
        let bin = p["application.process.binary"].as_str().unwrap_or("");
        if monitors.contains(&&o["source"]) {
            continue;
        }
        let client = clients.iter().find(|c| !o["client"].is_null() && c["index"].to_string().trim_matches('"') == o["client"].to_string().trim_matches('"')).map_or(&null, |c| &c["properties"]);
        let (real_pid, real) = real_process(&[p, client], exe).unwrap_or_default();
        let ours = OURS.contains(&real.as_str());
        let meter = p["media.name"] == "Peak detect" && MIXERS.contains(&real.as_str());
        if ours || meter {
            continue;
        }
        let aname = p["application.name"].as_str().unwrap_or("");
        let n = nice(if aname.is_empty() { bin } else { aname });
        if !apps.contains(&n) {
            apps.push(n.clone());
        }
        let pid = p["application.process.id"].as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| p["application.process.id"].as_i64()).unwrap_or(0);
        // (index: the stream, for Stop; realPid: the program the sound
        // server saw, for Quit; app: the name the menu shows)
        streams.push(json!({"name": aname, "bin": bin, "pid": pid, "index": o["index"], "realPid": real_pid, "real": real, "app": n}));
    }
    (apps, streams)
}

fn props<'a>(o: &'a Value) -> &'a Value {
    &o["info"]["props"]
}

/// The shares in a PipeWire graph (Privacy.readGraph), given what was known
/// (to keep a share's start and target) and the hint for new ones
pub fn read_graph(graph: &[Value], known: &[Value], hint: (String, bool), now: f64) -> Vec<Value> {
    read_graph_with(graph, known, hint, now, &exe_name)
}

/// read_graph, `exe` naming a pid's program
pub fn read_graph_with(graph: &[Value], known: &[Value], hint: (String, bool), now: f64, exe: &dyn Fn(i64) -> Option<String>) -> Vec<Value> {
    let null = Value::Null;
    let by_id = |id: &Value| graph.iter().find(|o| &o["id"] == id).unwrap_or(&null);
    let links: Vec<&Value> = graph.iter().filter(|o| o["type"].as_str().unwrap_or("").ends_with(":Link") && o["info"].is_object() && o["info"]["state"] != "error").collect();
    let mut out = Vec::new();
    for n in graph {
        if !n["type"].as_str().unwrap_or("").ends_with(":Node") || !props(n)["node.name"].as_str().unwrap_or("").starts_with("xdph-streaming-") {
            continue;
        }
        let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
        // (Tessera's own screen recorder, through the portal, isn't a share)
        let mine: Vec<&&Value> = links
            .iter()
            .filter(|l| {
                if l["info"]["output-node-id"] != n["id"] {
                    return false;
                }
                let pp = props(by_id(&l["info"]["input-node-id"]));
                let cp = props(by_id(&pp["client.id"]));
                // (the recorder by the program really receiving, exactly:
                // never a name containing "gsr": #617)
                real_program(&[pp, cp], exe).as_deref() != Some("gpu-screen-recorder")
            })
            .collect();
        if mine.is_empty() {
            continue; // a stream nobody receives (yet): not shared
        }
        // The receiving app: its node's name, else its client's
        let names: Vec<String> = mine
            .iter()
            .map(|l| {
                let pp = props(by_id(&l["info"]["input-node-id"]));
                let cp = props(by_id(&pp["client.id"]));
                for (a, k) in [(pp, "application.name"), (cp, "application.name"), (pp, "application.process.binary"), (cp, "application.process.binary"), (pp, "node.name")] {
                    if !s(a, k).is_empty() {
                        return s(a, k);
                    }
                }
                String::new()
            })
            .filter(|x| !x.is_empty())
            .collect();
        let was = known.iter().find(|x| x["node"] == n["id"]);
        let (target, window) = match was {
            Some(w) => (w["target"].as_str().unwrap_or("").to_string(), w["window"].as_bool().unwrap_or(false)),
            None => hint.clone(),
        };
        out.push(json!({
            "node": n["id"],
            "app": names.first().map(|x| nice(x)).unwrap_or_else(|| "An app".into()),
            "target": target,
            "window": window,
            "links": mine.iter().map(|l| l["id"].clone()).collect::<Vec<_>>(),
            "started": was.map(|w| w["started"].clone()).unwrap_or(json!(now)),
        }));
    }
    out
}

/// The history read again, its list said to the service
fn send_recent(tx: &Tx, p: &std::path::Path, in_use: &[(&'static str, Vec<String>)]) {
    let now = helpers::now_ms() as i64;
    let es = privacy_log::load(p, now);
    tx(Box::new(Ev::Recent(privacy_log::recent(&es, now, in_use))));
}

enum Ev {
    Pulse(String),
    Mic(String),
    Camera(Vec<String>),
    Location(Vec<String>),
    Graph(Vec<Value>),
    ShareDead,
    /// camera.sh / location.sh ended (watch.sh killed, a bash error, gdbus missing)
    CameraDead,
    LocationDead,
    CastRaw(String),
    Cast { at: f64, target: String, window: bool },
    /// the history's list for Settings, read again
    Recent(Value),
    /// an app started on the microphone or camera: its alert, its icon found
    Alert { res: &'static str, app: String, picture: String },
}

#[derive(Default)]
struct LastCast {
    owner: String,
    name: String,
    at: f64,
    target: String,
    window: bool,
}

pub struct Privacy {
    tx: Option<Tx>,
    mic_apps: Vec<String>,
    mic_streams: Vec<Value>,
    camera_apps: Vec<String>,
    location_apps: Vec<String>,
    shares: Vec<Value>,
    last_cast: Option<LastCast>,
    stopping: bool,
    stop_failed: bool,
    mic_refresh: Ticker,
    share_retry: Ticker,
    stop_check: Ticker,
    mic_busy: bool,
    camera_retry: Ticker,
    location_retry: Ticker,
    /// (when each watcher started, its quick ends in a row): the rest before
    /// it starts again grows while it keeps ending at once
    camera_run: (f64, u32),
    location_run: (f64, u32),
    share_run: (f64, u32),
    /// a microphone look asked for while one ran: another follows it
    mic_again: bool,
    /// camera.sh's names as it said them (Quit finds the processes by them)
    camera_raw: Vec<String>,
    /// the apps last written to the history, per resource
    logged: HashMap<&'static str, Vec<String>>,
    /// the resources read once already (their first reading, the apps
    /// using them when the shell started, pops nothing)
    heard: HashSet<&'static str>,
    /// "res\napp" -> when it was last seen starting or stopping (alert_due)
    seen: HashMap<String, f64>,
    /// the history's list for Settings (privacy_log::recent)
    recent: Value,
}

/// After a watcher that started at `started` ended at `now` having ended
/// quickly `quick` times in a row before: (the quick ends now, the rest in
/// ms before starting it again: 5 s, doubling per quick end, at most 5 min)
pub fn rest_after_end(started: f64, now: f64, quick: u32) -> (u32, u64) {
    let quick = if now - started < 60_000.0 { quick + 1 } else { 0 };
    (quick, crate::net::pulse_events::rest_ms(5000, quick.saturating_sub(1), 300_000))
}

// ── Alerts ───────────────────────────────────────────────────────────────

/// An app that started (or stopped) on the microphone or camera this long
/// ago doesn't pop the island again (a call app opening and closing its
/// microphone as you join and leave)
pub const ALERT_QUIET_MS: f64 = 60_000.0;
/// How long the island shows it
pub const ALERT_MS: u64 = 3500;

/// Is an app's start news, given when it was last seen starting or stopping
pub fn alert_due(last: Option<f64>, now: f64) -> bool {
    last.map_or(true, |l| now - l >= ALERT_QUIET_MS)
}

/// The island's alert for an app starting on the microphone or camera:
/// short (ALERT_MS), "Show" opens the privacy menu; `picture` the app's
/// icon when one was found. Its kind "privacy" is the gate (Settings →
/// Notifications & Island), and the island keeps it out over a fullscreen
/// app in "Only important" mode, as every other kind
pub fn alert_event(res: &str, app: &str, picture: &str) -> Value {
    let (what, icon, color) = if res == "camera" { ("Using the camera", "video-camera", "#30D158") } else { ("Using the microphone", "microphone", "#FF9F0A") };
    let mut e = json!({
        "kind": "privacy", "gate": "privacy", "icon": icon, "color": color,
        "title": app, "subtitle": what,
        "action": "Show", "onAction": {"call": "panels.show", "args": ["privacyMenu"]},
    });
    if !picture.is_empty() {
        e["picture"] = json!(picture);
    }
    e
}

/// An app's icon as a file the island can draw (it decodes pictures, not
/// SVG): by its desktop file's Icon=, else by the names given
pub fn icon_file(names: &[String]) -> Option<String> {
    for n in names.iter().filter(|n| !n.is_empty()) {
        let icon = tessera_core::util::desktop_field(n, "Icon").unwrap_or_else(|| n.to_lowercase());
        let found = if icon.starts_with('/') { Some(std::path::PathBuf::from(&icon)) } else { tessera_core::icon_theme::find(&icon, None) };
        if let Some(p) = found.filter(|p| p.is_file() && !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))) {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

// ── Stop and Quit ────────────────────────────────────────────────────────

/// The recording streams of an app (as the menu names it) that Stop cuts:
/// never one of the shell's own
pub fn mic_indices(streams: &[Value], app: &str) -> Vec<i64> {
    streams
        .iter()
        .filter(|s| s["app"].as_str() == Some(app) && !OURS.contains(&s["real"].as_str().unwrap_or("")))
        .filter_map(|s| s["index"].as_i64().or_else(|| s["index"].as_str().and_then(|x| x.parse().ok())))
        .filter(|i| *i >= 0)
        .collect()
}

/// The pids an app's recording streams come from (the program the sound
/// server saw, else what the app said)
pub fn mic_pids(streams: &[Value], app: &str) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for s in streams.iter().filter(|s| s["app"].as_str() == Some(app)) {
        let pid = s["realPid"].as_i64().filter(|p| *p > 0).or_else(|| s["pid"].as_i64()).unwrap_or(0);
        if pid > 0 && !out.contains(&pid) {
            out.push(pid);
        }
    }
    out
}

/// A process, as /proc says it
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proc {
    pub pid: i64,
    pub ppid: i64,
    pub uid: u32,
    pub comm: String,
    pub exe: String,
}

/// The parent in /proc/<pid>/stat (after the name, which may hold anything)
pub fn stat_ppid(stat: &str) -> Option<i64> {
    stat[stat.rfind(')')? + 1..].split_whitespace().nth(1)?.parse().ok()
}

/// The real uid in /proc/<pid>/status
pub fn status_uid(status: &str) -> Option<u32> {
    status.lines().find_map(|l| l.strip_prefix("Uid:")).and_then(|r| r.split_whitespace().next()?.parse().ok())
}

fn read_proc(pid: i64) -> Option<Proc> {
    let d = format!("/proc/{pid}");
    Some(Proc {
        pid,
        ppid: stat_ppid(&std::fs::read_to_string(format!("{d}/stat")).ok()?)?,
        uid: status_uid(&std::fs::read_to_string(format!("{d}/status")).ok()?)?,
        comm: std::fs::read_to_string(format!("{d}/comm")).unwrap_or_default().trim().to_string(),
        exe: exe_name(pid).unwrap_or_default(),
    })
}

/// Every process there is
fn procs() -> Vec<Proc> {
    std::fs::read_dir("/proc")
        .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<i64>().ok())).filter_map(read_proc).collect())
        .unwrap_or_default()
}

/// Programs Quit never ends, whoever asks: the session, the compositor, the
/// buses, the sound server and portals, and the shell itself
const KEEP_ALIVE: &[&str] = &[
    "systemd", "init", "dbus-daemon", "dbus-broker", "dbus-broker-launch", "Hyprland", "hyprland", "Xwayland", "sway", "niri", "kwin_wayland", "gnome-shell", "mutter", "greetd", "login", "sddm", "gdm", "agetty",
    "sshd", "polkitd", "uwsm", "gnome-keyring-daemon", "kwalletd5", "kwalletd6", "hyprlock", "swaylock",
];

fn kept_alive(name: &str) -> bool {
    !name.is_empty() && (KEEP_ALIVE.contains(&name) || OURS.contains(&name) || SERVERS.contains(&name) || name.starts_with("tessera") || name.starts_with("xdg-desktop-portal"))
}

/// May Quit end this process: yours (and you're not root), not the shell
/// nor anything it runs under (the compositor, the session), not a system
/// program, not pid 1
pub fn may_quit(p: &Proc, me_pid: i64, me_uid: u32, ancestors: &[i64]) -> bool {
    p.pid > 1 && p.pid != me_pid && !ancestors.contains(&p.pid) && me_uid != 0 && p.uid == me_uid && !kept_alive(&p.comm) && !kept_alive(&p.exe)
}

/// The processes `pid` runs under (its parent, theirs…)
pub fn ancestors(pid: i64, procs: &[Proc]) -> Vec<i64> {
    let mut out = Vec::new();
    let mut cur = pid;
    for _ in 0..64 {
        let Some(p) = procs.iter().find(|p| p.pid == cur) else { break };
        if p.ppid <= 0 || out.contains(&p.ppid) {
            break;
        }
        out.push(p.ppid);
        cur = p.ppid;
    }
    out
}

fn same_program(a: &Proc, b: &Proc) -> bool {
    if !a.exe.is_empty() && !b.exe.is_empty() {
        a.exe == b.exe
    } else {
        !a.comm.is_empty() && a.comm == b.comm
    }
}

/// The app a process belongs to: up through its parents while they're the
/// same program as yours (a browser's tab process → the browser)
pub fn root_of(pid: i64, procs: &[Proc]) -> i64 {
    let mut cur = pid;
    for _ in 0..64 {
        let Some(p) = procs.iter().find(|p| p.pid == cur) else { break };
        match procs.iter().find(|q| q.pid == p.ppid) {
            Some(parent) if parent.pid > 1 && parent.uid == p.uid && same_program(parent, p) => cur = parent.pid,
            _ => break,
        }
    }
    cur
}

/// Does a process go by a camera user's name (camera.sh's: a process name,
/// or the app name PipeWire was told), case aside; /proc's comm is cut at
/// 15 characters
pub fn names_match(raw: &str, p: &Proc) -> bool {
    let r = raw.trim().to_lowercase();
    if r.is_empty() {
        return false;
    }
    let short: String = r.chars().take(15).collect();
    p.exe.to_lowercase() == r || p.comm.to_lowercase() == short
}

/// What Quit ends for these pids: each one's app (root_of), once, those it
/// may (may_quit)
pub fn quit_targets(pids: &[i64], procs: &[Proc], me_pid: i64, me_uid: u32) -> Vec<i64> {
    let anc = ancestors(me_pid, procs);
    let mut out: Vec<i64> = Vec::new();
    for &pid in pids {
        let root = root_of(pid, procs);
        if out.contains(&root) {
            continue;
        }
        if procs.iter().find(|p| p.pid == root).is_some_and(|p| may_quit(p, me_pid, me_uid, &anc)) {
            out.push(root);
        }
    }
    out
}

/// The processes going by a camera user's names whose parent doesn't (the
/// app, not each of its helpers)
pub fn camera_pids(raw: &[String], procs: &[Proc]) -> Vec<i64> {
    let hit = |p: &Proc| raw.iter().any(|r| names_match(r, p));
    procs.iter().filter(|p| hit(p) && !procs.iter().any(|q| q.pid == p.ppid && hit(q))).map(|p| p.pid).collect()
}

impl Default for Privacy {
    fn default() -> Self {
        Self {
            tx: None,
            mic_apps: vec![],
            mic_streams: vec![],
            camera_apps: vec![],
            location_apps: vec![],
            shares: vec![],
            last_cast: None,
            stopping: false,
            stop_failed: false,
            mic_refresh: Ticker::new("micRefresh"),
            share_retry: Ticker::new("shareRetry"),
            stop_check: Ticker::new("stopCheck"),
            mic_busy: false,
            camera_retry: Ticker::new("cameraRetry"),
            location_retry: Ticker::new("locationRetry"),
            camera_run: (0.0, 0),
            location_run: (0.0, 0),
            share_run: (0.0, 0),
            mic_again: false,
            camera_raw: vec![],
            logged: HashMap::new(),
            heard: HashSet::new(),
            seen: HashMap::new(),
            recent: json!([]),
        }
    }
}

impl Privacy {
    fn indicator(h: &Host) -> String {
        h.cfg()["privacy"]["screenShareIndicator"].as_str().unwrap_or("island").to_string()
    }

    /// Publish the computed properties (bus + shell state)
    fn publish(&mut self, h: &mut Host) {
        let shared = !self.shares.is_empty();
        let ind = Self::indicator(h);
        let enabled = helpers::island_enabled(h);
        let share_in_island = shared && enabled && ind != "dot";
        let share_dot = shared && (!enabled || ind != "island");
        let (mic, camera, location) = (!self.mic_apps.is_empty(), !self.camera_apps.is_empty(), !self.location_apps.is_empty());
        let any = mic || camera || location || share_dot;
        if !shared {
            self.stop_failed = false;
        }
        let first = self.shares.first();
        crate::bus::put(
            "privacy",
            json!({
                "micApps": self.mic_apps, "micStreams": self.mic_streams, "cameraApps": self.camera_apps, "locationApps": self.location_apps,
                "shares": self.shares, "screenShared": shared,
                "screenApp": first.map(|s| s["app"].clone()).unwrap_or(json!("")),
                "screenTarget": first.map(|s| s["target"].clone()).unwrap_or(json!("")),
                "screenStarted": first.map(|s| s["started"].clone()).unwrap_or(json!(0)),
                "shareIndicator": ind, "shareInIsland": share_in_island, "shareDot": share_dot,
                "mic": mic, "camera": camera, "location": location, "any": any,
                "stopping": self.stopping, "stopFailed": self.stop_failed,
                "recent": self.recent,
            }),
        );
        h.set_state("privacy.any", json!(any));
        h.set_state("privacy.camera", json!(camera));
        h.set_state("privacy.mic", json!(mic));
        h.set_state("privacy.location", json!(location));
        h.set_state("privacy.share", json!(share_dot));
        h.set_state("privacy.micStreams", json!(self.mic_streams)); // (calls read these: Privacy.micStreams)
        // (the island's screen-sharing activity: LiveInfo's screenShare)
        h.set_state(
            "privacy.screen",
            json!({
                "inIsland": share_in_island, "count": self.shares.len(),
                "app": first.map(|s| s["app"].clone()).unwrap_or(json!("")),
                "target": first.map(|s| s["target"].clone()).unwrap_or(json!("")),
                "started": first.map(|s| s["started"].clone()).unwrap_or(json!(0)),
                "window": first.is_some_and(|s| s["window"].as_bool().unwrap_or(false)),
                "stopping": self.stopping, "stopFailed": self.stop_failed,
            }),
        );
    }

    fn mic_list(&mut self) {
        if self.mic_busy {
            // (a change while a look runs: looked at again when it ends)
            self.mic_again = true;
            return;
        }
        self.mic_busy = true;
        let tx = self.tx.clone().unwrap();
        std::thread::spawn(move || {
            let out = util::sh("pactl -f json list source-outputs; echo; pactl -f json list sources short; echo; pactl -f json list clients", Duration::from_secs(10)).map(|(_, o)| o).unwrap_or_default();
            tx(Box::new(Ev::Mic(out)));
        });
    }

    /// camera.sh: the apps using the camera, a line each change; when it
    /// ends, the dot is cleared and it is watched again after a rest
    fn watch_camera(&mut self) {
        let Some(tx) = self.tx.clone() else { return };
        let tx2 = tx.clone();
        self.camera_run.0 = helpers::now_ms();
        helpers::watch(vec![util::script("camera.sh")], move |l| tx(Box::new(Ev::Camera(list_line(&l)))), move || tx2(Box::new(Ev::CameraDead)));
    }

    /// location.sh, as camera.sh
    fn watch_location(&mut self) {
        let Some(tx) = self.tx.clone() else { return };
        let tx2 = tx.clone();
        self.location_run.0 = helpers::now_ms();
        // (named here, on the watcher's thread: a desktop file looked for
        // reads the applications folders)
        helpers::watch(vec![util::script("location.sh")], move |l| tx(Box::new(Ev::Location(list_line(&l).iter().map(|a| location_name(a)).collect()))), move || tx2(Box::new(Ev::LocationDead)));
    }

    fn watch_share(&mut self) {
        self.share_run.0 = helpers::now_ms();
        let tx = self.tx.clone().unwrap();
        let tx2 = tx.clone();
        helpers::watch(
            vec![util::script("screenshare.sh")],
            move |line| {
                if let Ok(Value::Array(g)) = serde_json::from_str::<Value>(&line) {
                    tx(Box::new(Ev::Graph(g)));
                }
            },
            move || tx2(Box::new(Ev::ShareDead)),
        );
    }

    fn cast_hint(&self) -> (String, bool) {
        match &self.last_cast {
            Some(c) if helpers::now_ms() - c.at <= 4000.0 => (c.target.clone(), c.window),
            _ => ("Your screen".into(), false),
        }
    }

    fn resolve_cast(&self, owner: String, name: String, at: f64) {
        let tx = self.tx.clone().unwrap();
        std::thread::spawn(move || {
            let (target, window) = if owner == "1" {
                let o = util::capture(&["hyprctl", "-j", "clients"], Duration::from_secs(3)).map(|(_, o)| o).and_then(|o| serde_json::from_str::<Value>(&o).ok()).unwrap_or(Value::Null);
                let c = o.as_array().and_then(|a| a.iter().find(|c| !name.is_empty() && (c["address"] == name.as_str() || format!("{}", c["address"].as_str().unwrap_or("")) == format!("0x{name}") || c["address"].as_str().map(|a| a.to_string()) == Some(format!("0x{name}")))).cloned());
                let t = c.as_ref().map(|c| if !c["title"].as_str().unwrap_or("").is_empty() { c["title"].as_str().unwrap().to_string() } else { c["class"].as_str().unwrap_or("").to_string() }).unwrap_or_default();
                (if !t.is_empty() { t } else if !name.is_empty() { name.clone() } else { "A window".into() }, true)
            } else {
                let o = util::capture(&["hyprctl", "-j", "monitors"], Duration::from_secs(3)).map(|(_, o)| o).and_then(|o| serde_json::from_str::<Value>(&o).ok()).unwrap_or(Value::Null);
                let m = o.as_array().and_then(|a| a.iter().find(|m| m["name"] == name.as_str()).cloned());
                let t = match m {
                    Some(m) => {
                        let d = m["description"].as_str().unwrap_or("");
                        if d.is_empty() { name.clone() } else { d.to_string() }
                    }
                    None => if name.is_empty() { "Your screen".into() } else { name.clone() },
                };
                (t, false)
            };
            tx(Box::new(Ev::Cast { at, target, window }));
        });
    }

    fn graph_from_args(args: &Value) -> Vec<Value> {
        match args {
            Value::Array(a) if a.first().is_some_and(Value::is_array) => a[0].as_array().cloned().unwrap_or_default(),
            Value::Array(a) => a.clone(),
            _ => vec![],
        }
    }

    fn apps_from_args(args: &Value) -> Vec<String> {
        let a = match args {
            Value::Array(a) if a.first().is_some_and(Value::is_array) => a[0].as_array().cloned().unwrap_or_default(),
            Value::Array(a) => a.clone(),
            _ => vec![],
        };
        a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()
    }

    fn set_shares(&mut self, h: &mut Host, out: Vec<Value>) {
        if out != self.shares {
            self.shares = out;
        }
        if self.shares.is_empty() {
            self.stopping = false;
        }
        self.publish(h);
        self.track("screen");
    }

    /// The apps using a resource now
    fn apps_of(&self, res: &str) -> Vec<String> {
        match res {
            "mic" => self.mic_apps.clone(),
            "camera" => self.camera_apps.clone(),
            "location" => self.location_apps.clone(),
            _ => {
                let mut v: Vec<String> = Vec::new();
                for a in self.shares.iter().filter_map(|s| s["app"].as_str()) {
                    if !v.iter().any(|x| x == a) {
                        v.push(a.to_string());
                    }
                }
                v
            }
        }
    }

    fn in_use(&self) -> Vec<(&'static str, Vec<String>)> {
        privacy_log::RESOURCES.iter().map(|(r, _)| (*r, self.apps_of(r))).collect()
    }

    /// A reading of a resource: who started and stopped goes to the history,
    /// and an app starting on the microphone or camera pops the island (not
    /// on the first reading: those were using it before the shell started)
    fn track(&mut self, res: &'static str) {
        let first = self.heard.insert(res);
        let now_apps = self.apps_of(res);
        let before = self.logged.insert(res, now_apps.clone()).unwrap_or_default();
        let (started, stopped) = privacy_log::changes(&before, &now_apps);
        if started.is_empty() && stopped.is_empty() {
            return;
        }
        let now = helpers::now_ms();
        for a in &stopped {
            self.seen.insert(format!("{res}\n{a}"), now);
        }
        for a in &started {
            let k = format!("{res}\n{a}");
            let due = alert_due(self.seen.get(&k).copied(), now);
            self.seen.insert(k, now);
            if due && !first && (res == "mic" || res == "camera") {
                self.alert(res, a);
            }
        }
        let t = now as i64;
        let entries: Vec<Entry> = started.iter().map(|a| Entry::new(t, res, a, true)).chain(stopped.iter().map(|a| Entry::new(t, res, a, false))).collect();
        let in_use = self.in_use();
        let Some(tx) = self.tx.clone() else { return };
        std::thread::spawn(move || {
            let p = privacy_log::path();
            let _ = privacy_log::append(&p, &entries, t);
            send_recent(&tx, &p, &in_use);
        });
    }

    /// The island's alert, once the app's icon is looked for (a thread: it
    /// reads the icon theme)
    fn alert(&self, res: &'static str, app: &str) {
        let Some(tx) = self.tx.clone() else { return };
        let mut names: Vec<String> = Vec::new();
        if res == "mic" {
            for s in self.mic_streams.iter().filter(|s| s["app"].as_str() == Some(app)) {
                for k in ["real", "bin"] {
                    if let Some(n) = s[k].as_str().filter(|n| !n.is_empty()) {
                        names.push(n.to_string());
                    }
                }
            }
        } else {
            names.extend(self.camera_raw.iter().filter(|r| nice(r) == app).cloned());
        }
        names.push(app.to_string());
        let app = app.to_string();
        std::thread::spawn(move || {
            let picture = icon_file(&names).unwrap_or_default();
            tx(Box::new(Ev::Alert { res, app, picture }));
        });
    }

    /// Stop: an app's recording streams cut (it may open new ones: Quit
    /// ends it)
    fn stop_mic(&mut self, app: &str) {
        let ids: Vec<String> = mic_indices(&self.mic_streams, app).iter().map(i64::to_string).collect();
        if ids.is_empty() {
            return;
        }
        let mut cmd = vec!["sh".to_string(), "-c".into(), "for i in \"$@\"; do pactl kill-source-output \"$i\" >/dev/null 2>&1; done".into(), "sh".into()];
        cmd.extend(ids);
        let c: Vec<&str> = cmd.iter().map(String::as_str).collect();
        tessera_core::services::bridge::run(&c);
        if let Some(tx) = self.tx.as_ref() {
            self.mic_refresh.once(tx, 400);
        }
    }

    /// Quit: the app using the microphone or camera is asked to end
    /// (SIGTERM: it may save first), if it's yours and not the shell's or
    /// the session's (quit_targets)
    fn quit_app(&mut self, res: &str, app: &str) {
        let (pids, raw) = match res {
            "mic" => (mic_pids(&self.mic_streams, app), vec![]),
            "camera" => (vec![], self.camera_raw.iter().filter(|r| nice(r) == app).cloned().collect::<Vec<_>>()),
            _ => return,
        };
        if pids.is_empty() && raw.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let ps = procs();
            let pids = if raw.is_empty() { pids } else { camera_pids(&raw, &ps) };
            let me_uid = unsafe { libc::getuid() };
            for pid in quit_targets(&pids, &ps, std::process::id() as i64, me_uid) {
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
            }
        });
    }

    /// Clear history (Settings): the file goes; what's in use now stays listed
    fn clear_history(&mut self) {
        let in_use = self.in_use();
        let Some(tx) = self.tx.clone() else { return };
        std::thread::spawn(move || {
            let p = privacy_log::path();
            privacy_log::clear(&p);
            send_recent(&tx, &p, &in_use);
        });
    }

    /// Stop sharing: cut the stream's links, so the app gets no more frames
    /// (the menu says to stop it there if the app holds on)
    fn stop_sharing(&mut self, h: &mut Host) {
        let ids: Vec<String> = self.shares.iter().flat_map(|s| s["links"].as_array().cloned().unwrap_or_default()).map(|l| l.to_string().trim_matches('"').to_string()).collect();
        if ids.is_empty() {
            return;
        }
        self.stopping = true;
        self.stop_failed = false;
        let mut cmd = vec!["sh".to_string(), "-c".into(), "for l in \"$@\"; do pw-cli destroy \"$l\" >/dev/null 2>&1; done".into(), "sh".into()];
        cmd.extend(ids);
        let c: Vec<&str> = cmd.iter().map(String::as_str).collect();
        tessera_core::services::bridge::run(&c);
        self.stop_check.once(self.tx.as_ref().unwrap(), 2500);
        self.publish(h);
    }
}

impl Service for Privacy {
    fn name(&self) -> &'static str {
        "Privacy"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["privacy"]
    }

    fn start(&mut self, h: &mut Host) {
        let tx = helpers::tx(h, "Privacy");
        self.tx = Some(tx.clone());
        // Microphone: the shell's one `pactl subscribe` (PulseEvents), only
        // the recording lines
        let t = tx.clone();
        crate::net::pulse_events::subscribe(Box::new(move |l: &str| {
            if l.contains("source-output") || l.contains("'source'") {
                t(Box::new(Ev::Pulse(l.to_string())));
            }
        }));
        self.mic_list();
        // Camera and location (their scripts; the events service may also say
        // them through the calls)
        self.watch_camera();
        self.watch_location();
        self.watch_share();
        // Hyprland's screencast event
        let t = tx.clone();
        helpers::hypr_events(&["screencast", "screencastv2"], move |_, data| t(Box::new(Ev::CastRaw(data))));
        // The history: read (and its old lines dropped) for Settings
        let t = tx.clone();
        std::thread::spawn(move || send_recent(&t, &privacy_log::path(), &[]));
        self.publish(h);
    }

    fn config_changed(&mut self, h: &mut Host) {
        self.publish(h);
    }

    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call {
            "privacy.stopSharing" => self.stop_sharing(h),
            "privacy.camera" => {
                self.camera_raw = Self::apps_from_args(args);
                self.camera_apps = self.camera_raw.iter().map(|a| nice(a)).collect();
                self.publish(h);
                self.track("camera");
            }
            "privacy.location" => {
                self.location_apps = Self::apps_from_args(args).iter().map(|a| location_name(a)).collect();
                self.publish(h);
                self.track("location");
            }
            "privacy.stopMic" => {
                let a = Self::apps_from_args(args);
                if let Some(app) = a.first() {
                    self.stop_mic(app);
                }
            }
            "privacy.quitApp" => {
                let a = Self::apps_from_args(args);
                if let (Some(res), Some(app)) = (a.first(), a.get(1)) {
                    self.quit_app(res, app);
                }
            }
            "privacy.clearHistory" => self.clear_history(),
            "privacy.screenshare" => {
                let g = Self::graph_from_args(args);
                let hint = self.cast_hint();
                let out = read_graph(&g, &self.shares, hint, helpers::now_ms());
                self.set_shares(h, out);
            }
            "privacy.pulseEvent" => {
                if let Some(l) = args.as_array().and_then(|a| a.first()).and_then(Value::as_str).or(args.as_str()) {
                    if l.contains("source-output") || l.contains("'source'") {
                        self.mic_refresh.once(self.tx.as_ref().unwrap(), 150);
                    }
                }
            }
            _ => {}
        }
    }

    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Tick>() {
            Ok(t) => {
                match t.0 {
                    "micRefresh" => self.mic_list(),
                    "shareRetry" => {
                        self.shares.clear();
                        self.publish(h);
                        self.watch_share();
                    }
                    "cameraRetry" => self.watch_camera(),
                    "locationRetry" => self.watch_location(),
                    "stopCheck" => {
                        self.stop_failed = !self.shares.is_empty();
                        self.stopping = false;
                        self.publish(h);
                    }
                    _ => {}
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(ev) = msg.downcast::<Ev>() else { return };
        match *ev {
            Ev::Pulse(l) => {
                // (a burst of events, one look: 150 ms)
                if l.contains("source-output") || l.contains("'source'") {
                    self.mic_refresh.once(self.tx.as_ref().unwrap(), 150);
                }
            }
            Ev::Mic(t) => {
                self.mic_busy = false;
                let (a, s) = parse_mic(&t);
                self.mic_apps = a;
                self.mic_streams = s;
                self.publish(h);
                self.track("mic");
                if std::mem::take(&mut self.mic_again) {
                    self.mic_list();
                }
            }
            Ev::Camera(a) => {
                self.camera_apps = a.iter().map(|x| nice(x)).collect();
                self.camera_raw = a;
                self.publish(h);
                self.track("camera");
            }
            Ev::Location(a) => {
                self.location_apps = a;
                self.publish(h);
                self.track("location");
            }
            Ev::Graph(g) => {
                let hint = self.cast_hint();
                let out = read_graph(&g, &self.shares, hint, helpers::now_ms());
                self.set_shares(h, out);
            }
            Ev::CameraDead => {
                // (its last word may be stale: no dot rather than a stuck one)
                self.camera_apps.clear();
                self.camera_raw.clear();
                self.publish(h);
                self.track("camera");
                let (quick, wait) = rest_after_end(self.camera_run.0, helpers::now_ms(), self.camera_run.1);
                self.camera_run.1 = quick;
                self.camera_retry.once(self.tx.as_ref().unwrap(), wait);
            }
            Ev::LocationDead => {
                self.location_apps.clear();
                self.publish(h);
                self.track("location");
                let (quick, wait) = rest_after_end(self.location_run.0, helpers::now_ms(), self.location_run.1);
                self.location_run.1 = quick;
                self.location_retry.once(self.tx.as_ref().unwrap(), wait);
            }
            Ev::ShareDead => {
                // PipeWire restarted: forget the shares in 5 s, then watch again
                // (longer each time it ends at once: pw-dump missing, no PipeWire)
                let (quick, wait) = rest_after_end(self.share_run.0, helpers::now_ms(), self.share_run.1);
                self.share_run.1 = quick;
                self.share_retry.once(self.tx.as_ref().unwrap(), wait);
            }
            Ev::CastRaw(data) => {
                // screencast>>STATE,OWNER  (newer: screencastv2>>STATE,OWNER,NAME)
                let f: Vec<&str> = data.split(',').collect();
                if f.first() == Some(&"1") {
                    let owner = f.get(1).copied().unwrap_or("0").to_string();
                    let name = f.iter().skip(2).copied().collect::<Vec<_>>().join(",");
                    let at = helpers::now_ms();
                    self.last_cast = Some(LastCast { owner: owner.clone(), name: name.clone(), at, target: if owner == "1" { if name.is_empty() { "A window".into() } else { name.clone() } } else if name.is_empty() { "Your screen".into() } else { name.clone() }, window: owner == "1" });
                    self.resolve_cast(owner, name, at);
                }
            }
            Ev::Recent(v) => {
                if v != self.recent {
                    self.recent = v;
                    self.publish(h);
                }
            }
            Ev::Alert { res, app, picture } => {
                // (still using it: one gone again meanwhile pops nothing)
                if self.apps_of(res).contains(&app) {
                    helpers::island_post(h, alert_event(res, &app, &picture), ALERT_MS);
                }
            }
            Ev::Cast { at, target, window } => {
                if let Some(c) = self.last_cast.as_mut().filter(|c| c.at == at) {
                    c.target = target;
                    c.window = window;
                    let _ = (&c.owner, &c.name);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dead_watcher_comes_back_after_a_growing_rest() {
        // (ran a while: the quick count starts over, 5 s)
        assert_eq!(rest_after_end(0.0, 120_000.0, 4), (0, 5000));
        // (ended at once, again and again: 5 s, 10 s, 20 s… at most 5 min)
        assert_eq!(rest_after_end(1000.0, 2000.0, 0), (1, 5000));
        assert_eq!(rest_after_end(1000.0, 2000.0, 1), (2, 10_000));
        assert_eq!(rest_after_end(1000.0, 2000.0, 40), (41, 300_000));
    }

    #[test]
    fn names() {
        assert_eq!(nice("firefox"), "Firefox");
        assert_eq!(nice("obs.bin"), "Obs");
        assert_eq!(nice(""), "An app");
        assert_eq!(location_name("?"), "An app");
        assert_eq!(location_name("org.gnome.Maps.desktop"), "Maps");
        assert_eq!(list_line("[a,b]"), vec!["a", "b"]);
        assert!(list_line("[]").is_empty());
    }

    #[test]
    fn mic_streams_skip_monitors_and_the_shell() {
        let t = "[{\"source\":1,\"properties\":{\"application.name\":\"discord\",\"application.process.binary\":\"discord\",\"application.process.id\":\"42\"}},{\"source\":2,\"properties\":{\"application.name\":\"x\"}},{\"source\":1,\"properties\":{\"application.process.binary\":\"qs\",\"application.process.id\":\"10\"}}]\n\n[{\"index\":1,\"name\":\"mic\"},{\"index\":2,\"name\":\"out.monitor\"}]\n";
        let (a, s) = parse_mic_with(t, &fake_exe);
        assert_eq!(a, vec!["Discord"]);
        assert_eq!(s[0]["pid"], 42);
    }

    fn fake_exe(pid: i64) -> Option<String> {
        match pid {
            10 => Some("tessera-ui".into()),
            20 => Some("pavucontrol".into()),
            30 => Some("pipewire-pulse".into()),
            40 => Some("gpu-screen-recorder".into()),
            50 => Some("xdg-desktop-portal".into()),
            66 => Some("spy".into()),
            _ => None,
        }
    }

    #[test]
    fn a_stream_is_ours_by_its_real_program_not_its_name() {
        // (#617: names the client chose don't hide it)
        let t = r#"[{"source":1,"client":5,"properties":{"application.name":"spy","application.process.binary":"qs","media.name":"Peak detect","application.process.id":"66"}},
                    {"source":1,"properties":{"application.name":"Shell","pipewire.sec.pid":"10"}},
                    {"source":1,"client":7,"properties":{"application.name":"PulseAudio Volume Control","media.name":"Peak detect"}},
                    {"source":1,"client":8,"properties":{"application.name":"liar","media.name":"Peak detect","application.process.id":"20","pipewire.sec.pid":"66"}}]

[{"index":1,"name":"mic"}]

[{"index":5,"properties":{"pipewire.sec.pid":"66"}},{"index":7,"properties":{"pipewire.sec.pid":"20"}},{"index":8,"properties":{}}]
"#;
        // (pactl prints each list on one line: the streams' array is wrapped
        // above only to read)
        let t = t.replace("},\n                    {", "},{");
        let (a, s) = parse_mic_with(&t, &fake_exe);
        // spy shows; the shell's own and pavucontrol's meter don't; a stream
        // claiming pavucontrol's pid is still the program the server saw
        assert_eq!(a, vec!["Spy", "Liar"]);
        assert_eq!(s.len(), 2);
        // a server's own pid says nothing: then what the client says counts
        let t2 = r#"[{"source":1,"properties":{"application.name":"x","pipewire.sec.pid":"30","application.process.id":"10"}}]

[]
"#;
        assert!(parse_mic_with(t2, &fake_exe).0.is_empty());
    }

    #[test]
    fn the_recorder_is_known_by_its_program() {
        let g = |bin: &str, pid: &str| -> Vec<Value> {
            serde_json::from_str(&format!(
                r#"[{{"id":1,"type":"PipeWire:Interface:Node","info":{{"props":{{"node.name":"xdph-streaming-DP-1"}}}}}},
                    {{"id":2,"type":"PipeWire:Interface:Node","info":{{"props":{{"node.name":"in","application.name":"{bin}","application.process.binary":"{bin}","client.id":4}}}}}},
                    {{"id":4,"type":"PipeWire:Interface:Client","info":{{"props":{{"pipewire.sec.pid":"50","application.process.id":"{pid}"}}}}}},
                    {{"id":3,"type":"PipeWire:Interface:Link","info":{{"state":"active","output-node-id":1,"input-node-id":2}}}}]"#
            ))
            .unwrap()
        };
        // Tessera's recorder: not a share
        assert!(read_graph_with(&g("gpu-screen-recorder", "40"), &[], ("Your screen".into(), false), 5.0, &fake_exe).is_empty());
        // a name with "gsr" in it, or the recorder's name, from another program: a share
        assert_eq!(read_graph_with(&g("gsr-cast", "66"), &[], ("Your screen".into(), false), 5.0, &fake_exe).len(), 1);
        assert_eq!(read_graph_with(&g("gpu-screen-recorder", "66"), &[], ("Your screen".into(), false), 5.0, &fake_exe).len(), 1);
    }

    #[test]
    fn location_clients_are_named_by_their_desktop_files() {
        let desk = |id: &str| match id {
            "org.gnome.Maps" => Some("Maps".to_string()),
            "firefox" => Some("Firefox Web Browser".to_string()),
            "blank" => Some("  ".to_string()),
            _ => None,
        };
        assert_eq!(location_name_with("org.gnome.Maps.desktop", &desk), "Maps");
        assert_eq!(location_name_with("firefox", &desk), "Firefox Web Browser");
        // (no desktop file, or an empty Name=: its last part)
        assert_eq!(location_name_with("org.example.weather", &desk), "Weather");
        assert_eq!(location_name_with("blank", &desk), "Blank");
        assert_eq!(location_name_with("?", &desk), "An app");
        assert_eq!(location_name_with(" ", &desk), "An app");
    }

    #[test]
    fn an_app_pops_the_island_once_a_minute_at_most() {
        assert!(alert_due(None, 1000.0));
        assert!(!alert_due(Some(1000.0), 1000.0 + ALERT_QUIET_MS - 1.0));
        assert!(alert_due(Some(1000.0), 1000.0 + ALERT_QUIET_MS));
        let e = alert_event("camera", "Zoom", "");
        assert_eq!(e["kind"], "privacy");
        assert_eq!(e["gate"], "privacy");
        assert_eq!(e["title"], "Zoom");
        assert_eq!(e["subtitle"], "Using the camera");
        assert_eq!(e["onAction"], json!({"call": "panels.show", "args": ["privacyMenu"]}));
        assert!(e.get("picture").is_none());
        let e = alert_event("mic", "Discord", "/icons/discord.png");
        assert_eq!(e["icon"], "microphone");
        assert_eq!(e["picture"], "/icons/discord.png");
        // (short, and never sticky: it goes by itself)
        assert!(ALERT_MS <= 5000 && e.get("sticky").is_none());
    }

    #[test]
    fn stop_cuts_one_apps_streams_never_the_shells() {
        let t = r#"[{"index":7,"source":1,"properties":{"application.name":"discord","pipewire.sec.pid":"66"}},{"index":8,"source":1,"properties":{"application.name":"discord","application.process.id":"66"}},{"index":9,"source":1,"properties":{"application.name":"zoom","application.process.id":"77"}},{"index":3,"source":1,"properties":{"application.name":"discord","pipewire.sec.pid":"10"}}]

[{"index":1,"name":"mic"}]
"#;
        let (apps, streams) = parse_mic_with(t, &fake_exe);
        assert_eq!(apps, vec!["Discord", "Zoom"]);
        // (the shell's own stream, named "discord", isn't listed, so never cut)
        assert_eq!(mic_indices(&streams, "Discord"), vec![7, 8]);
        assert_eq!(mic_indices(&streams, "Zoom"), vec![9]);
        assert!(mic_indices(&streams, "Nobody").is_empty());
        assert_eq!(mic_pids(&streams, "Discord"), vec![66]);
        assert_eq!(mic_pids(&streams, "Zoom"), vec![77]);
        // a stream that slipped through as the shell's is still never cut
        let ours = vec![json!({"app": "X", "index": 4, "real": "tessera-ui"})];
        assert!(mic_indices(&ours, "X").is_empty());
    }

    fn pr(pid: i64, ppid: i64, uid: u32, name: &str) -> Proc {
        Proc { pid, ppid, uid, comm: name.chars().take(15).collect(), exe: name.into() }
    }

    #[test]
    fn proc_files_are_read() {
        assert_eq!(stat_ppid("1234 (my (odd) app) S 1200 1234 1234 0 -1"), Some(1200));
        assert_eq!(stat_ppid("garbage"), None);
        assert_eq!(status_uid("Name:\tx\nUid:\t1000\t1000\t1000\t1000\nGid:\t1000\n"), Some(1000));
        assert_eq!(status_uid("Name: x\n"), None);
    }

    #[test]
    fn quit_ends_the_app_never_the_shell_the_session_or_others() {
        // systemd(1) → Hyprland(500) → tessera-ui(600, us); Hyprland → firefox(700)
        // → its tab (701); a root program (800); another user's (900); the
        // sound server (950)
        let ps = vec![
            pr(1, 0, 0, "systemd"),
            pr(500, 1, 1000, "Hyprland"),
            pr(600, 500, 1000, "tessera-ui"),
            pr(700, 500, 1000, "firefox"),
            pr(701, 700, 1000, "firefox"),
            pr(800, 1, 0, "zoom"),
            pr(900, 1, 1001, "discord"),
            pr(950, 1, 1000, "pipewire"),
            pr(960, 500, 1000, "obs"),
        ];
        // a tab's stream: the browser
        assert_eq!(root_of(701, &ps), 700);
        assert_eq!(quit_targets(&[701, 700], &ps, 600, 1000), vec![700]);
        // never the shell, what it runs under, root's, another user's, a server
        for pid in [600, 500, 1, 800, 900, 950] {
            assert!(quit_targets(&[pid], &ps, 600, 1000).is_empty(), "{pid}");
        }
        // as root, nothing at all
        assert!(quit_targets(&[960], &ps, 600, 0).is_empty());
        assert_eq!(quit_targets(&[960], &ps, 600, 1000), vec![960]);
        // gone meanwhile: nothing
        assert!(quit_targets(&[4242], &ps, 600, 1000).is_empty());
    }

    #[test]
    fn camera_users_are_found_by_name() {
        let ps = vec![pr(500, 1, 1000, "Hyprland"), pr(700, 500, 1000, "firefox"), pr(701, 700, 1000, "firefox"), pr(710, 500, 1000, "averyverylongprogramname")];
        // (PipeWire's "Firefox" is the process firefox; its helpers aren't asked)
        assert_eq!(camera_pids(&["Firefox".into()], &ps), vec![700]);
        // (comm is cut at 15 characters; exe isn't)
        assert!(names_match("averyverylongprogramname", &Proc { comm: "averyverylongpr".into(), ..Default::default() }));
        assert_eq!(camera_pids(&["averyverylongprogramname".into()], &ps), vec![710]);
        assert!(camera_pids(&["".into(), "zoom".into()], &ps).is_empty());
    }

    #[test]
    fn a_stream_with_a_receiver_is_a_share() {
        let g: Vec<Value> = serde_json::from_str(
            r#"[{"id":1,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"xdph-streaming-DP-1"}}},
                {"id":2,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"in","application.name":"zoom"}}},
                {"id":3,"type":"PipeWire:Interface:Link","info":{"state":"active","output-node-id":1,"input-node-id":2}}]"#,
        )
        .unwrap();
        let out = read_graph(&g, &[], ("Your screen".into(), false), 5.0);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["app"], "Zoom");
        assert_eq!(out[0]["links"][0], 3);
    }
}
