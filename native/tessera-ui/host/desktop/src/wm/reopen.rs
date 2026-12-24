//! Reopen a closed window (Ctrl+Super+Shift+T, the dock's Apps menu, Search's
//! "Recently closed"). Hyprland's closewindow says only the address, and the
//! window is gone by then, so the windows are kept as last seen (j/clients,
//! asked a moment after window events and every few seconds). On a close,
//! the window's app (its desktop entry, else its command line, never one
//! with secret-looking arguments or files in /tmp), space, display,
//! floating geometry and full-screen state are recorded: the last 10, most
//! recent first, in memory and in $XDG_STATE_HOME/tessera/recently-closed.json
//! (0600), so a shell restart keeps them. Tessera's own windows, dialogs,
//! polkit, portals and pickers are never recorded.
//!
//! Reopening starts the app again, with a one-shot window rule matched by
//! its class (Hyprland's rules can't match a pid) that puts the window on
//! the same space (or display), floating at the same place and size, full
//! screen or maximized as it was. The rule is turned off as soon as a
//! window of that class opens, when the app only raised a window it already
//! had (single-instance apps), or after 15 s.

use super::hx;
use super::Io;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use tessera_core::host::Host;
use tessera_core::services::apps::{self as entries, Apps as Entries};

/// How many closed windows are kept
pub const KEEP: usize = 10;
/// How long a reopen's rule waits for the window
const RULE_MS: u64 = 15_000;

/// A window as last seen (from j/clients)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    /// as Hyprland's events say it: no "0x", lower case
    pub address: String,
    pub class: String,
    pub initial_class: String,
    pub title: String,
    pub initial_title: String,
    pub pid: i64,
    pub workspace: i32,
    pub workspace_name: String,
    pub monitor: String,
    pub floating: bool,
    /// its position on its display (layout px, the display's corner taken off)
    pub at: (i32, i32),
    pub size: (i32, i32),
    /// Hyprland's: 0 none, 1 maximized, 2 full screen (3: both)
    pub fullscreen: i32,
    /// /proc/<pid>/cmdline ("" parts dropped)
    pub cmdline: Vec<String>,
}

impl Seen {
    /// The class it opened with (what a window rule sees as it maps)
    pub fn open_class(&self) -> &str {
        if self.initial_class.is_empty() {
            &self.class
        } else {
            &self.initial_class
        }
    }
}

/// A closed window, as kept
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Closed {
    pub id: u64,
    pub class: String,
    pub title: String,
    /// its desktop entry id ("" none: then `cmd`)
    pub entry: String,
    /// its command line, for an app without a desktop entry
    pub cmd: Vec<String>,
    pub workspace: i32,
    pub workspace_name: String,
    pub monitor: String,
    pub floating: bool,
    pub at: (i32, i32),
    pub size: (i32, i32),
    pub fullscreen: i32,
    /// when it closed (ms)
    pub time: i64,
}

// ── what is recorded ───────────────────────────────────────────────────────

/// Classes never recorded: Tessera's own windows, polkit agents, portals,
/// pickers and password prompts (lower case; a trailing '*' is a prefix)
const NEVER: &[&str] = &[
    "org.quickshell",
    "quickshell",
    "tessera",
    "tessera-*",
    "org.tessera.*",
    "polkit*",
    "*polkit*",
    "hyprpolkitagent",
    "lxqt-policykit-agent",
    "xdg-desktop-portal*",
    "org.freedesktop.impl.portal.*",
    "hyprland-share-picker",
    "hyprpicker",
    "zenity",
    "org.gnome.zenity",
    "kdialog",
    "org.kde.kdialog",
    "yad",
    "pinentry*",
    "gcr-prompter",
    "org.gnome.onlineaccounts",
    "ssh-askpass*",
    "org.kde.ksshaskpass",
    "ksshaskpass",
];

/// Titles of dialogs and pickers (lower case, the whole title or its start)
const DIALOG_TITLES: &[&str] = &[
    "open file",
    "open files",
    "open folder",
    "save as",
    "save file",
    "choose a file",
    "select a file",
    "choose files",
    "authentication required",
    "authenticate",
    "unlock keyring",
    "picture-in-picture",
    "picture in picture",
    // (the common languages of rules.lua's PIP_TITLES, 24 Dec)
    "bild im bild",
    "bild-im-bild",
    "incrustation vidéo",
    "imagen en imagen",
    "imagen superpuesta",
    "pantalla en pantalla",
    "scherm in scherm",
    "obraz w obrazie",
    "bild i bild",
    "bilde i bilde",
    "картинка в картинке",
    "ピクチャー イン ピクチャー",
    "画中画",
    "子母畫面",
];

