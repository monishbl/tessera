//! Live activities anyone can post (24 Dec): the island shows what a script,
//! an app or a build says is going on, with how far it is, until it's done.
//!
//!   tessera-ui ipc call activity start  <key> title=… [name=value…]
//!   tessera-ui ipc call activity update <key> [name=value…]
//!   tessera-ui ipc call activity end    <key> [done|failed] [name=value…]
//!   tessera-ui ipc call activity list
//!
//! names: title, subtitle, icon (a Phosphor name), color (an accent's name or
//! #rrggbb), progress (0..1; `unknown`), left (seconds), pid (its owner), and
//! at most two `action=Label|what`, where what is
//!   open:<a web or mail link, or a file's whole path>
//!   owner:stop | owner:cancel | owner:usr1 | owner:usr2   a signal to the
//!       owner (SIGTERM, SIGINT, SIGUSR1, SIGUSR2)
//! and nothing else: an action never carries a command to run.
//!
//! What it's given isn't trusted: every text is cut to a length and cleaned
//! of control and text-direction characters, there are at most MAX at once
//! and STARTS new ones in ten seconds, and each part asks the island to
//! redraw at most four times a second. One with an owner goes when that
//! process does (its start time is kept: a pid used again isn't it); one
//! without goes when nothing was heard of it for QUIET_MS. They're kept in
//! $XDG_RUNTIME_DIR/tessera/activities.json, so a shell that restarts shows
//! them again (each checked again as if new, and gone after a login).
//!
//! The shell's own come through here as well, with buttons of their own:
//!   * a build (state `build`, glassbuild.rs: the shell, the glass plugin).
//!     While an update runs, it's drawn on the update's activity instead
//!     (island_live.rs), and never both;
//!   * notifications that report progress (`activity.note`, host-desktop's
//!     notif.rs: the standard `value` hint): one activity, not a pile.
//!
//! State `activities`: what's shown, oldest first. Calls: activity.press
//! [key, i], activity.dismiss [key], activity.note [id, …].

use crate::common::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use tessera_core::host::{Host, Service};

