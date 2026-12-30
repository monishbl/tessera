//! Hyprland: its event socket (socket2) for workspace and focus changes, its
//! request socket for state, dispatches and the glass plugin.
//! Each request is connect, write, read back to back on a thread of its own:
//! Hyprland blocks while it waits for a request on a connection it accepted
//! (see shell/assets/scripts/glass-ipc.py), so the UI thread never holds one.

use crate::Msg;
use serde::Deserialize;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

/// Hyprland's socket folder (this instance's)
pub fn dir() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let rt = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    Some(PathBuf::from(rt).join("hypr").join(sig))
}

pub fn request(cmd: &str) -> std::io::Result<String> {
    let path = dir().ok_or(std::io::ErrorKind::NotFound)?.join(".socket.sock");
    let mut s = UnixStream::connect(path)?;
    // (a Hyprland that's busy or stuck costs a moment, never a thread for good)
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut data = cmd.as_bytes().to_vec();
    // Hyprland reads 1023-byte chunks and waits for more when one is exactly full
    if data.len() % 1023 == 0 {
        data.push(b' ');
    }
    s.write_all(&data)?;
    // (bytes, then text with any invalid ones replaced: an old X11 or Wine
    // window's title in Latin-1 made the whole answer unreadable, and every
    // window vanished from the shell; audit #193)
    let mut out = Vec::new();
    s.read_to_end(&mut out)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Workspace {
    /// its number; 0 for a special or named one (Hyprland 0.57 gives those no
    /// id at all, where 0.56 gave them a negative one: without the default
    /// one minimized window, on special:minimized, made the whole list fail)
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub monitor: String,
    #[serde(default)]
    pub windows: u32,
    /// a window is fullscreen on it
    #[serde(default, rename = "hasfullscreen")]
    pub fullscreen: bool,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct WsRef {
    #[serde(default)]
    pub id: i32,
}

#[derive(Deserialize)]
struct Monitor {
    name: String,
    #[serde(rename = "activeWorkspace")]
    active: WsRef,
    #[serde(default)]
    focused: bool,
}

/// A window (j/clients, j/activewindow)
#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Client {
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub pid: i64,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub workspace: WsRef,
    #[serde(default)]
    pub floating: bool,
    #[serde(default)]
    pub pinned: bool,
    /// 0 none, 1 maximized, 2 fullscreen, 3 both
    #[serde(default)]
    pub fullscreen: u8,
    #[serde(default)]
    pub hidden: bool,
    /// its tab group's windows (more than one: it's in tabs)
    #[serde(default)]
    pub grouped: Vec<String>,
}

#[derive(Default, Clone, Debug)]
pub struct Snapshot {
    pub workspaces: Vec<Workspace>,
    pub active: BTreeMap<String, i32>, // monitor -> its current workspace
    pub class: String,
    /// the focused window (class "" none)
    pub window: Client,
    /// every window
    pub clients: Vec<Client>,
    /// the focused monitor's name
    pub focused: String,
}

impl Snapshot {
    /// The focused monitor's current workspace has a fullscreen window
    pub fn fullscreen(&self) -> bool {
        let Some(id) = self.active.get(&self.focused) else { return false };
        self.workspaces.iter().any(|w| w.id == *id && w.fullscreen)
    }
    /// A window fills the monitor's current space (Desktop.fullscreen: any
    /// fullscreen state, maximized included, not hidden in a group)
    pub fn fullscreen_on(&self, monitor: &str) -> bool {
        let Some(&ws) = self.active.get(monitor) else { return false };
        self.clients.iter().any(|c| c.workspace.id == ws && c.fullscreen > 0 && !c.hidden)
    }
    /// …and really full screen, over the bar (a maximized one leaves it room,
    /// and Hyprland doesn't hide the bar for it)
    pub fn covered_on(&self, monitor: &str) -> bool {
        let Some(&ws) = self.active.get(monitor) else { return false };
        self.clients.iter().any(|c| c.workspace.id == ws && c.fullscreen > 1 && !c.hidden)
    }
    /// The classes of a space's windows, in Hyprland's order
    pub fn classes_on(&self, ws: i32) -> Vec<String> {
        self.clients.iter().filter(|c| c.workspace.id == ws && !c.class.is_empty()).map(|c| c.class.clone()).collect()
    }
}

fn snapshot() -> Option<Snapshot> {
    let workspaces: Vec<Workspace> = serde_json::from_str(&request("j/workspaces").ok()?).ok()?;
    let monitors: Vec<Monitor> = serde_json::from_str(&request("j/monitors").ok()?).ok()?;
    let client: Client = serde_json::from_str(&request("j/activewindow").ok()?).unwrap_or_default();
    let mut clients: Vec<Client> = request("j/clients").ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // (tessera-web --render's, should one ever be mapped: in no list of the shell's)
    clients.retain(|c| !crate::weblink::is_render_class(&c.class));
    Some(Snapshot {
        workspaces,
        focused: monitors.iter().find(|m| m.focused).map(|m| m.name.clone()).unwrap_or_default(),
        active: monitors.into_iter().map(|m| (m.name, m.active.id)).collect(),
        class: client.class.clone(),
        window: client,
        clients,
    })
}

// ── keeping the link live (HyprlandLink.qml) ───────────────────────────────

/// The data channel and the event socket of the running `spawn_events`, so
/// `refresh` and `reconnect` can reach them
static LINK: std::sync::Mutex<(Option<Sender<Msg>>, Option<UnixStream>)> = std::sync::Mutex::new((None, None));
/// When the last event line came (unix ms; 0: none yet)
static LAST_EVENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// How long since Hyprland's event socket last said anything (u64::MAX: never)
pub fn quiet_ms() -> u64 {
    match LAST_EVENT.load(std::sync::atomic::Ordering::Relaxed) {
        0 => u64::MAX,
        t => now_ms().saturating_sub(t),
    }
}

/// Read the whole state again (Hyprland.refreshMonitors / refreshWorkspaces /
/// refreshToplevels): a fresh `Snapshot` arrives as data, on a thread
pub fn refresh() {
    let tx = LINK.lock().ok().and_then(|l| l.0.clone());
    let Some(tx) = tx else { return };
    crate::work::spawn(move || {
        if let Some(s) = snapshot() {
            let _ = tx.send(Msg::Data(Box::new(s)));
        }
    });
}

/// Drop the event socket and connect again (it falls behind and Hyprland
/// closes it: "PeerClosedError"); the reader's loop then connects anew and
/// reads a fresh snapshot. The shell needn't be replaced for this.
pub fn reconnect() {
    if let Ok(l) = LINK.lock() {
        if let Some(s) = &l.1 {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

const RELEVANT: &[&str] = &[
    "workspacev2>>", "focusedmonv2>>", "activewindowv2>>", "createworkspacev2>>", "destroyworkspacev2>>",
    "moveworkspacev2>>", "openwindow>>", "closewindow>>", "movewindowv2>>", "monitoraddedv2>>", "monitorremovedv2>>",
    "fullscreen>>", "changefloatingmode>>", "pin>>", "togglegroup>>", "moveintogroup>>", "moveoutofgroup>>",
    // (dynamic spaces renumber with change_id: host/desktop/src/wm/dynspace.rs)
    "renameworkspace>>", "changeworkspaceid>>",
];

/// Watches socket2; sends a fresh snapshot after each burst of relevant events
pub fn spawn_events(tx: Sender<Msg>) {
    if let Ok(mut l) = LINK.lock() {
        l.0 = Some(tx.clone());
    }
    std::thread::spawn(move || loop {
        let Some(path) = dir().map(|d| d.join(".socket2.sock")) else { return };
        let Ok(stream) = UnixStream::connect(path) else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        if let Ok(mut l) = LINK.lock() {
            l.1 = stream.try_clone().ok();
        }
        // (once connected: a change in between was missed until the next; 24 Dec)
        if let Some(s) = snapshot() {
            if tx.send(Msg::Data(Box::new(s))).is_err() {
                return;
            }
        }
        let mut r = BufReader::new(stream);
        // (bytes per line, made text lossily: one title that isn't UTF-8
        // broke the reader and dropped what was buffered; audit #193)
        let mut line: Vec<u8> = Vec::new();
        let mut burst = Burst::default();
        let mut pulls = crate::swipe::Events::default();
        LAST_EVENT.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
        loop {
            let _ = r.get_ref().set_read_timeout(burst.wait());
            match r.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    LAST_EVENT.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
                    let text = String::from_utf8_lossy(&line);
                    burst.feed(&text, RELEVANT);
                    // (a touchpad's pull on a panel: gestures.lua, swipe.rs)
                    if let Some((part, pull)) = pulls.feed(&text) {
                        if tx.send(Msg::Part(part, Box::new(pull))).is_err() {
                            return;
                        }
                    }
                    drop(text);
                    line.clear();
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
            // coalesce: answer once the burst is read (title changes at most once a second)
            if r.buffer().is_empty() && burst.due() {
                if let Some(s) = snapshot() {
                    if tx.send(Msg::Data(Box::new(s))).is_err() {
                        return;
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    });
}

/// What a run of socket2 events asks of a watcher: a fresh look at once for
/// a relevant event, but for a window's title changing at most once a second
/// (a terminal's spinner retitles it many times a second: every change
/// re-read clients, monitors and the active window and redrew the dock)
#[derive(Default)]
pub struct Burst {
    dirty: bool,
    title: bool,
    last: Option<std::time::Instant>,
}

pub const TITLE_EVERY: Duration = Duration::from_millis(1000);

impl Burst {
    pub fn feed(&mut self, line: &str, relevant: &[&str]) {
        if line.starts_with("windowtitlev2>>") || line.starts_with("windowtitle>>") {
            self.title = true;
        } else if relevant.iter().any(|p| line.starts_with(p)) {
            self.dirty = true;
        }
    }
    /// Look now? (clears what it answers)
    pub fn due(&mut self) -> bool {
        let title_ok = self.title && self.last.is_none_or(|t| t.elapsed() >= TITLE_EVERY);
        if self.dirty || title_ok {
            self.dirty = false;
            self.title = false;
            self.last = Some(std::time::Instant::now());
            return true;
        }
        false
    }
    /// How long a read may wait: until a held title change is due
    pub fn wait(&self) -> Option<Duration> {
        if !self.title {
            return None;
        }
        Some(self.last.map_or(Duration::from_millis(1), |t| TITLE_EVERY.saturating_sub(t.elapsed())).max(Duration::from_millis(1)))
    }
}

/// Requests that change Hyprland, one after another in the order asked
/// (a move then a focus must stay so), on one thread: dispatches here and
/// the host's dispatches and `hyprctl eval`s (host/desktop wm/hx.rs)
pub static IN_ORDER: crate::work::Lane = crate::work::Lane::new("hypr");

/// A dispatch (Hyprland's Lua: `hl.dsp.window.float({ … })`), in order, off the UI thread
pub fn dispatch(cmd: impl Into<String>) {
    let cmd = cmd.into();
    IN_ORDER.run(move || {
        let _ = request(&format!("dispatch {cmd}"));
    });
}

/// What `hyprctl eval` answered, when it's an error: Hyprland 0.57 says
/// "error: …" (exit 7) for a Lua mistake or an unknown config key, and the
/// whole hl.config({ … }) is refused then, so a setting that looked applied
/// wasn't. None: it took it
pub fn eval_error(code: Option<i32>, out: &str) -> Option<String> {
    let t = out.trim();
    (code != Some(0) || t.starts_with("error")).then(|| if t.is_empty() { format!("exit {}", code.map_or("?".into(), |c| c.to_string())) } else { t.lines().next().unwrap_or(t).to_string() })
}

/// `hyprctl eval <lua>`, here (on a thread), its error said in the log
/// (they went unseen: every eval's output was thrown away). True: taken
pub fn eval_logged(lua: &str) -> bool {
    let out = std::process::Command::new("hyprctl").args(["eval", lua]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
    let err = match &out {
        Ok(o) => eval_error(o.status.code(), &String::from_utf8_lossy(&o.stdout)),
        Err(e) => Some(e.to_string()),
    };
    if let Some(e) = &err {
        let head: String = lua.chars().take(120).collect();
        eprintln!("tessera-ui: hyprctl eval refused {head:?}: {e}");
    }
    err.is_none()
}

pub fn focus_workspace(id: i32) {
    dispatch(format!("hl.dsp.focus({{ workspace = {id} }})"));
}

// ── the glass plugin ────────────────────────────────────────────────────────

/// The plugin's command (`tessera-glass`), set once it answers
static GLASS_CMD: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
fn glass_cmd() -> &'static str {
    GLASS_CMD.get().copied().unwrap_or("tessera-glass")
}

/// The plugin's version from its last ping (`tessera-glass 5`); 0: not loaded.
/// 2+: shapes carry gloss (a 19th number); 3 and 4: see mouse.rs
static GLASS_VERSION: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// Whether the plugin draws shapes' drop shadows (its ping says "shadow"):
/// shapes then go out with their two shadow numbers, else without
static GLASS_SHADOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether the plugin blurs on its own (its ping says "blur", 16 Nov): a
/// shape's frost is then its blur in px; an older build reads it as a 0..1
/// crossfade to Hyprland's blur, so it gets 1 (all blurred) until Hyprland
/// loads the new build
static GLASS_BLUR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn plugin_version() -> i64 {
    GLASS_VERSION.load(std::sync::atomic::Ordering::Relaxed)
}

/// What a ping answered: the version after the name (1 when it says none)
fn version_of(answer: &str) -> i64 {
    answer.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(1)
}

/// Which load of the plugin answered ("load:<n>" in its ping, another number
/// each time it loads; "": an older build, which doesn't say)
fn load_of(answer: &str) -> &str {
    answer.split_whitespace().find_map(|w| w.strip_prefix("load:")).unwrap_or("")
}

/// Which name the plugin answers to, if any (its `ping` replies with its name)
pub fn find_plugin(ask: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    ["tessera-glass"].into_iter().find(|n| ask(&format!("{n} ping")).is_some_and(|a| a.starts_with(n)))
}

/// Sends glass shapes to the plugin: the newest per surface wins, several go
/// out as one Hyprland batch (as GlassPlugin.qml does)
#[derive(Clone)]
pub struct Glass {
    tx: mpsc::Sender<(String, String)>,
    /// (monitor, namespace) pairs that have shapes on screen now
    live: std::cell::RefCell<std::collections::BTreeSet<(String, String)>>,
    /// shapes set but not sent yet: they wait for their surface's frame
    /// (`flush`, from State::flush_glass after every part's after_frame)
    /// (the frame each belongs to, once its surface drew it; newest last)
    held: std::cell::RefCell<BTreeMap<(String, String), std::collections::VecDeque<(Option<u32>, String, std::time::Instant)>>>,
}

/// The longest glass shapes wait for their surface's frame (6 frames at 60 Hz)
const MAX_HOLD: std::time::Duration = std::time::Duration::from_millis(100);

/// What `Glass::flush` needs to know of the surface a namespace's shapes
/// belong to (State::flush_glass)
pub struct GlassGate {
    /// it has a good frame on screen (mapped, drawn since shown, not its
    /// very first frame ever)
    pub good: bool,
    /// it drew a frame in this turn: that frame's number
    pub drew: Option<u32>,
    /// no frame is coming (nothing to draw, none in flight): shapes go now
    pub idle: bool,
    /// the frames the compositor has taken (wl_surface.frame done)
    pub presented: u32,
}

/// The queue key that asks the sender thread to ping the plugin again
const PING: &str = "\0ping";

impl Glass {
    pub fn spawn(ui: Sender<Msg>) -> Self {
        let (tx, rx) = mpsc::channel::<(String, String)>();
        if let Ok(mut s) = SENDER.lock() {
            *s = Some(tx.clone());
        }
        std::thread::spawn(move || {
            // (TESSERA_GLASS_FORCE=1: send shapes even without the plugin, to see them in TESSERA_DEBUG's log)
            let debug = crate::env::is_set("DEBUG");
            let force = crate::env::is_set("GLASS_FORCE");
            // (a ping: finds the plugin and its version; false when it is gone.
            // Said when either changed: a plugin rebuilt and loaded again by
            // Settings' Rebuild glass is the same "found", with a new version,
            // or the same version loaded afresh: blank, so all is sent again; 24 Dec)
            let mut load = String::new();
            let mut ping = |ui: &Sender<Msg>, first: bool, was: &mut bool| {
                let before = GLASS_VERSION.load(std::sync::atomic::Ordering::Relaxed);
                let mut reloaded = false;
                let found = find_plugin(|c| request(c).ok());
                if let Some(n) = found {
                    let _ = GLASS_CMD.set(n);
                    let answer = request(&format!("{} ping", glass_cmd())).ok();
                    let v = answer.as_deref().map(version_of).unwrap_or(1);
                    GLASS_VERSION.store(v, std::sync::atomic::Ordering::Relaxed);
                    let sh = answer.as_deref().is_some_and(|a| a.split_whitespace().any(|w| w == "shadow"));
                    GLASS_SHADOW.store(sh, std::sync::atomic::Ordering::Relaxed);
                    let bl = answer.as_deref().is_some_and(|a| a.split_whitespace().any(|w| w == "blur"));
                    GLASS_BLUR.store(bl, std::sync::atomic::Ordering::Relaxed);
                    let l = answer.as_deref().map(load_of).unwrap_or("");
                    reloaded = l != load;
                    load = l.to_string();
                } else {
                    GLASS_VERSION.store(0, std::sync::atomic::Ordering::Relaxed);
                }
                let ok = found.is_some() || force;
                if first || reloaded || ok != *was || GLASS_VERSION.load(std::sync::atomic::Ordering::Relaxed) != before {
                    let _ = ui.send(Msg::GlassPlugin(ok));
                }
                *was = ok;
            };
            let mut was = false;
            ping(&ui, true, &mut was);
            while let Ok(first) = rx.recv() {
                let mut pending: BTreeMap<String, String> = BTreeMap::new();
                pending.insert(first.0, first.1);
                while let Ok((k, c)) = rx.try_recv() {
                    pending.insert(k, c);
                }
                if pending.remove(PING).is_some() {
                    ping(&ui, false, &mut was);
                }
                if pending.is_empty() {
                    continue;
                }
                // (the plugin's name, as the ping found it: "\0glass" stands for it)
                let cmds: Vec<String> = pending.into_values().map(|c| c.replace("\0glass", glass_cmd())).collect();
                let cmd = if cmds.len() == 1 { cmds[0].clone() } else { format!("[[BATCH]]{}", cmds.join(";")) };
                // (once more on a failed request: a shape lost here stays
                // lost, as parts send only what changed — on a busy live
                // compositor, a panel's glass left behind or never shown)
                let answer = request(&cmd).or_else(|_| {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                    request(&cmd)
                });
                if debug {
                    eprintln!("debug: glass {cmd} -> {answer:?}");
                }
            }
        });
        Self { tx, live: Default::default(), held: Default::default() }
    }
    /// Every shape this process put on screen taken off (the look turned
    /// Material, or the plugin went: a part then stops sending, and what it
    /// sent last would stay, as glass behind the Material dock)
    pub fn clear_all(&self) {
        self.held.borrow_mut().clear();
        let live = std::mem::take(&mut *self.live.borrow_mut());
        for (monitor, ns) in live {
            let _ = self.tx.send((format!("{monitor}\n{ns}"), format!("{} set {monitor} {ns} 0", glass_cmd())));
        }
    }
    /// Ask the plugin again (after a config reload, where plugins load; now and
    /// then while it is missing): `Msg::GlassPlugin` follows when it changed, and
    /// `plugin_version()` is fresh
    pub fn ping(&self) {
        let _ = self.tx.send((PING.into(), String::new()));
    }
    /// Extra frost where glass covers windows (Settings → Appearance, 0..1):
    /// `window-frost <amount>`; the newest wins. Plugins load blank, so say it
    /// again whenever a ping finds one.
    pub fn window_frost(&self, amount: f32) {
        let _ = self.tx.send(("window-frost".into(), format!("\0glass window-frost {amount:.2}")));
    }
    /// `shapes`: each shape's 19 numbers and its shadow's 2 (see
    /// hypr/plugin/tessera-glass/main.cpp; a plugin without shadows gets the 19)
    pub fn set(&self, monitor: &str, ns: &str, shapes: &[crate::theme::GlassShape]) {
        // (a shape with no size still gets the plugin's shadow: a dot on
        // screen, as under the closed island)
        let shapes: Vec<&crate::theme::GlassShape> = shapes.iter().filter(|s| s[2] >= 1.0 && s[3] >= 1.0).collect();
        let shapes = glass_capped(&shapes);
        let per = if GLASS_SHADOW.load(std::sync::atomic::Ordering::Relaxed) { 21 } else { 19 };
        {
            let mut live = self.live.borrow_mut();
            if shapes.is_empty() {
                live.remove(&(monitor.to_string(), ns.to_string()));
            } else {
                live.insert((monitor.to_string(), ns.to_string()));
            }
        }
        let mut cmd = format!("{} set {monitor} {ns} {}", glass_cmd(), shapes.len());
        let own_blur = GLASS_BLUR.load(std::sync::atomic::Ordering::Relaxed);
        for s in shapes {
            for (i, v) in s[..per].iter().enumerate() {
                let v = if i == 9 && !own_blur { v.min(1.0) } else { *v };
                cmd.push_str(&format!(" {}", (v * 1000.0).round() / 1000.0));
            }
        }
        // (taking glass away is never held: the content went with this turn)
        let key = (monitor.to_string(), ns.to_string());
        if shapes.is_empty() {
            self.held.borrow_mut().remove(&key);
            let _ = self.tx.send((format!("{monitor}\n{ns}"), cmd));
        } else {
            let mut held = self.held.borrow_mut();
            let q = held.entry(key).or_default();
            // (set again before its frame drew: the newer shapes take its
            // place, but keep its age, or shapes set every turn by an
            // animation on a surface that can't draw would wait for ever)
            let mut since = std::time::Instant::now();
            if q.back().is_some_and(|e| e.0.is_none()) {
                since = q.pop_back().unwrap().2;
            }
            q.push_back((None, cmd, since));
            while q.len() > 6 {
                q.pop_front();
            }
        }
    }
    /// Send the held shapes as their frames reach the screen: each set of
    /// shapes is tagged with the frame its surface drew in that turn, and
    /// goes once the compositor has taken that frame (its frame callback),
    /// so the glass and the picture over it change together. Shapes for a
    /// surface with no frame coming go at once; for none found (a namespace
    /// no surface here has), as before.
    pub fn flush(&self, gate: impl Fn(&str, &str) -> Option<GlassGate>) {
        let mut held = self.held.borrow_mut();
        if held.is_empty() {
            return;
        }
        // (with the frame as it's drawn, by default: waiting for the compositor to take
        // it left Glass panels' content up to 100 ms ahead of their glass;
        // TESSERA_GLASS_SYNC=taken waits, as before)
        static DRAWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let drawn = *DRAWN.get_or_init(|| crate::env::var("GLASS_SYNC").map_or(true, |v| v != "taken"));
        held.retain(|(monitor, ns), q| {
            let send = |cmd: String| {
                let _ = self.tx.send((format!("{monitor}\n{ns}"), cmd));
            };
            // (never longer than MAX_HOLD: a frame the compositor never takes
            // back — on the live screen it can happen — left the old shapes up
            // for good, an empty expanded island after its alert had gone)
            if q.front().is_some_and(|e| e.2.elapsed() >= MAX_HOLD) {
                if let Some((_, cmd, _)) = q.pop_back() {
                    send(cmd);
                }
                return false;
            }
            let Some(g) = gate(monitor, ns) else {
                if let Some((_, cmd, _)) = q.pop_back() {
                    send(cmd);
                }
                return false;
            };
            if !g.good {
                return true;
            }
            if let Some(last) = q.back_mut().filter(|e| e.0.is_none()) {
                match g.drew {
                    Some(f) => last.0 = Some(f),
                    None if g.idle => {
                        let (_, cmd, _) = q.pop_back().unwrap();
                        send(cmd);
                        return false;
                    }
                    None => {}
                }
            }
            let due = |f: u32| drawn || g.presented.wrapping_sub(f) < u32::MAX / 2;
            if let Some(i) = q.iter().rposition(|e| e.0.is_some_and(due)) {
                let (_, cmd, _) = q.drain(..=i).last().unwrap();
                send(cmd);
            }
            !q.is_empty()
        });
    }
    /// Shapes still waiting for their frame: the loop wakes soon to send
    /// them (at the latest MAX_HOLD after they were set)
    pub fn has_held(&self) -> bool {
        !self.held.borrow().is_empty()
    }
    /// When the oldest held shapes go regardless (MAX_HOLD after they were
    /// set): the loop's deadline. Before it, a frame drawn or shown (which
    /// wakes the loop anyway) sends them.
    pub fn held_deadline(&self) -> Option<std::time::Instant> {
        self.held.borrow().values().filter_map(|q| q.front().map(|e| e.2 + MAX_HOLD)).min()
    }
    /// A surface's shapes taken off. On the way out it waits (so the shapes
    /// don't outlive the bar); from the UI thread otherwise (a panel moving
    /// to another display, a display gone) it goes the way every shape goes,
    /// on the sender thread, in order with that surface's other shapes
    pub fn clear_now(monitor: &str, ns: &str) {
        let cmd = format!("{} set {monitor} {ns} 0", glass_cmd());
        if crate::work::on_ui_thread() && !crate::work::leaving() {
            if let Some(tx) = SENDER.lock().ok().and_then(|s| s.clone()) {
                let _ = tx.send((format!("{monitor}\n{ns}"), cmd));
                return;
            }
        }
        let _ = request(&cmd);
    }
}

/// The most shapes the plugin takes for one layer (main.cpp: `n > 64` is
/// refused whole, and the layer kept no glass at all)
pub const GLASS_MAX_SHAPES: usize = 64;

/// At most GLASS_MAX_SHAPES, the last ones kept: a part sends what's in
/// front last (Notification Center: the top cards), so what's dropped is
/// furthest back
pub fn glass_capped<T>(shapes: &[T]) -> &[T] {
    &shapes[shapes.len().saturating_sub(GLASS_MAX_SHAPES)..]
}

/// The sender thread's queue (Glass::spawn), for `Glass::clear_now`
static SENDER: std::sync::Mutex<Option<mpsc::Sender<(String, String)>>> = std::sync::Mutex::new(None);

#[cfg(test)]
mod tests {
    use super::{load_of, version_of, find_plugin, glass_capped, GLASS_MAX_SHAPES};

    #[test]
    fn eval_errors_are_read() {
        use super::eval_error;
        // (what Hyprland 0.57.2 answers)
        assert_eq!(eval_error(Some(0), "ok\n"), None);
        assert_eq!(eval_error(Some(7), "error: return hl.config({ general = { nonexistent_key_xyz = 1 } });:1: unknown config key 'general.nonexistent_key_xyz'\n").as_deref(), Some("error: return hl.config({ general = { nonexistent_key_xyz = 1 } });:1: unknown config key 'general.nonexistent_key_xyz'"));
        assert!(eval_error(Some(0), "error: x").is_some());
        assert_eq!(eval_error(Some(1), "").as_deref(), Some("exit 1"));
        assert_eq!(eval_error(None, "").as_deref(), Some("exit ?"));
    }

    #[test]
    fn never_more_shapes_than_the_plugin_takes() {
        let v: Vec<u32> = (0..70).collect();
        assert_eq!(glass_capped(&v).len(), GLASS_MAX_SHAPES);
        // (the last ones kept: what's in front)
        assert_eq!(glass_capped(&v)[0], 6);
        assert_eq!(glass_capped(&v[..3]), &[0, 1, 2]);
    }

    #[test]
    fn a_ping_says_which_load_answered() {
        assert_eq!(load_of("tessera-glass 6 shadow blur turned load:123 nohook:failed"), "123");
        assert_eq!(version_of("tessera-glass 6 shadow blur turned load:123"), 6);
        // (a build from before 24 Dec)
        assert_eq!(load_of("tessera-glass 6 shadow blur turned"), "");
    }

    #[test]
    fn finds_the_plugin_by_either_name() {
        assert_eq!(find_plugin(|c| c.starts_with("tessera-glass").then(|| "tessera-glass 5".into())), Some("tessera-glass"));
        // Hyprland without the plugin answers an unknown command with an error
        assert_eq!(find_plugin(|_| Some("unknown request".into())), None);
        assert_eq!(find_plugin(|_| None), None);
    }

    #[test]
    fn fullscreen_on_the_focused_monitor() {
        use super::{Snapshot, Workspace};
        let ws = |id, monitor: &str, fullscreen| Workspace { id, monitor: monitor.into(), fullscreen, ..Default::default() };
        let mut h = Snapshot { focused: "DP-1".into(), workspaces: vec![ws(1, "DP-1", false), ws(2, "HDMI-A-1", true)], ..Default::default() };
        h.active.insert("DP-1".into(), 1);
        h.active.insert("HDMI-A-1".into(), 2);
        assert!(!h.fullscreen());
        h.focused = "HDMI-A-1".into();
        assert!(h.fullscreen());
        // (as Hyprland's JSON says it)
        let w: Workspace = serde_json::from_str(r#"{"id":3,"monitor":"DP-1","windows":1,"hasfullscreen":true}"#).unwrap();
        assert!(w.fullscreen);
    }

    #[test]
    fn workspaces_without_an_id() {
        use super::{Client, Workspace};
        // Hyprland 0.57: a special (or named) workspace has an address and a
        // type but no id; numbered ones keep theirs
        let list: Vec<Workspace> = serde_json::from_str(
            r#"[{"address":"1","id":1,"type":"normal","name":"1","monitor":"DP-1","monitorID":0,"windows":2,"hasfullscreen":false},
                {"address":"special:minimized","type":"special","name":"special:minimized","monitor":"DP-1","monitorID":0,"windows":1,"hasfullscreen":false}]"#,
        )
        .unwrap();
        assert_eq!(list.iter().map(|w| w.id).collect::<Vec<_>>(), vec![1, 0]);
        // (0.56: special workspaces had a negative id)
        let old: Workspace = serde_json::from_str(r#"{"id":-99,"name":"special:minimized","monitor":"DP-1","windows":1,"hasfullscreen":false}"#).unwrap();
        assert_eq!(old.id, -99);
        let c: Client = serde_json::from_str(r#"{"address":"0x1","class":"foot","workspace":{"address":"special:minimized","type":"special","name":"special:minimized"}}"#).unwrap();
        assert_eq!(c.workspace.id, 0);
    }
}