fn matches_pattern(p: &str, s: &str) -> bool {
    match (p.strip_prefix('*'), p.strip_suffix('*')) {
        (Some(mid), _) if mid.ends_with('*') => s.contains(&mid[..mid.len() - 1]),
        (_, Some(pre)) => s.starts_with(pre),
        (Some(suf), None) => s.ends_with(suf),
        _ => s == p,
    }
}

/// Whether a window is worth keeping when it closes (`entry`: its desktop
/// entry id, when it has one)
pub fn worth_keeping(s: &Seen, entry: Option<&str>) -> bool {
    let class = s.open_class().to_lowercase();
    let now_class = s.class.to_lowercase();
    // (XWayland menus and tooltips: no class at all)
    if class.is_empty() && now_class.is_empty() {
        return false;
    }
    if [&class, &now_class].iter().any(|c| !c.is_empty() && NEVER.iter().any(|p| matches_pattern(p, c))) {
        return false;
    }
    if entry.is_some_and(|e| tessera_core::wm::own_window(e) || NEVER.iter().any(|p| matches_pattern(p, &e.to_lowercase()))) {
        return false;
    }
    // (the shell's hidden places: tessera-web's renderer)
    if s.workspace_name.starts_with("special:tessera") && s.workspace_name != "special:tessera-desktop" {
        return false;
    }
    let title = s.initial_title.trim().to_lowercase();
    let title_now = s.title.trim().to_lowercase();
    if [&title, &title_now].iter().any(|t| DIALOG_TITLES.iter().any(|d| t.as_str() == *d || t.starts_with(&format!("{d} ")) || t.starts_with(&format!("{d} —")) || t.starts_with(&format!("{d}…")))) {
        return false;
    }
    true
}

/// Folders whose files are throwaway (a command naming one isn't kept)
fn throwaway(arg: &str, runtime: &str) -> bool {
    let a = arg.split_once('=').map_or(arg, |(_, v)| v);
    ["/tmp/", "/var/tmp/", "/dev/shm/"].iter().any(|d| a.starts_with(d) || a == &d[..d.len() - 1]) || (!runtime.is_empty() && a.starts_with(runtime))
}

/// An argument that looks like a secret: a password, token or key named in
/// it, or a long run of letters and digits (a token on its own)
fn secret_like(arg: &str) -> bool {
    let low = arg.to_lowercase();
    const WORDS: &[&str] = &["pass", "pwd", "token", "secret", "apikey", "api-key", "api_key", "auth", "credential", "cookie", "session=", "bearer", "private", "--key", "-key=", "otp"];
    if WORDS.iter().any(|w| low.contains(w)) {
        return true;
    }
    // (user:password@host in a link)
    if let Some(rest) = low.split_once("://").map(|x| x.1) {
        if rest.split('/').next().is_some_and(|host| host.contains('@') && host.split('@').next().is_some_and(|u| u.contains(':'))) {
            return true;
        }
    }
    let v = arg.split_once('=').map_or(arg, |(_, v)| v);
    let tokenish = v.len() >= 24 && !v.contains('/') && v.chars().all(|c| c.is_ascii_alphanumeric() || "+=_-.".contains(c)) && v.chars().any(|c| c.is_ascii_digit()) && v.chars().any(|c| c.is_ascii_alphabetic());
    tokenish
}

/// The command line kept for an app without a desktop entry: None when
/// it can't be kept (no program, or the program is a throwaway file);
/// with any argument that looks like a secret or a throwaway file, only
/// the program is kept
pub fn safe_cmd(argv: &[String], runtime: &str) -> Option<Vec<String>> {
    let argv: Vec<&String> = argv.iter().filter(|a| !a.is_empty()).collect();
    let prog = argv.first()?;
    if throwaway(prog, runtime) {
        return None;
    }
    if argv[1..].iter().any(|a| secret_like(a) || throwaway(a, runtime)) {
        return Some(vec![prog.to_string()]);
    }
    Some(argv.into_iter().cloned().collect())
}

/// What is kept of a window that closed (None: not kept, or nothing could
/// start it again)
pub fn record(s: &Seen, entry: Option<&str>, id: u64, now: i64, runtime: &str) -> Option<Closed> {
    if !worth_keeping(s, entry) {
        return None;
    }
    let cmd = if entry.is_some() { Vec::new() } else { safe_cmd(&s.cmdline, runtime)? };
    let title = if s.title.trim().is_empty() { s.initial_title.clone() } else { s.title.clone() };
    Some(Closed {
        id,
        class: s.open_class().to_string(),
        title: title.chars().take(200).collect(),
        entry: entry.unwrap_or("").to_string(),
        cmd,
        workspace: s.workspace,
        workspace_name: s.workspace_name.clone(),
        monitor: s.monitor.clone(),
        floating: s.floating,
        at: s.at,
        size: s.size,
        fullscreen: s.fullscreen,
        time: now,
    })
}