pub const MAX: usize = 8;
const STARTS: usize = 10;
const STARTS_MS: i64 = 10_000;
const TITLE: usize = 80;
const SUBTITLE: usize = 160;
const LABEL: usize = 24;
const LINK: usize = 2048;
/// an ownerless one that nothing was heard of for this long is over
const QUIET_MS: i64 = 5 * 60_000;
const DONE_MS: i64 = 5_000;
const FAILED_MS: i64 = 60_000;
/// how often the island hears of updates
const REDRAW_MS: i64 = 250;
const SAVE_MS: i64 = 2_000;
const LEFT_MAX: f64 = 7.0 * 86_400.0;
/// the shell's own keys: refused from outside
const OWN: &str = "tessera:";
const BUILD: &str = "tessera:build";
const COLORS: &[&str] = &["blue", "purple", "pink", "red", "orange", "yellow", "green", "teal", "cyan", "indigo", "graphite"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Is {
    #[default]
    Going,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Open(String),
    Signal(i32),
    /// the shell's own call (never from outside, never saved)
    Call(&'static str, Value),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub label: String,
    pub icon: &'static str,
    pub what: What,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    pub color: String,
    /// 0..1; None: not known
    pub progress: Option<f64>,
    /// when it should be over (ms; 0: not known)
    pub over_at: i64,
    pub started: i64,
    pub touched: i64,
    pub is: Is,
    /// when it leaves, once it ended
    pub leaves: i64,
    /// (pid, its start time)
    pub owner: Option<(i32, u64)>,
    pub actions: Vec<Action>,
    /// a build: the island draws its building animation
    pub build: bool,
}

// ── What's given, checked ───────────────────────────────────────────────

/// One line of at most `max` characters: no control characters, nothing
/// that turns the text's direction around (it could make a title read as
/// another one)
pub fn clean(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    let mut gap = false;
    for c in s.chars() {
        if matches!(c, '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{061c}' | '\u{feff}') {
            continue;
        }
        if c.is_control() || c.is_whitespace() {
            gap = !out.is_empty();
            continue;
        }
        if n + usize::from(gap) >= max {
            out.push('…');
            return out;
        }
        if gap {
            out.push(' ');
            n += 1;
            gap = false;
        }
        out.push(c);
        n += 1;
    }
    out
}

pub fn key_ok(k: &str) -> bool {
    !k.is_empty() && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

fn icon_ok(i: &str) -> bool {
    !i.is_empty() && i.len() <= 40 && i.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn color_ok(c: &str) -> bool {
    COLORS.contains(&c) || (c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 0..1, Some(None) for "not known"; None when it's neither
fn progress_of(v: &str) -> Option<Option<f64>> {
    if matches!(v, "" | "unknown" | "-1") {
        return Some(None);
    }
    v.parse::<f64>().ok().filter(|p| p.is_finite() && (0.0..=1.0).contains(p)).map(Some)
}

/// What a file's path may open: something that's there, and that opening
/// doesn't run (no program, launcher or package)
pub fn file_ok(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let p = std::path::Path::new(path);
    // (where it really is: a link to a launcher is that launcher)
    let Ok(real) = std::fs::canonicalize(p) else { return false };
    if !p.is_absolute() || real.starts_with("/proc") || real.starts_with("/dev") || real.starts_with("/sys") {
        return false;
    }
    let Ok(m) = std::fs::metadata(&real) else { return false };
    if m.is_dir() {
        return true;
    }
    let runs = |q: &std::path::Path| {
        let ext = q.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        ["desktop", "appimage", "jar", "exe", "msi", "bat", "lnk", "run", "sh", "flatpakref", "flatpakrepo"].contains(&ext.as_str())
    };
    m.is_file() && m.permissions().mode() & 0o111 == 0 && !runs(p) && !runs(&real)
}

fn open_ok(to: &str) -> bool {
    to.len() <= LINK && !to.chars().any(char::is_control) && (link_allowed(to) || (to.starts_with('/') && file_ok(to)))
}

/// `Label|open:…` or `Label|owner:…`
fn action_of(v: &str, owned: bool) -> Result<Action, String> {
    let (label, what) = v.split_once('|').ok_or("an action is Label|open:… or Label|owner:cancel")?;
    let label = clean(label, LABEL);
    if label.is_empty() {
        return Err("an action needs a label".into());
    }
    if let Some(to) = what.strip_prefix("open:") {
        if !open_ok(to) {
            return Err("an action opens a web or mail link, or a file that's there (by its whole path, no program)".into());
        }
        return Ok(Action { label, icon: if to.starts_with('/') { "folder-open" } else { "arrow-square-out" }, what: What::Open(to.into()) });
    }
    let (sig, icon) = match what {
        "owner:stop" => (libc::SIGTERM, "stop"),
        "owner:cancel" => (libc::SIGINT, "x"),
        "owner:usr1" => (libc::SIGUSR1, "lightning"),
        "owner:usr2" => (libc::SIGUSR2, "gear"),
        _ => return Err("an action is open:<link or file> or owner:stop, owner:cancel, owner:usr1, owner:usr2".into()),
    };
    if !owned {
        return Err("an owner: action needs pid=".into());
    }
    Ok(Action { label, icon, what: What::Signal(sig) })
}

/// `name=value…` put on an entry (nothing is changed when one is wrong)
fn put_on(e: &Entry, fields: &[String], now: i64, born: &dyn Fn(i32) -> Option<u64>) -> Result<Entry, String> {
    let mut e = e.clone();
    let mut acts: Option<Vec<&str>> = None;
    for f in fields {
        let (name, v) = f.split_once('=').ok_or_else(|| format!("{}: expected name=value", clean(f, 40)))?;
        match name {
            "title" => {
                let t = clean(v, TITLE);
                if t.is_empty() {
                    return Err("title is empty".into());
                }
                e.title = t;
            }
            "subtitle" => e.subtitle = clean(v, SUBTITLE),
            "icon" if icon_ok(v) => e.icon = v.into(),
            "color" if color_ok(v) => e.color = v.into(),
            "progress" => e.progress = progress_of(v).ok_or("progress is 0 to 1, or unknown")?,
            "left" => {
                let s = v.parse::<f64>().ok().filter(|s| s.is_finite() && (0.0..=LEFT_MAX).contains(s)).ok_or("left is seconds, a week at most")?;
                e.over_at = if s > 0.0 { now + (s * 1000.0) as i64 } else { 0 };
            }
            "pid" => {
                let pid = v.parse::<i32>().ok().filter(|p| *p > 1).ok_or("pid isn't a process")?;
                e.owner = Some((pid, born(pid).ok_or("pid isn't a running process of yours")?));
            }
            "action" => acts.get_or_insert_with(Vec::new).push(v),
            "icon" => return Err("icon is a Phosphor name (hammer, download-simple)".into()),
            "color" => return Err("color is an accent's name or #rrggbb".into()),
            _ => return Err(format!("{}: not a field", clean(name, 40))),
        }
    }
    if let Some(l) = acts {
        if l.len() > 2 {
            return Err("two actions at most".into());
        }
        e.actions = l.iter().filter(|a| !a.is_empty()).map(|a| action_of(a, e.owner.is_some())).collect::<Result<_, _>>()?;
    }
    e.touched = now;
    Ok(e)
}

/// When a process of yours started (clock ticks since boot): with its pid,
/// which process it is. None: gone, or someone else's
pub fn born(pid: i32) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let dir = format!("/proc/{pid}");
    // SAFETY: getuid never fails
    if std::fs::metadata(&dir).ok()?.uid() != unsafe { libc::getuid() } {
        return None;
    }
    let t = std::fs::read_to_string(format!("{dir}/stat")).ok()?;
    let rest: Vec<&str> = t.rsplit_once(')')?.1.split_whitespace().collect();
    // (ended, its parent hasn't noticed: over)
    if rest.first() == Some(&"Z") {
        return None;
    }
    rest.get(19)?.parse().ok()
}

// ── The list ────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct Store {
    pub list: Vec<Entry>,
    starts: VecDeque<i64>,
}

impl Store {
    pub fn at(&self, key: &str) -> Option<usize> {
        self.list.iter().position(|e| e.key == key)
    }

    /// start, update or end, from outside
    pub fn ask(&mut self, func: &str, args: &[String], now: i64, born: &dyn Fn(i32) -> Option<u64>) -> Result<(), String> {
        let key = args.first().map(String::as_str).unwrap_or("");
        if !key_ok(key) || key.starts_with(OWN) {
            return Err("the key is 1 to 64 letters, digits, . _ : or -".into());
        }
        let here = self.at(key);
        match func {
            "start" => {
                if here.is_none() {
                    self.starts.retain(|t| now - t < STARTS_MS);
                    if self.starts.len() >= STARTS {
                        return Err("too many new ones: wait a few seconds".into());
                    }
                    if self.list.iter().filter(|e| !e.key.starts_with(OWN)).count() >= MAX {
                        return Err(format!("{MAX} are shown already"));
                    }
                }
                let new = Entry { key: key.into(), icon: "circle-notch".into(), color: "blue".into(), started: now, ..Default::default() };
                let e = put_on(&new, &args[1..], now, born)?;
                if e.title.is_empty() {
                    return Err("it needs a title=".into());
                }
                match here {
                    Some(i) => self.list[i] = e,
                    None => {
                        self.starts.push_back(now);
                        self.list.push(e);
                    }
                }
            }
            "update" => {
                let i = here.ok_or("there's no such activity: start it first")?;
                if self.list[i].is != Is::Going {
                    return Err("it has ended".into());
                }
                self.list[i] = put_on(&self.list[i], &args[1..], now, born)?;
            }
            "end" => {
                let i = here.ok_or("there's no such activity")?;
                let (is, rest) = match args.get(1).map(String::as_str) {
                    Some("failed") => (Is::Failed, &args[2..]),
                    Some("done") => (Is::Done, &args[2..]),
                    _ => (Is::Done, &args[1..]),
                };
                let e = put_on(&self.list[i], rest, now, born)?;
                self.list[i] = e;
                self.end(key, is, now);
            }
            _ => return Err("start, update, end or list".into()),
        }
        Ok(())
    }

    pub fn end(&mut self, key: &str, is: Is, now: i64) {
        let Some(i) = self.at(key) else { return };
        let e = &mut self.list[i];
        e.is = is;
        e.over_at = 0;
        e.touched = now;
        e.leaves = now + if is == Is::Failed { FAILED_MS } else { DONE_MS };
        if is == Is::Done {
            e.progress = Some(1.0);
        }
        // (nobody left to signal)
        e.actions.retain(|a| !matches!(a.what, What::Signal(_)));
    }

    /// Put one of the shell's own in (or in place of the last)
    pub fn put(&mut self, e: Entry) {
        match self.at(&e.key) {
            Some(i) => self.list[i] = e,
            None => self.list.push(e),
        }
    }

    pub fn drop_key(&mut self, key: &str) {
        self.list.retain(|e| e.key != key);
    }

    /// Once a second: what has left, whose owner is gone, what went quiet.
    /// Whether anything changed
    pub fn sweep(&mut self, now: i64, born: &dyn Fn(i32) -> Option<u64>) -> bool {
        let n = self.list.len();
        self.list.retain(|e| match e.is {
            Is::Going if e.key == BUILD => true,
            Is::Going => match e.owner {
                Some((pid, at)) => born(pid) == Some(at),
                None => now - e.touched < QUIET_MS,
            },
            _ => now < e.leaves,
        });
        n != self.list.len()
    }

    pub fn save(&self) -> Value {
        let is = |e: &Entry| match e.is {
            Is::Going => "going",
            Is::Done => "done",
            Is::Failed => "failed",
        };
        Value::Array(
            self.list
                .iter()
                .filter(|e| !e.key.starts_with(OWN))
                .map(|e| {
                    let acts: Vec<String> = e
                        .actions
                        .iter()
                        .filter_map(|a| match &a.what {
                            What::Open(to) => Some(format!("{}|open:{to}", a.label)),
                            What::Signal(s) => Some(format!("{}|owner:{}", a.label, match *s { libc::SIGTERM => "stop", libc::SIGINT => "cancel", libc::SIGUSR1 => "usr1", _ => "usr2" })),
                            What::Call(..) => None,
                        })
                        .collect();
                    json!({"key": e.key, "title": e.title, "subtitle": e.subtitle, "icon": e.icon, "color": e.color, "progress": e.progress, "overAt": e.over_at,
                           "started": e.started, "touched": e.touched, "is": is(e), "leaves": e.leaves, "pid": e.owner.map(|o| o.0), "born": e.owner.map(|o| o.1), "actions": acts})
                })
                .collect(),
        )
    }

    /// Back after a restart of the shell: each goes through the same checks
    /// as one from outside, and its owner has to be the same process still
    pub fn load(v: &Value, now: i64, born: &dyn Fn(i32) -> Option<u64>) -> Store {
        let mut s = Store::default();
        for x in v.as_array().into_iter().flatten().take(MAX) {
            let t = |k: &str| x[k].as_str().unwrap_or("").to_string();
            let mut args = vec![t("key"), format!("title={}", t("title")), format!("subtitle={}", t("subtitle")), format!("icon={}", t("icon")), format!("color={}", t("color"))];
            if let Some(p) = x["progress"].as_f64() {
                args.push(format!("progress={p}"));
            }
            if let Some(pid) = x["pid"].as_i64() {
                if x["born"].as_u64().is_none() || i32::try_from(pid).ok().and_then(born) != x["born"].as_u64() {
                    continue;
                }
                args.push(format!("pid={pid}"));
            }
            args.extend(x["actions"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|a| format!("action={a}")));
            if s.ask("start", &args, now, born).is_err() {
                continue;
            }
            let past = |k: &str| x[k].as_i64().filter(|t| *t > 0 && *t <= now);
            let Some(e) = s.list.last_mut() else { continue };
            e.started = past("started").unwrap_or(now);
            e.touched = past("touched").unwrap_or(now);
            e.over_at = x["overAt"].as_i64().filter(|t| *t > now && *t - now <= (LEFT_MAX * 1000.0) as i64).unwrap_or(0);
            let key = e.key.clone();
            match x["is"].as_str() {
                Some("done") => s.end(&key, Is::Done, now),
                Some("failed") => s.end(&key, Is::Failed, now),
                _ => {}
            }
        }
        s.starts.clear();
        s.sweep(now, born);
        s
    }

    /// The state `activities`, which `live` draws from
    fn shown(&self) -> Value {
        Value::Array(
            self.list
                .iter()
                .map(|e| {
                    json!({"key": e.key, "title": e.title, "subtitle": e.subtitle, "icon": e.icon, "color": e.color, "progress": e.progress.unwrap_or(-1.0),
                           "overAt": e.over_at, "started": e.started, "build": e.build,
                           "is": match e.is { Is::Going => 0, Is::Done => 1, Is::Failed => 2 },
                           "actions": e.actions.iter().map(|a| json!({"label": a.label, "icon": a.icon, "danger": matches!(a.what, What::Signal(libc::SIGINT | libc::SIGTERM))})).collect::<Vec<_>>()})
                })
                .collect(),
        )
    }
}

/// One of the state's as the island takes a live activity (island.rs `Live`):
/// (its kind, "act:<key>", and what it shows). `now`: its clocks count here
pub fn live(e: &Value, now: i64, dark: bool) -> (String, Value) {
    let t = |k: &str| e[k].as_str().unwrap_or("").to_string();
    let key = t("key");
    let is = e["is"].as_i64().unwrap_or(0);
    let p = e["progress"].as_f64().unwrap_or(-1.0);
    let mut controls: Vec<Value> = e["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, a)| json!({"piece": format!("act{i}"), "icon": a["icon"], "fill": false, "on": true, "danger": a["danger"], "name": a["label"], "act": {"call": "activity.press", "args": [key, i]}}))
        .collect();
    if is != 0 {
        controls.push(json!({"piece": "dismiss", "icon": "x", "fill": false, "on": true, "danger": false, "name": "Dismiss", "act": {"call": "activity.dismiss", "args": [key]}}));
    }
    let over = e["overAt"].as_i64().unwrap_or(0);
    let mut detail: Vec<String> = Vec::new();
    if !t("subtitle").is_empty() {
        detail.push(t("subtitle"));
    }
    if is == 0 && over > now {
        detail.push(tessera_core::build_progress::left((over - now) as f64 / 1000.0));
    }
    let since = (now - e["started"].as_i64().unwrap_or(now)).max(0) / 1000;
    if detail.is_empty() {
        detail.push(match is {
            0 => crate::island_live::fmt(since),
            1 => "Done".into(),
            _ => "It didn't finish".into(),
        });
    }
    let color = t("color");
    (
        format!("act:{key}"),
        json!({
            "icon": match is { 1 => "check".to_string(), 2 => "warning".into(), _ => t("icon") },
            "color": if is == 2 { tessera_core::theme::accent_hex("red", dark) } else if color.starts_with('#') { color } else { tessera_core::theme::accent_hex(&color, dark) },
            "title": t("title"),
            "time": if is != 0 { String::new() } else if p >= 0.0 { format!("{}%", (p * 100.0).floor()) } else { crate::island_live::fmt(since) },
            "detail": detail.join(" · "),
            // (a bar while it goes; the end says itself)
            "progress": if is == 0 { p } else { -1.0 },
            "controls": controls,
            "build": if e["build"] == true { is + 1 } else { 0 },
            "built": p,
        }),
    )
}

// ── The shell's own: builds ─────────────────────────────────────────────

/// What the last build seen running was, and how it ended: only then is an
/// end shown (the file keeps the last build's for good)
#[derive(Default)]
pub struct Builds {
    seen: Option<f64>,
}

impl Builds {
    /// The state `build` (glassbuild.rs any_build) and whether an update is
    /// running (it draws its builds itself) and glass waits for a new login
    pub fn follow(&mut self, s: &mut Store, b: &Value, updating: bool, waiting: bool, now: i64) -> bool {
        let id = b["id"].as_f64();
        let before = s.at(BUILD).map(|i| s.list[i].clone());
        if b["active"] == true {
            self.seen = id;
            if updating {
                s.drop_key(BUILD);
            } else {
                let t = |k: &str| b[k].as_str().unwrap_or("").to_string();
                let started = id.map_or(now, |i| (i * 1000.0) as i64);
                s.put(Entry {
                    key: BUILD.into(),
                    title: t("title"),
                    // (the glass plugin's step is only its title again)
                    subtitle: [if b["glass"] == true { String::new() } else { t("step") }, t("time")].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · "),
                    icon: "hammer".into(),
                    color: "blue".into(),
                    progress: b["fraction"].as_f64().filter(|f| *f >= 0.0),
                    started,
                    touched: now,
                    build: true,
                    actions: vec![Action { label: "Show log".into(), icon: "terminal-window", what: What::Call("glassbuild.log", json!([])) }],
                    ..Default::default()
                });
            }
        } else if self.seen.is_some() {
            let same = self.seen == id;
            self.seen = None;
            let (done, failed) = (same && b["done"] == true, same && b["failed"] == true);
            match s.at(BUILD) {
                Some(i) if done || failed => {
                    let glass = b["glass"] == true;
                    let e = &mut s.list[i];
                    e.title = b["title"].as_str().unwrap_or("").to_string();
                    e.subtitle = if failed {
                        clean(b["step"].as_str().unwrap_or(""), SUBTITLE)
                    } else if glass && waiting {
                        "Used from your next login: Hyprland was updated".into()
                    } else {
                        String::new()
                    };
                    let log = Action { label: "Show log".into(), icon: "terminal-window", what: What::Call("glassbuild.log", json!([])) };
                    e.actions = match (failed, glass) {
                        (true, true) => vec![Action { label: "Try again".into(), icon: "arrow-clockwise", what: What::Call("glassbuild.start", json!([])) }, log],
                        (true, false) => vec![log],
                        _ => vec![],
                    };
                    s.end(BUILD, if failed { Is::Failed } else { Is::Done }, now);
                }
                // (stopped, or gone without a word)
                _ => s.drop_key(BUILD),
            }
        }
        before != s.at(BUILD).map(|i| s.list[i].clone())
    }
}

// ── The service ─────────────────────────────────────────────────────────

#[derive(Default)]
pub struct Activities {
    store: Store,
    builds: Builds,
    /// a notification's first value, until it moved
    noted: BTreeMap<i64, f64>,
    dirty: bool,
    told: i64,
    /// something from outside changed and isn't in the file yet
    unsaved: bool,
    saved: i64,
}

fn file() -> PathBuf {
    runtime_dir().join("tessera/activities.json")
}

impl Activities {
    fn save(&mut self, now: i64) {
        self.unsaved = false;
        self.saved = now;
        let (path, v) = (file(), self.store.save());
        if v.as_array().is_some_and(Vec::is_empty) {
            let _ = std::fs::remove_file(path);
            return;
        }
        // (memory, not a disk: $XDG_RUNTIME_DIR; the folder is the IPC's, 0700)
        let new = path.with_extension("new");
        if std::fs::write(&new, v.to_string()).is_ok() {
            let _ = std::fs::rename(&new, &path);
        }
    }

    fn tell(&mut self, h: &mut Host, now: i64) {
        self.dirty = false;
        self.told = now;
        let on = cfg_bool(h.cfg(), "island.activities", true);
        h.set_state("activities", if on { self.store.shown() } else { json!([]) });
    }

    fn press(&mut self, h: &mut Host, key: &str, i: usize) {
        let Some(e) = self.store.at(key).map(|n| self.store.list[n].clone()) else { return };
        match e.actions.get(i).map(|a| a.what.clone()) {
            // (looked at again: the file may be another one by now)
            Some(What::Open(to)) if open_ok(&to) => {
                if to.starts_with('/') {
                    launch_open(&to);
                } else {
                    open_link(&to);
                }
            }
            Some(What::Signal(sig)) => {
                if let Some((pid, at)) = e.owner {
                    if pid > 1 && born(pid) == Some(at) {
                        // SAFETY: a signal to a process of ours, just checked to be the one that asked
                        unsafe { libc::kill(pid, sig) };
                    }
                }
            }
            Some(What::Call(c, args)) => {
                if c == "glassbuild.start" {
                    self.store.drop_key(key);
                }
                h.ask(c, args);
            }
            _ => {}
        }
    }

    /// activity.note [id, {app, title, value}]: a notification that reports
    /// progress (null: it was closed). It's something going on once it has
    /// moved up: a script's one-off "Volume 40%" has a value too
    fn note(&mut self, id: i64, n: &Value, now: i64) {
        let key = format!("{OWN}note:{id}");
        let was = self.store.at(&key).map(|i| self.store.list[i].clone());
        let value = n["value"].as_f64().filter(|v| v.is_finite() && *v >= 0.0);
        match value {
            Some(v) if v < 100.0 => {
                if was.is_none() {
                    if self.noted.len() >= 64 {
                        self.noted.clear();
                    }
                    if v <= *self.noted.entry(id).or_insert(v) {
                        return;
                    }
                }
                let (title, app) = (clean(n["title"].as_str().unwrap_or(""), TITLE), clean(n["app"].as_str().unwrap_or(""), TITLE));
                if title.is_empty() && app.is_empty() || (was.is_none() && self.store.list.len() >= 2 * MAX) {
                    return;
                }
                self.store.put(Entry {
                    key,
                    title: if title.is_empty() { app.clone() } else { title },
                    subtitle: app,
                    icon: "download-simple".into(),
                    color: "blue".into(),
                    progress: Some(v / 100.0),
                    started: was.map_or(now, |w| w.started),
                    touched: now,
                    ..Default::default()
                });
            }
            // (100: it's over; closed before that: gone, nothing claimed)
            _ if was.is_none() => {
                self.noted.remove(&id);
                return;
            }
            Some(_) if was.as_ref().is_some_and(|w| w.is == Is::Going) => self.store.end(&key, Is::Done, now),
            None if was.as_ref().is_some_and(|w| w.is == Is::Going) => self.store.drop_key(&key),
            _ => return,
        }
        self.noted.remove(&id);
        self.dirty = true;
    }
}

impl Service for Activities {
    fn name(&self) -> &'static str {
        "Activities"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["activity"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["activity"]
    }
    fn start(&mut self, h: &mut Host) {
        let now = now_ms();
        if let Some(v) = std::fs::read_to_string(file()).ok().filter(|t| t.len() < 1 << 18).and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            self.store = Store::load(&v, now, &born);
        }
        self.tell(h, now);
        if !sandboxed() {
            std::thread::spawn(ensure_command);
        }
    }
    fn config_changed(&mut self, _h: &mut Host) {
        self.dirty = true;
    }
    fn ipc(&mut self, _h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        if func == "list" {
            return Some(self.store.save().to_string());
        }
        if !["start", "update", "end"].contains(&func) {
            tessera_core::host::ipc_unknown();
            return None;
        }
        match self.store.ask(func, args, now_ms(), &born) {
            Ok(()) => {
                self.dirty = true;
                self.unsaved = true;
                None
            }
            Err(e) => Some(format!("activity: {e}")),
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let key = args[0].as_str().unwrap_or("");
        match call {
            "activity.press" => {
                self.press(h, key, args[1].as_u64().unwrap_or(99) as usize);
                self.dirty = true;
            }
            "activity.dismiss" => {
                self.store.drop_key(key);
                self.dirty = true;
                self.unsaved = true;
            }
            "activity.note" => self.note(args[0].as_i64().unwrap_or(0), &args[1], now_ms()),
            _ => eprintln!("tessera-ui: host: no {call}"),
        }
    }
    /// After every turn (before the island's own: services() has this first):
    /// the build's state followed, and what changed told, four times a second
    /// at most (the last of a burst goes with the next second)
    fn settled(&mut self, h: &mut Host) {
        let now = now_ms();
        let (updating, waiting) = (h.state("sysupdate")["running"] == true, h.state("glassBuild")["waiting"] == true);
        let b = h.state("build");
        if b.is_object() || self.builds.seen.is_some() {
            let b = b.clone();
            self.dirty |= self.builds.follow(&mut self.store, &b, updating, waiting, now);
        }
        if self.dirty && now - self.told >= REDRAW_MS {
            self.tell(h, now);
        }
        if self.unsaved && now - self.saved >= SAVE_MS {
            self.save(now);
        }
    }
    fn every_second(&mut self, _h: &mut Host, _n: u64) {
        // (nothing going on: nothing looked at)
        if !self.store.list.is_empty() && self.store.sweep(now_ms(), &born) {
            self.dirty = true;
            self.unsaved = true;
        }
    }
    fn quit(&mut self, _h: &mut Host) {
        if self.unsaved {
            self.save(now_ms());
        }
    }
}

/// tessera-run (tools/tessera-run: a command shown as an activity) beside the
/// tessera command, on installs from before there was one: updates don't copy
/// commands. Only next to an installed tessera, and never over a file of
/// yours by that name
fn ensure_command() {
    use std::os::unix::fs::PermissionsExt;
    let bin = home().join(".local/bin");
    let (from, to) = (tessera_core::env::root().join("tools/tessera-run"), bin.join("tessera-run"));
    let Ok(new) = std::fs::read(&from) else { return };
    if !bin.join("tessera").is_file() {
        return;
    }
    match std::fs::read(&to) {
        Ok(old) if old == new || !String::from_utf8_lossy(&old).contains("tessera-run: a command as a live activity") => return,
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return,
        _ => {}
    }
    let tmp = bin.join(".tessera-run.new");
    if std::fs::write(&tmp, new).is_ok() && std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).is_ok() {
        let _ = std::fs::rename(&tmp, &to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }
    /// pid 100 started at 7; nothing else runs
    fn only(pid: i32) -> Option<u64> {
        (pid == 100).then_some(7)
    }

    #[test]
    fn started_updated_ended() {
        let mut s = Store::default();
        s.ask("start", &a(&["backup", "title=Backing up", "progress=0.25", "left=240", "icon=hammer"]), 1000, &only).unwrap();
        s.ask("update", &a(&["backup", "progress=0.5", "subtitle=Photos"]), 2000, &only).unwrap();
        let (kind, l) = live(&s.shown()[0], 2000, true);
        assert_eq!((kind.as_str(), l["title"].as_str(), l["time"].as_str(), l["detail"].as_str()), ("act:backup", Some("Backing up"), Some("50%"), Some("Photos · about 4 min left")));
        s.ask("end", &a(&["backup", "failed", "subtitle=The disk is full"]), 3000, &only).unwrap();
        let l = live(&s.shown()[0], 3000, true).1;
        assert_eq!((l["icon"].as_str(), l["detail"].as_str(), l["progress"].as_f64()), (Some("warning"), Some("The disk is full"), Some(-1.0)));
        assert!(s.ask("update", &a(&["backup", "progress=0.9"]), 3000, &only).is_err());
        assert!(!s.sweep(3000 + FAILED_MS - 1, &only));
        assert!(s.sweep(3000 + FAILED_MS, &only) && s.list.is_empty());
    }

    #[test]
    fn what_its_given_is_checked() {
        let mut s = Store::default();
        for bad in [
            &["", "title=x"][..], &["a b", "title=x"], &["tessera:build", "title=x"], &["k"], &["k", "title= \n "], &["k", "title=x", "progress=NaN"], &["k", "title=x", "progress=inf"],
            &["k", "title=x", "progress=1.2"], &["k", "title=x", "left=-3"], &["k", "title=x", "left=NaN"], &["k", "title=x", "color=url(x)"], &["k", "title=x", "icon=../x"], &["k", "title=x", "pid=1"],
            &["k", "title=x", "pid=101"], &["k", "title=x", "command=rm"], &["k", "title=x", "action=Go|run:rm -rf /"], &["k", "title=x", "action=Go|open:file:///bin/sh"], &["k", "title=x", "action=Go|open:/bin/sh"],
            &["k", "title=x", "action=Go|open:javascript:1"], &["k", "title=x", "action=Stop|owner:cancel"], &["k", "title=x", "pid=100", "action=Stop|owner:kill"],
        ] {
            assert!(s.ask("start", &a(bad), 0, &only).is_err(), "{bad:?}");
        }
        assert!(s.list.is_empty());
        s.ask("start", &a(&["k", "title=a\u{202e}b\nc\u{7}d", "pid=100", "action=Stop|owner:cancel", "action=Site|open:https://example.org"]), 0, &only).unwrap();
        assert_eq!(s.list[0].title, "ab c d");
        assert_eq!(s.list[0].actions.len(), 2);
        assert_eq!(clean(&"x".repeat(300), 80).chars().count(), 81);
    }

    #[test]
    fn only_so_many() {
        let mut s = Store::default();
        for i in 0..MAX {
            s.ask("start", &a(&[&format!("k{i}"), "title=x"]), 0, &only).unwrap();
        }
        assert!(s.ask("start", &a(&["more", "title=x"]), 0, &only).is_err());
        // (the same one again isn't a new one)
        s.ask("start", &a(&["k0", "title=y"]), 0, &only).unwrap();
        // a script gone wild: so many starts in ten seconds
        let mut s = Store::default();
        let ok = (0..50).filter(|i| s.ask("start", &a(&[&format!("k{i}"), "title=x"]), 0, &only).map(|_| s.drop_key(&format!("k{i}"))).is_ok()).count();
        assert_eq!(ok, STARTS);
        assert!(s.ask("start", &a(&["later", "title=x"]), STARTS_MS, &only).is_ok());
    }

    #[test]
    fn gone_with_its_owner_or_after_a_silence() {
        let mut s = Store::default();
        s.ask("start", &a(&["owned", "title=x", "pid=100"]), 0, &only).unwrap();
        s.ask("start", &a(&["loose", "title=x"]), 0, &only).unwrap();
        assert!(!s.sweep(QUIET_MS - 1, &only));
        assert!(s.sweep(QUIET_MS, &only));
        assert_eq!(s.list.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["owned"]);
        // (its pid is another process's now)
        assert!(s.sweep(QUIET_MS, &|_| Some(8)) && s.list.is_empty());
    }

    #[test]
    fn a_restart_of_the_shell_keeps_them() {
        let mut s = Store::default();
        s.ask("start", &a(&["k", "title=Copying", "progress=0.5", "pid=100", "action=Stop|owner:cancel"]), 1000, &only).unwrap();
        s.put(Entry { key: BUILD.into(), title: "x".into(), ..Default::default() });
        let v = s.save();
        let back = Store::load(&v, 5000, &only);
        assert_eq!((back.list.len(), back.list[0].started, back.list[0].progress), (1, 1000, Some(0.5)));
        assert_eq!(back.list[0].actions, s.list[0].actions);
        // its owner ended meanwhile, or its pid is another's; a file someone edited
        assert!(Store::load(&v, 5000, &|_| None).list.is_empty());
        assert!(Store::load(&v, 5000, &|_| Some(9)).list.is_empty());
        assert!(Store::load(&json!([{"key": "x y"}, 3, {"key": "k", "title": "t", "icon": "a", "color": "blue", "actions": ["Go|run:x"]}]), 0, &only).list.is_empty());
    }

    #[test]
    fn a_build_while_it_runs_and_how_it_ended() {
        let (mut s, mut b) = (Store::default(), Builds::default());
        // (the last build's end, from before the shell started: nothing)
        assert!(!b.follow(&mut s, &json!({"done": true, "id": 5.0, "title": "The glass plugin"}), false, false, 0));
        let on = json!({"active": true, "id": 6.0, "title": "Building the glass plugin", "step": "x", "time": "0:16 · about 1 min left", "fraction": 0.4, "glass": true});
        assert!(b.follow(&mut s, &on, false, false, 0));
        let l = live(&s.shown()[0], 0, true).1;
        assert_eq!((l["detail"].as_str(), l["build"].as_i64(), l["time"].as_str()), (Some("0:16 · about 1 min left"), Some(1), Some("40%")));
        assert!(b.follow(&mut s, &json!({"failed": true, "id": 6.0, "title": "The glass plugin didn't build", "step": "main.cpp:1: no", "glass": true}), false, false, 9));
        let l = live(&s.shown()[0], 9, true).1;
        assert_eq!((l["build"].as_i64(), l["controls"][0]["name"].as_str(), l["controls"][1]["name"].as_str()), (Some(3), Some("Try again"), Some("Show log")));
        // the next one, worked; the new Hyprland isn't the one running
        b.follow(&mut s, &on, false, false, 10);
        b.follow(&mut s, &json!({"done": true, "id": 6.0, "title": "Glass is ready", "glass": true}), false, true, 11);
        assert!(live(&s.shown()[0], 11, true).1["detail"].as_str().unwrap().contains("next login"));
        // stopped without a word: gone
        b.follow(&mut s, &on, false, false, 12);
        b.follow(&mut s, &Value::Null, false, false, 13);
        assert!(s.list.is_empty());
        // an update draws it itself
        b.follow(&mut s, &on, true, false, 14);
        assert!(s.list.is_empty());
        b.follow(&mut s, &json!({"done": true, "id": 6.0}), true, false, 15);
        assert!(s.list.is_empty());
    }

    #[test]
    fn a_notification_with_progress_is_one_activity() {
        let mut x = Activities::default();
        for v in [3, 40, 80] {
            x.note(12, &json!({"app": "Files", "title": "film.mkv", "value": v}), 0);
        }
        assert_eq!((x.store.list.len(), x.store.list[0].progress), (1, Some(0.8)));
        x.note(12, &json!({"app": "Files", "title": "film.mkv", "value": 100}), 0);
        assert_eq!(x.store.list[0].is, Is::Done);
        x.note(13, &json!({"app": "Files", "title": "b", "value": 5}), 0);
        assert_eq!(x.store.list.len(), 1); // (not moved yet)
        x.note(13, &json!({"app": "Files", "title": "b", "value": 6}), 0);
        assert_eq!(x.store.list.len(), 2);
        x.note(13, &Value::Null, 0);
        assert_eq!(x.store.list.len(), 1);
        // (one that never said a progress: nothing)
        x.note(14, &json!({"app": "Mail", "title": "hello", "value": -1}), 0);
        assert_eq!(x.store.list.len(), 1);
    }
}