// ── the list ───────────────────────────────────────────────────────────────

/// Most recent first, at most KEEP
pub fn tidy(list: &mut Vec<Closed>) {
    list.sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
    list.truncate(KEEP);
}

/// A window just closed goes first
pub fn push(list: &mut Vec<Closed>, c: Closed) {
    list.insert(0, c);
    tidy(list);
}

/// The one to reopen (`id` None: the latest), taken off the list
pub fn take(list: &mut Vec<Closed>, id: Option<u64>) -> Option<Closed> {
    let i = match id {
        Some(id) => list.iter().position(|c| c.id == id)?,
        None => {
            if list.is_empty() {
                return None;
            }
            0
        }
    };
    Some(list.remove(i))
}

/// The file's list (anything odd in it dropped)
pub fn parse_file(text: &str) -> Vec<Closed> {
    let mut v: Vec<Closed> = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["closed"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|x| serde_json::from_value::<Closed>(x).ok())
        .filter(|c| !c.class.is_empty() && (!c.entry.is_empty() || !c.cmd.is_empty()))
        .collect();
    tidy(&mut v);
    v
}

// ── reopening ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    Entry(String),
    Cmd(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub launch: Launch,
    /// the class the window rule waits for
    pub class: String,
    /// the hl.window_rule spec ("" none needed)
    pub spec: String,
}

/// A display as it is now: name and size (layout px)
#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub name: String,
    pub size: (i32, i32),
}

fn escape(cls: &str) -> String {
    let mut o = String::new();
    for c in cls.chars() {
        if ".*+?^${}()|[]\\".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// The closed windows after spaces took other numbers: each goes along with
/// its space; one whose space had closed is no longer sent to the space that
/// has the number now (it goes to its display). Whether anything changed.
pub fn follow(list: &mut [Closed], pairs: &[(i32, i32)]) -> bool {
    let before: Vec<i32> = list.iter().map(|c| c.workspace).collect();
    for (from, to) in pairs.iter().filter(|(f, t)| f != t) {
        for c in list.iter_mut() {
            if c.workspace == *to {
                c.workspace = 0;
            } else if c.workspace == *from {
                c.workspace = *to;
            }
        }
    }
    list.iter().map(|c| c.workspace).ne(before)
}

/// How a closed window comes back: started from its entry (`have_entry`:
/// the entry is still installed) or its command, and the rule that puts it
/// back: its space when that space is still there (else its display, when
/// that's still connected), floating where it was (kept on the display), or
/// tiled, full screen or maximized as it was. None: nothing can start it.
pub fn plan(c: &Closed, have_entry: bool, displays: &[Display], spaces: &[i32]) -> Option<Plan> {
    let launch = if have_entry && !c.entry.is_empty() {
        Launch::Entry(c.entry.clone())
    } else if !c.cmd.is_empty() {
        Launch::Cmd(c.cmd.clone())
    } else {
        return None;
    };
    let mut f: Vec<String> = vec!["name = \"tessera-reopen\"".into(), format!("match = {{ class = {} }}", hx::q(&format!("^({})$", escape(&c.class))))];
    let special = c.workspace_name.starts_with("special:") || c.workspace <= 0;
    let display = displays.iter().find(|d| d.name == c.monitor);
    if !special && spaces.contains(&c.workspace) {
        f.push(format!("workspace = {}", hx::q(&c.workspace.to_string())));
    } else if let Some(d) = display {
        f.push(format!("monitor = {}", hx::q(&d.name)));
    }
    if c.fullscreen >= 2 {
        f.push("fullscreen = true".into());
    } else if c.fullscreen == 1 {
        f.push("maximize = true".into());
    }
    if c.floating {
        f.push("float = true".into());
        if let Some(d) = display.filter(|_| c.size.0 > 0 && c.size.1 > 0) {
            let (w, h) = (c.size.0.min(d.size.0.max(1)), c.size.1.min(d.size.1.max(1)));
            let x = c.at.0.clamp(0, (d.size.0 - w).max(0));
            let y = c.at.1.clamp(0, (d.size.1 - h).max(0));
            f.push(format!("size = {}", hx::q(&format!("{w} {h}"))));
            if c.fullscreen == 0 {
                f.push(format!("move = {}", hx::q(&format!("{x} {y}"))));
            }
        }
    } else {
        f.push("tile = true".into());
    }
    Some(Plan { launch, class: c.class.clone(), spec: format!("{{ {} }}", f.join(", ")) })
}

/// The rule on (any earlier one off first)
pub fn rule_lua(spec: &str) -> String {
    format!("if TESSERA_REOPEN then pcall(function() TESSERA_REOPEN:set_enabled(false) end) end\nTESSERA_REOPEN = hl.window_rule({spec})\n")
}
pub const RULE_OFF: &str = "if TESSERA_REOPEN then pcall(function() TESSERA_REOPEN:set_enabled(false) end) TESSERA_REOPEN = nil end\n";

/// A reopen waiting for its window
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    pub class: String,
    /// that class's windows when it started (one of them raised instead: a
    /// single-instance app)
    pub had: Vec<String>,
}

/// What a Hyprland event means for a reopen waiting: true = done (its
/// window opened, or the app raised one it had)
pub fn settles(p: &Pending, name: &str, data: &str) -> bool {
    match name {
        // openwindow>>ADDRESS,WORKSPACE,CLASS,TITLE
        "openwindow" => data.splitn(4, ',').nth(2).is_some_and(|c| c.eq_ignore_ascii_case(&p.class)),
        "activewindowv2" => {
            let a = hx::key(data);
            !a.is_empty() && p.had.contains(&a)
        }
        _ => false,
    }
}

// ── reading the windows ────────────────────────────────────────────────────

/// j/clients with j/monitors: each window as `Seen` (positions made the
/// display's own); `cmdline` reads a pid's command line
pub fn parse_clients(clients: &Value, monitors: &Value, cmdline: impl Fn(i64) -> Vec<String>) -> Vec<Seen> {
    let mons: Vec<(i64, String, i32, i32)> = monitors
        .as_array()
        .map(|a| a.iter().map(|m| (m["id"].as_i64().unwrap_or(-1), m["name"].as_str().unwrap_or("").to_string(), m["x"].as_f64().unwrap_or(0.0) as i32, m["y"].as_f64().unwrap_or(0.0) as i32)).collect())
        .unwrap_or_default();
    let pair = |v: &Value| (v[0].as_f64().unwrap_or(0.0) as i32, v[1].as_f64().unwrap_or(0.0) as i32);
    clients
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    let address = hx::key(c["address"].as_str()?);
                    let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
                    let mid = c["monitor"].as_i64().unwrap_or(-1);
                    let (mname, mx, my) = mons.iter().find(|m| m.0 == mid).map(|m| (m.1.clone(), m.2, m.3)).unwrap_or_default();
                    let at = pair(&c["at"]);
                    let pid = c["pid"].as_i64().unwrap_or(0);
                    Some(Seen {
                        address,
                        class: s("class"),
                        initial_class: s("initialClass"),
                        title: s("title"),
                        initial_title: s("initialTitle"),
                        pid,
                        workspace: c["workspace"]["id"].as_i64().unwrap_or(0) as i32,
                        workspace_name: c["workspace"]["name"].as_str().unwrap_or("").to_string(),
                        monitor: mname,
                        floating: c["floating"].as_bool().unwrap_or(false),
                        at: (at.0 - mx, at.1 - my),
                        size: pair(&c["size"]),
                        fullscreen: c["fullscreen"].as_i64().unwrap_or(0) as i32,
                        cmdline: if pid > 1 { cmdline(pid) } else { Vec::new() },
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn proc_cmdline(pid: i64) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline")).map(|b| b.split(|c| *c == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect()).unwrap_or_default()
}

/// The windows now (on a thread); None when Hyprland didn't answer
fn fetch() -> Option<Vec<Seen>> {
    use tessera_core::services::hypr::request;
    let clients: Value = serde_json::from_str(&request("j/clients").ok()?).ok()?;
    let monitors: Value = serde_json::from_str(&request("j/monitors").ok()?).ok()?;
    Some(parse_clients(&clients, &monitors, proc_cmdline))
}

fn file() -> std::path::PathBuf {
    tessera_core::util::state_dir().join("recently-closed.json")
}

fn runtime_dir() -> String {
    std::env::var("XDG_RUNTIME_DIR").ok().filter(|s| !s.is_empty()).map(|s| format!("{}/", s.trim_end_matches('/'))).unwrap_or_default()
}

/// Written whole, private (0600)
fn save_list(list: Vec<Closed>) {
    let path = file();
    let text = serde_json::to_string_pretty(&json!({"closed": list})).unwrap_or_default();
    tessera_core::work::spawn(move || {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // (made 0600 before anything is in it: write_atomic keeps the mode)
        if !path.exists() {
            let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(&path);
        }
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        if let Err(e) = tessera_core::util::write_atomic(&path, text.as_bytes()) {
            eprintln!("tessera-ui: reopen: can't write {}: {e}", path.display());
        }
    });
}

// ── the service's part ─────────────────────────────────────────────────────

#[derive(Default)]
pub struct Reopen {
    seen: HashMap<String, Seen>,
    pub list: Vec<Closed>,
    next_id: u64,
    pending: Option<Pending>,
    sent: Value,
}

/// Events after which the windows are looked at again
const LOOK_AGAIN: &[&str] = &["openwindow", "closewindow", "movewindow", "movewindowv2", "changefloatingmode", "fullscreen", "activewindowv2", "workspacev2", "monitoraddedv2", "monitorremovedv2"];

impl Reopen {
    pub fn begin(&mut self, h: &mut Host, io: &mut Io) {
        self.list = std::fs::read_to_string(file()).map(|t| parse_file(&t)).unwrap_or_default();
        self.next_id = self.list.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        self.publish(h);
        self.look(io);
    }

    /// The windows asked for again (a moment after a burst of events)
    pub fn look(&self, io: &mut Io) {
        io.thread_then(fetch, |wm, _h, _io, seen| {
            if let Some(seen) = seen {
                wm.reopen.seen = seen.into_iter().map(|s| (s.address.clone(), s)).collect();
            }
        });
    }

    pub fn event(&mut self, h: &mut Host, io: &mut Io, name: &str, data: &str) {
        if name == "closewindow" {
            self.closed(h, data);
        }
        if self.pending.as_ref().is_some_and(|p| settles(p, name, data)) {
            self.rule_off(io);
        }
        if LOOK_AGAIN.contains(&name) {
            io.arm("reopen.look", 400);
        }
    }

    /// Whether this event is the window a reopen waits for (setups.rs leaves
    /// it alone; asked before `event`, which lets go of it)
    pub fn waits_for(&self, name: &str, data: &str) -> bool {
        name == "openwindow" && self.pending.as_ref().is_some_and(|p| settles(p, name, data))
    }

    fn closed(&mut self, h: &mut Host, data: &str) {
        let Some(s) = self.seen.remove(&hx::key(data)) else { return };
        let entry = h.st.shell.get::<Entries>().and_then(|a| a.entry_for(s.open_class()).or_else(|| a.entry_for(&s.class))).map(|e| e.id.clone());
        if let Some(c) = record(&s, entry.as_deref(), self.next_id, tessera_core::util::now_ms(), &runtime_dir()) {
            self.next_id += 1;
            push(&mut self.list, c);
            save_list(self.list.clone());
            self.publish(h);
        }
    }

    /// The list for the dock and Search (`recentlyClosed` in the shell's state)
    pub fn publish(&mut self, h: &mut Host) {
        let apps = h.st.shell.get::<Entries>();
        let v: Vec<Value> = self
            .list
            .iter()
            .map(|c| {
                let e = apps.and_then(|a| a.by_id(&c.entry));
                json!({
                    "id": c.id,
                    "app": if c.entry.is_empty() { c.class.clone() } else { c.entry.clone() },
                    "name": e.map(|e| e.name.clone()).unwrap_or_else(|| c.class.clone()),
                    "icon": e.map(|e| e.icon.clone()).unwrap_or_else(|| c.class.clone()),
                    "title": c.title,
                    "time": c.time,
                })
            })
            .collect();
        let v = Value::Array(v);
        if v != self.sent {
            self.sent = v.clone();
            h.set_state("recentlyClosed", v);
        }
    }

    pub fn renumbered(&mut self, pairs: &[(i32, i32)]) {
        if follow(&mut self.list, pairs) {
            save_list(self.list.clone());
        }
    }

    /// Reopen one (`id` None: the latest)
    pub fn reopen(&mut self, h: &mut Host, io: &mut Io, id: Option<u64>) {
        let Some(c) = take(&mut self.list, id) else {
            if id.is_none() {
                crate::screen::util::island_post(h, json!({"kind": "custom", "icon": "arrow-counter-clockwise", "title": "No closed windows to reopen", "color": "blue"}), 2500);
            }
            return;
        };
        save_list(self.list.clone());
        self.publish(h);
        let entry = h.st.shell.get::<Entries>().and_then(|a| a.by_id(&c.entry)).cloned();
        let displays: Vec<Display> = h
            .st
            .shell
            .get::<tessera_core::services::clients::Windows>()
            .map(|w| w.monitors.iter().map(|m| {
                let (lw, lh) = m.logical();
                Display { name: m.name.clone(), size: (lw.round() as i32, lh.round() as i32) }
            }).collect())
            .unwrap_or_default();
        let spaces: Vec<i32> = h
            .st
            .shell
            .get::<tessera_core::services::hypr::Snapshot>()
            .map(|s| s.workspaces.iter().map(|w| w.id).chain(s.active.values().copied()).filter(|i| *i > 0).collect())
            .unwrap_or_default();
        let Some(p) = plan(&c, entry.is_some(), &displays, &spaces) else { return };
        let had: Vec<String> = self.seen.values().filter(|s| s.open_class().eq_ignore_ascii_case(&p.class) || s.class.eq_ignore_ascii_case(&p.class)).map(|s| s.address.clone()).collect();
        hx::eval(rule_lua(&p.spec));
        self.pending = Some(Pending { class: p.class.clone(), had });
        io.arm("reopen.timeout", RULE_MS);
        // (after the rule: hx::eval and the start are in order only through
        // IN_ORDER, so the start waits its turn there)
        match p.launch {
            Launch::Entry(_) => {
                if let Some(e) = entry {
                    tessera_core::services::hypr::IN_ORDER.run(move || entries::launch(&e));
                }
            }
            Launch::Cmd(argv) => {
                let id = c.class.clone();
                tessera_core::services::hypr::IN_ORDER.run(move || entries::run(argv, &id, None));
            }
        }
    }

    /// The reopen's rule turned off (its window opened, or it timed out)
    pub fn rule_off(&mut self, io: &mut Io) {
        if self.pending.take().is_some() {
            io.stop("reopen.timeout");
            hx::eval(RULE_OFF);
        }
    }

    pub fn forget_all(&mut self, h: &mut Host) {
        self.list.clear();
        save_list(Vec::new());
        self.publish(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(class: &str, title: &str) -> Seen {
        Seen { address: "5a1".into(), class: class.into(), initial_class: class.into(), title: title.into(), initial_title: title.into(), pid: 42, workspace: 2, workspace_name: "2".into(), monitor: "DP-1".into(), ..Default::default() }
    }
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_closed_window_follows_its_space() {
        let c = |ws: i32| Closed { workspace: ws, ..Default::default() };
        // 3 closed up (4 is 3 now): the one from 4 goes to 3, the one from
        // the old 3 to no space of its own
        let mut l = vec![c(4), c(3), c(1)];
        assert!(follow(&mut l, &[(4, 3)]));
        assert_eq!(l.iter().map(|c| c.workspace).collect::<Vec<_>>(), vec![3, 0, 1]);
        // the monitor's 102 taken into the laptop's list, and home again
        let mut l = vec![c(102)];
        follow(&mut l, &[(101, 3), (102, 4)]);
        assert_eq!(l[0].workspace, 4);
        follow(&mut l, &[(101, 104), (3, 101), (4, 102)]);
        assert_eq!(l[0].workspace, 102);
        assert!(!follow(&mut l, &[(1, 2)]));
    }

    #[test]
    fn apps_windows_are_kept_and_ours_dialogs_portals_pickers_are_not() {
        assert!(worth_keeping(&seen("firefox", "Mozilla Firefox"), Some("firefox")));
        assert!(worth_keeping(&seen("Some-Tool", "Tool"), None));
        assert!(worth_keeping(&seen("tesseract-gui", "OCR"), None)); // (not ours: only tessera and tessera-…)
        // Tessera's own
        for c in ["org.quickshell", "tessera-web", "tessera-settings", "org.tessera.GoogleSignIn"] {
            assert!(!worth_keeping(&seen(c, "x"), None), "{c}");
        }
        assert!(!worth_keeping(&seen("whatever", "Settings"), Some("tessera-settings")));
        // polkit, portals, pickers, prompts
        for c in ["polkit-kde-authentication-agent-1", "org.kde.polkit-kde-authentication-agent-1", "hyprpolkitagent", "xdg-desktop-portal-gtk", "org.freedesktop.impl.portal.desktop.kde", "hyprland-share-picker", "zenity", "kdialog", "pinentry-qt", "gcr-prompter"] {
            assert!(!worth_keeping(&seen(c, "x"), None), "{c}");
        }
        // dialogs by title, whatever the app
        assert!(!worth_keeping(&seen("gimp", "Open File"), Some("gimp")));
        assert!(!worth_keeping(&seen("firefox", "Picture-in-Picture"), Some("firefox")));
        assert!(!worth_keeping(&seen("org.gnome.Nautilus", "Save As…"), None));
        assert!(worth_keeping(&seen("org.gnome.Nautilus", "Open Source Projects"), None));
        // menus with no class; the renderer's hidden space
        assert!(!worth_keeping(&seen("", ""), None));
        let mut r = seen("tool", "x");
        r.workspace_name = "special:tessera-render".into();
        assert!(!worth_keeping(&r, None));
        // a class that changed after it opened: its first one counts too
        let mut late = seen("tessera-web", "x");
        late.initial_class = "firefox".into();
        assert!(!worth_keeping(&late, None));
    }

    #[test]
    fn a_command_line_never_keeps_secrets_or_throwaway_files() {
        let rt = "/run/user/1000/";
        assert_eq!(safe_cmd(&s(&["/opt/tool/tool", "--profile", "work"]), rt), Some(s(&["/opt/tool/tool", "--profile", "work"])));
        // secrets: the program alone
        assert_eq!(safe_cmd(&s(&["tool", "--password", "hunter2"]), rt), Some(s(&["tool"])));
        assert_eq!(safe_cmd(&s(&["tool", "--token=abc"]), rt), Some(s(&["tool"])));
        assert_eq!(safe_cmd(&s(&["tool", "ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4"]), rt), Some(s(&["tool"])));
        assert_eq!(safe_cmd(&s(&["tool", "https://me:pw@host/x"]), rt), Some(s(&["tool"])));
        // throwaway files: the program alone; a throwaway program: nothing
        assert_eq!(safe_cmd(&s(&["viewer", "/tmp/shot.png"]), rt), Some(s(&["viewer"])));
        assert_eq!(safe_cmd(&s(&["viewer", "--file=/dev/shm/x"]), rt), Some(s(&["viewer"])));
        assert_eq!(safe_cmd(&s(&["viewer", "/run/user/1000/doc/x"]), rt), Some(s(&["viewer"])));
        assert_eq!(safe_cmd(&s(&["/tmp/.mount_App/AppRun"]), rt), None);
        assert_eq!(safe_cmd(&[], rt), None);
        // (the program's own name is never taken for a secret: keepassxc)
        assert_eq!(safe_cmd(&s(&["/usr/bin/keepassxc"]), rt), Some(s(&["/usr/bin/keepassxc"])));
        // (ordinary paths and words stay)
        assert_eq!(safe_cmd(&s(&["app", "/home/me/notes.txt"]), rt), Some(s(&["app", "/home/me/notes.txt"])));
    }

    #[test]
    fn a_record_has_an_entry_or_a_safe_command() {
        let mut w = seen("firefox", "Mozilla Firefox");
        w.cmdline = s(&["/usr/lib/firefox/firefox", "--token", "x"]);
        let c = record(&w, Some("firefox"), 7, 1000, "").unwrap();
        assert_eq!((c.id, c.entry.as_str(), c.cmd.len(), c.time, c.workspace), (7, "firefox", 0, 1000, 2));
        // no entry: the command (safe), else nothing to start it with
        let mut t = seen("Some-Tool", "Tool");
        t.cmdline = s(&["/opt/some/tool", "--dark"]);
        assert_eq!(record(&t, None, 1, 0, "").unwrap().cmd, s(&["/opt/some/tool", "--dark"]));
        t.cmdline = vec![];
        assert_eq!(record(&t, None, 1, 0, ""), None);
        // never kept: a portal
        assert_eq!(record(&seen("xdg-desktop-portal-gtk", "x"), Some("xdg-desktop-portal-gtk"), 1, 0, ""), None);
    }

    fn closed(id: u64, time: i64) -> Closed {
        Closed { id, class: format!("app{id}"), entry: format!("app{id}"), time, ..Default::default() }
    }

    #[test]
    fn the_list_is_most_recent_first_and_ten_long() {
        let mut l = Vec::new();
        for i in 1..=12 {
            push(&mut l, closed(i, i as i64 * 10));
        }
        assert_eq!(l.len(), KEEP);
        assert_eq!(l.iter().map(|c| c.id).collect::<Vec<_>>(), vec![12, 11, 10, 9, 8, 7, 6, 5, 4, 3]);
        // the latest is reopened first, or one by its id
        assert_eq!(take(&mut l, None).map(|c| c.id), Some(12));
        assert_eq!(take(&mut l, Some(5)).map(|c| c.id), Some(5));
        assert_eq!(take(&mut l, Some(99)), None);
        assert_eq!(l.first().map(|c| c.id), Some(11));
        assert_eq!(take(&mut Vec::new(), None), None);
        // the same time: the later id first
        let mut same = vec![closed(1, 5), closed(2, 5)];
        tidy(&mut same);
        assert_eq!(same[0].id, 2);
        // read back from the file in any order; broken entries dropped
        let text = json!({"closed": [closed(1, 10), closed(3, 30), {"class": ""}, {"class": "x"}, closed(2, 20)]}).to_string();
        assert_eq!(parse_file(&text).iter().map(|c| c.id).collect::<Vec<_>>(), vec![3, 2, 1]);
        assert!(parse_file("not json").is_empty());
    }

    fn dp1() -> Vec<Display> {
        vec![Display { name: "DP-1".into(), size: (1920, 1080) }]
    }

    #[test]
    fn the_plan_puts_it_back_where_it_was() {
        let c = Closed { id: 1, class: "org.gnome.Calculator".into(), entry: "org.gnome.Calculator".into(), workspace: 3, workspace_name: "3".into(), monitor: "DP-1".into(), floating: true, at: (100, 50), size: (400, 600), ..Default::default() };
        let p = plan(&c, true, &dp1(), &[1, 2, 3]).unwrap();
        assert_eq!(p.launch, Launch::Entry("org.gnome.Calculator".into()));
        assert_eq!(p.spec, r#"{ name = "tessera-reopen", match = { class = "^(org\\.gnome\\.Calculator)$" }, workspace = "3", float = true, size = "400 600", move = "100 50" }"#);
        // its space is gone: its display; the display gone too: no place
        let p = plan(&c, true, &dp1(), &[1]).unwrap();
        assert!(p.spec.contains("monitor = \"DP-1\"") && !p.spec.contains("workspace"));
        let p = plan(&c, true, &[], &[1]).unwrap();
        assert!(!p.spec.contains("monitor") && !p.spec.contains("move") && p.spec.contains("float = true"));
        // kept on a smaller display
        let small = vec![Display { name: "DP-1".into(), size: (300, 500) }];
        let p = plan(&Closed { at: (900, 900), ..c.clone() }, true, &small, &[3]).unwrap();
        assert!(p.spec.contains("size = \"300 500\", move = \"0 0\""), "{}", p.spec);
        // tiled, full screen, maximized; minimized: wherever you are
        let t = Closed { floating: false, fullscreen: 2, ..c.clone() };
        let p = plan(&t, true, &dp1(), &[3]).unwrap();
        assert!(p.spec.contains("fullscreen = true") && p.spec.contains("tile = true") && !p.spec.contains("size"));
        let p = plan(&Closed { fullscreen: 1, ..t.clone() }, true, &dp1(), &[3]).unwrap();
        assert!(p.spec.contains("maximize = true"));
        let m = Closed { workspace: 0, workspace_name: "special:minimized".into(), ..t.clone() };
        assert!(!plan(&m, true, &dp1(), &[3]).unwrap().spec.contains("workspace ="));
        // no entry any more: its command, else nothing
        let cmd = Closed { entry: String::new(), cmd: s(&["/opt/tool"]), ..c.clone() };
        assert_eq!(plan(&cmd, false, &dp1(), &[3]).unwrap().launch, Launch::Cmd(s(&["/opt/tool"])));
        assert_eq!(plan(&c, false, &dp1(), &[3]), None);
        // the rule's Lua turns any earlier one off first
        assert!(rule_lua("{ }").starts_with("if TESSERA_REOPEN then"));
        assert!(RULE_OFF.contains("set_enabled(false)"));
    }

    #[test]
    fn the_rule_ends_when_the_window_opens_or_an_old_one_is_raised() {
        let p = Pending { class: "firefox".into(), had: vec!["aa1".into()] };
        assert!(settles(&p, "openwindow", "5b2,2,firefox,Mozilla Firefox"));
        assert!(settles(&p, "openwindow", "5b2,2,Firefox,a, title"));
        assert!(!settles(&p, "openwindow", "5b2,2,foot,foot"));
        // single-instance: the window it had came forward
        assert!(settles(&p, "activewindowv2", "AA1"));
        assert!(!settles(&p, "activewindowv2", "cc3"));
        assert!(!settles(&p, "activewindowv2", ""));
    }

    #[test]
    fn windows_are_read_with_display_local_positions() {
        let clients = json!([
            {"address": "0x5A1", "class": "foot", "initialClass": "foot", "title": "~", "initialTitle": "foot", "pid": 42, "workspace": {"id": 2, "name": "2"}, "monitor": 1, "floating": true, "at": [2020, 110], "size": [800, 600], "fullscreen": 0},
            {"class": "no address"}
        ]);
        let monitors = json!([{"id": 0, "name": "eDP-1", "x": 0, "y": 0}, {"id": 1, "name": "DP-1", "x": 1920, "y": 0}]);
        let v = parse_clients(&clients, &monitors, |pid| vec![format!("prog{pid}")]);
        assert_eq!(v.len(), 1);
        let w = &v[0];
        assert_eq!((w.address.as_str(), w.monitor.as_str(), w.at, w.size, w.workspace, w.floating), ("5a1", "DP-1", (100, 110), (800, 600), 2, true));
        assert_eq!(w.cmdline, vec!["prog42"]);
        assert_eq!(w.initial_title, "foot");
    }
}
