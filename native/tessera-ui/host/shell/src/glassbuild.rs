//! Settings → Appearance's "Glass effect is off" row, the shell's side: what
//! is known of the tessera-glass plugin's build (the state `glassBuild`, in
//! Settings' look feed), and its Build glass button, which builds it inside
//! the shell, not in a terminal: tools/build-plugin.sh --load, detached
//! (setsid), from the checkout tessera_core::env::root() finds, else the
//! installed copy of its sources ($XDG_DATA_HOME/tessera/src). The script runs
//! through tools/build-progress.py, so how far it is, and why it failed, are
//! in $XDG_STATE_HOME/tessera/build-progress.json (and its output in
//! build.log); a thread here reads that, the plugin's built-for file and the
//! running Hyprland's version, and says when they change. When the build ends
//! the plugin is pinged at once (the row goes when it answers).
//!
//! It looks when something changed, not on a clock (24 Dec: every 5 s, all
//! day): inotify on the two folders, and on pacman's own (/var/lib/pacman:
//! its lock comes and goes with every install, whoever ran it: a terminal,
//! yay, pamac). A few seconds after packages changed, a plugin that was built
//! for another Hyprland or library (tools/glass-abi.py) is built again
//! (glass-refused.sh stale: once for each state, never in a bundle), so the
//! next login has its glass. Only while a build runs is it read each second.
//!
//! State `glassBuild`: running, headers (Hyprland's version, its headers'),
//! builtFor, built (the plugin file is there), build {active, failed,
//! fraction, time, error, log}, other (another build is running), starting
//! (Build was just pressed), skipped (pressed in a sandbox: never run there),
//! stale (the plugin there was built for another Hyprland than the installed
//! one), needsLogin (Hyprland was replaced under this session), waiting (and
//! a new build is there, for the next login),
//! fake (a sandbox's made-up state, from $XDG_RUNTIME_DIR/tessera-fake-glass,
//! for screenshots of each state: missing, updated, outdated, unloaded,
//! failed, headers, building, waiting, ok).
//!
//! Calls: glassbuild.start, glassbuild.log (opens build.log).

use crate::common::*;
use serde_json::{json, Value};
use std::any::Any;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tessera_core::host::{Host, Service};

/// The progress file's label for the plugin's builds (build-plugin.sh's)
const LABEL: &str = "tessera-glass";

enum Msg {
    /// what the thread read (changed since last time)
    Read(Value),
    /// packages changed (or the session is new), and the plugin is stale
    Stale,
}

/// What wakes the reader
enum Wake {
    /// something in one of its two folders changed
    Files,
    /// pacman's folder did: an install started or ended
    Packages,
    /// Build was pressed: every second for a while
    Fast,
}

/// pacman's own folder, and the lock in it while it works
const PACMAN: &str = "/var/lib/pacman";
/// how long packages must be quiet (yay and an update run pacman more than
/// once), and how long after a login the first look waits
const QUIET: Duration = Duration::from_secs(5);
const AFTER_LOGIN: Duration = Duration::from_secs(40);

#[derive(Default)]
pub struct GlassBuild {
    /// when Build was pressed (ms), until its build shows in the progress file
    starting: Option<i64>,
    skipped: bool,
    /// the last reading, and whether its build was running
    read: Value,
    was_active: bool,
    /// wakes the reader at once (and makes it read every second for a while)
    wake: Option<mpsc::Sender<Wake>>,
    /// the plugin is to be built again once no update is running
    rebuild: bool,
}

/// The X.Y.Z of a version string ("v0.57.2-b", "Hyprland 0.57.2 built from …")
pub fn xyz(v: &str) -> String {
    let start = v.find(|c: char| c.is_ascii_digit()).unwrap_or(v.len());
    let rest = &v[start..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    rest[..end].trim_end_matches('.').to_string()
}

/// The running Hyprland's version (`hyprctl version -j`: "version", else "tag")
fn running_version() -> String {
    if let Some(j) = capture(&["hyprctl", "version", "-j"]).and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        for k in ["version", "tag"] {
            let v = xyz(j[k].as_str().unwrap_or(""));
            if !v.is_empty() {
                return v;
            }
        }
    }
    capture(&["hyprctl", "version"]).map(|t| xyz(t.lines().next().unwrap_or(""))).unwrap_or_default()
}

/// The installed headers' version (what a build now would be for)
fn headers_version() -> String {
    capture(&["pkg-config", "--modversion", "hyprland"]).map(|t| xyz(&t)).unwrap_or_default()
}

/// Where the build runs from: the checkout (root()) when it has the plugin's
/// sources and the script, else the installed copy of them
pub fn source_dir(root: PathBuf, data: PathBuf) -> PathBuf {
    let has = |d: &PathBuf| d.join("tools/build-plugin.sh").is_file() && d.join("hypr/plugin/tessera-glass/Makefile").is_file();
    if has(&root) {
        root
    } else {
        data.join("src")
    }
}

/// The plugin files this session's Hyprland config may load (hypr/tessera/glass.lua's
/// candidates: a console session from a checkout loads the checkout's build)
fn plugin_files() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if tessera_core::env::var("TTY").as_deref() == Some("1") {
        v.push(tessera_core::env::root().join("hypr/plugin/tessera-glass/tessera-glass.so"));
    }
    let data = data_dir();
    v.push(data.join("tessera-glass.so"));
    v
}

/// What a progress snapshot says of the plugin's build (Null: none of its)
pub fn build_of(snap: &Value, now: f64, alive: bool) -> Value {
    if snap["label"] != LABEL {
        return Value::Null;
    }
    // (a failure stays until the next build: it says why glass is off)
    if snap["phase"] == "failed" {
        return json!({"active": false, "failed": true, "error": snap["error"].as_str().unwrap_or(""), "log": snap["log"].clone(), "id": snap["started_at"].clone()});
    }
    // (done: which build, so one that ended between two readings is noticed)
    if snap["phase"] == "done" {
        return json!({"active": false, "failed": false, "done": true, "id": snap["started_at"].clone()});
    }
    match tessera_core::build_progress::view(snap, now, alive) {
        Some(v) if v.active => json!({"active": true, "failed": false, "fraction": v.fraction.map_or(-1.0, |f| f as f64), "time": v.time, "log": v.log, "id": v.id}),
        _ => Value::Null,
    }
}

/// Any build, as the island's activity shows it (the state `build`; Null:
/// none): how far it is, else how the last one ended
fn any_build(snap: &Value, now: f64, alive: bool) -> Value {
    let glass = snap["label"] == LABEL;
    match tessera_core::build_progress::view(snap, now, alive) {
        Some(v) => json!({"active": v.active, "failed": v.failed, "id": v.id, "title": v.title, "step": v.step, "time": v.time, "fraction": v.fraction.map_or(-1.0, |f| f as f64), "glass": glass}),
        None if snap["phase"] == "done" => {
            let t = snap["title"].as_str().unwrap_or("");
            let title = if glass { "Glass is ready".to_string() } else { format!("Built {t}") };
            json!({"done": true, "id": snap["started_at"], "title": title, "glass": glass})
        }
        None => Value::Null,
    }
}

/// Another build running (the shell's, an update's): one at a time
fn other_of(snap: &Value, now: f64, alive: bool) -> bool {
    snap["label"] != LABEL && tessera_core::build_progress::view(snap, now, alive).is_some_and(|v| v.active)
}

fn now_s() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A bundle install (tools/tessera-bundle.py's mode()): its plugin comes
/// built with the version, so the remedy is Software Update, never a build here
fn bundle_install(root: &std::path::Path, data: &std::path::Path) -> bool {
    match tessera_core::env::var("TESSERA_UPDATE_MODE").as_deref() {
        Some("bundle") => return true,
        Some("git") | Some("dev") => return false,
        _ => {}
    }
    let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(root).starts_with(real(&data.join("versions"))) || root.join("bundle.json").is_file()
}

/// Hyprland's program was replaced since this session started (a system
/// update): it loads no plugin until the next login (tools/build-plugin.sh
/// says the same), so building again wouldn't help
fn needs_login() -> bool {
    let sig = tessera_core::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
    if sig.is_empty() {
        return false;
    }
    let lock = std::fs::read_to_string(runtime_dir().join("hypr").join(sig).join("hyprland.lock")).unwrap_or_default();
    let Some(pid) = lock.lines().next().and_then(|l| l.trim().parse::<u32>().ok()) else { return false };
    std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| replaced(&p.to_string_lossy()))
}

/// The plugin there was put there after this session's Hyprland started (its
/// lock file is from then): with needs_login, it's the next login's
fn newer_than_session() -> bool {
    let sig = tessera_core::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
    let at = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (at(data_dir().join("tessera-glass.so")), at(runtime_dir().join("hypr").join(sig).join("hyprland.lock"))) {
        (Some(so), Some(began)) => so > began,
        _ => false,
    }
}

/// Was the plugin that's there built for another Hyprland than the installed
/// one? (tools/glass-abi.py stale: 0 yes; anything else no, or can't tell)
fn stale() -> bool {
    let abi = source_dir(tessera_core::env::root(), data_dir()).join("tools/glass-abi.py");
    abi.is_file()
        && std::process::Command::new("python3")
            .arg("-I")
            .arg(&abi)
            .arg("stale")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

/// When the files it reads last changed (their folders hold others too)
fn stamps() -> Vec<Option<std::time::SystemTime>> {
    let data = data_dir();
    [tessera_core::build_progress::path(), data.join("tessera-glass.built-for"), data.join("tessera-glass.so")].iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

/// How long the reader sleeps: a build is followed each second; a sandbox's
/// made-up state (a file no watch covers) looked at every 5; packages that
/// changed until they've been quiet; else until something wakes it
fn next_look(building: bool, other: bool, sandbox: bool, check_in: Option<Duration>) -> Option<Duration> {
    let every = if building {
        Some(Duration::from_secs(1))
    } else if other {
        Some(Duration::from_secs(3))
    } else if sandbox {
        Some(Duration::from_secs(5))
    } else {
        None
    };
    match (every, check_in) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// /proc/<pid>/exe of a program whose file is gone
fn replaced(exe: &str) -> bool {
    exe.ends_with(" (deleted)")
}

/// One reading of the files (cheap: a few small files; on the reader's thread)
fn read_files(running: &str, headers: &str, stale: bool) -> Value {
    let snap: Value = std::fs::read_to_string(tessera_core::build_progress::path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let alive = snap["pid"].as_i64().is_some_and(|p| p > 0 && std::path::Path::new(&format!("/proc/{p}")).exists());
    let now = now_s();
    let data = data_dir();
    let built_for = std::fs::read_to_string(data.join("tessera-glass.built-for")).ok().map(|t| xyz(&t)).unwrap_or_default();
    let fake = if sandboxed() { std::fs::read_to_string(runtime_dir().join("tessera-fake-glass")).map(|t| t.trim().to_string()).unwrap_or_default() } else { String::new() };
    let login = needs_login();
    json!({
        "any": any_build(&snap, now, alive),
        "stale": stale,
        "waiting": login && !stale && newer_than_session(),
        "running": running, "headers": headers, "builtFor": built_for,
        "built": plugin_files().iter().any(|p| p.is_file()),
        "build": build_of(&snap, now, alive),
        "other": other_of(&snap, now, alive),
        "fake": fake,
        "bundle": bundle_install(&tessera_core::env::root(), &data),
        "needsLogin": login,
    })
}

/// A sandbox's made-up state (for screenshots of each): (loaded, version, glassBuild)
pub fn fake(kind: &str) -> Option<(bool, i64, Value)> {
    let base = |v: Value| {
        let mut b = json!({"running": "0.57.2", "headers": "0.57.2", "builtFor": "", "built": false, "build": null, "other": false, "starting": false, "skipped": false});
        for (k, x) in v.as_object().into_iter().flatten() {
            b[k] = x.clone();
        }
        b
    };
    Some(match kind {
        "missing" => (false, 0, base(json!({}))),
        "updated" => (false, 0, base(json!({"builtFor": "0.56.2", "built": true}))),
        "unloaded" => (false, 0, base(json!({"builtFor": "0.57.2", "built": true}))),
        "outdated" => (true, 4, base(json!({"builtFor": "0.57.2", "built": true}))),
        "failed" => (false, 0, base(json!({"build": {"failed": true, "error": "main.cpp:412:18: error: 'class CHyprOpenGLImpl' has no member named 'renderTextureWithBlur'"}}))),
        "headers" => (false, 0, base(json!({"running": "0.57.1", "build": {"failed": true, "error": "error: Hyprland's headers (0.57.2) don't match the running Hyprland (0.57.1)"}}))),
        "building" => (false, 0, base(json!({"build": {"active": true, "fraction": 0.4, "time": "0:16 · about 1 min left"}}))),
        "waiting" => (true, 5, base(json!({"builtFor": "0.57.2", "built": true, "needsLogin": true, "waiting": true}))),
        "ok" => (true, 5, base(json!({"builtFor": "0.57.2", "built": true}))),
        _ => return None,
    })
}

impl GlassBuild {
    fn publish(&mut self, h: &mut Host) {
        let mut v = self.read.clone();
        if !v.is_object() {
            v = json!({});
        }
        v["starting"] = json!(self.starting.is_some());
        v["skipped"] = json!(self.skipped);
        h.set_state("glassBuild", v);
    }

    fn start_build(&mut self, h: &mut Host) {
        if self.starting.is_some() || self.read["build"]["active"] == true || self.read["other"] == true {
            return;
        }
        // Never in a sandbox: it would build and load into the real Hyprland's
        // plugin folder (as other actions there, it says it skipped)
        if sandboxed() {
            self.skipped = true;
            run(&["notify-send", "-a", "Tessera sandbox", "Skipped building the glass plugin", "tools/build-plugin.sh --load"]);
            self.publish(h);
            return;
        }
        let dir = source_dir(tessera_core::env::root(), data_dir());
        let script = dir.join("tools/build-plugin.sh");
        // (no build script: say so, rather than wait on progress that never comes)
        if !script.is_file() {
            eprintln!("tessera-ui: glass plugin: no build script at {}", script.display());
            run(&["notify-send", "-a", "Tessera", "Couldn't build the glass plugin", "Tessera's source folder (tools/build-plugin.sh) wasn't found. Reinstall Tessera to get it back."]);
            self.publish(h);
            return;
        }
        eprintln!("tessera-ui: glass plugin: building ({} --load)", script.display());
        self.starting = Some(now_ms());
        self.skipped = false;
        // (setsid: its own session, so it finishes if the shell restarts; the
        // shell's environment, so a console session's build lands where its
        // Hyprland loads it from, and its progress where this reads it)
        std::thread::spawn(move || {
            let _ = std::process::Command::new("setsid")
                .arg("-f")
                .arg("bash")
                .arg(&script)
                .arg("--load")
                .current_dir(&dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
        if let Some(w) = &self.wake {
            let _ = w.send(Wake::Fast);
        }
        self.publish(h);
    }

    /// The plugin is stale: built again in the background, and loaded only if
    /// the running Hyprland takes it (build-plugin.sh asks). Not while an
    /// update runs: that builds it itself, as its last step
    fn rebuild_stale(&mut self, h: &mut Host) {
        if !self.rebuild || h.state("sysupdate")["running"] == true || self.read["build"]["active"] == true || self.read["other"] == true {
            return;
        }
        self.rebuild = false;
        if sandboxed() || self.read["bundle"] == true || self.starting.is_some() {
            return;
        }
        let script = script("glass-refused.sh");
        eprintln!("tessera-ui: glass plugin: Hyprland or one of its libraries was updated; building it again");
        std::thread::spawn(move || {
            let _ = std::process::Command::new("setsid")
                .arg("-f")
                .arg("bash")
                .arg(&script)
                .arg("stale")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
    }

    /// build.log in the text editor (the default app for text), else a pager in a terminal
    fn show_log(&self) {
        let log = self.read["build"]["log"].as_str().filter(|l| !l.is_empty()).map(PathBuf::from).unwrap_or_else(tessera_core::build_progress::log_path);
        let path = log.to_string_lossy().into_owned();
        std::thread::spawn(move || {
            let editor = capture(&["xdg-mime", "query", "default", "text/plain"]).is_some_and(|d| !d.trim().is_empty());
            if editor {
                launch_open(&path);
            } else {
                launch_terminal(&["less", "+G", &path], false);
            }
        });
    }
}

impl Service for GlassBuild {
    fn name(&self) -> &'static str {
        "GlassBuild"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["glassbuild"]
    }
    fn start(&mut self, h: &mut Host) {
        let send = h.sender("GlassBuild");
        let (tx, rx) = mpsc::channel::<Wake>();
        self.wake = Some(tx.clone());
        for dir in [tessera_core::build_progress::dir(), data_dir()] {
            let _ = std::fs::create_dir_all(&dir);
            let tx = tx.clone();
            tessera_core::util::watch_dir(dir, Duration::from_secs(30), move || {
                let _ = tx.send(Wake::Files);
            });
        }
        // (another distribution has no pacman: nothing to watch there; and a
        // sandbox never builds the real one)
        if !sandboxed() && std::path::Path::new(PACMAN).is_dir() {
            let tx = tx.clone();
            tessera_core::util::watch_dir(PACMAN.into(), Duration::from_secs(60), move || {
                let _ = tx.send(Wake::Packages);
            });
        }
        std::thread::Builder::new()
            .name("glass-build".into())
            .spawn(move || {
                let mut running = running_version();
                let mut headers = headers_version();
                let mut last = Value::Null;
                let mut fast = 0u32;
                let mut old = false;
                let mut seen = Vec::new();
                // (when to ask whether the plugin still fits: a while after a
                // login, for an update made while this didn't run)
                let mut check_at = (!sandboxed()).then(|| Instant::now() + AFTER_LOGIN);
                loop {
                    if check_at.is_some_and(|t| Instant::now() >= t) {
                        check_at = None;
                        // (pacman is at work: its lock going wakes this again)
                        if !std::path::Path::new(PACMAN).join("db.lck").exists() {
                            headers = headers_version();
                            old = stale();
                            seen.clear();
                            if old {
                                send(Box::new(Msg::Stale));
                            }
                        }
                    }
                    let now = stamps();
                    let busy = last["build"]["active"] == true || last["other"] == true || fast > 0 || sandboxed();
                    if busy || now != seen {
                        // (another plugin file: does this one fit?)
                        if old && seen.get(2).is_some_and(|t| *t != now[2]) {
                            old = stale();
                        }
                        seen = now;
                        let v = read_files(&running, &headers, old);
                        // (also every second while fast: Build's 20 s 'starting' limit
                        // is checked on each reading, even when nothing changes)
                        if v != last || fast > 0 {
                            // (a build ended: the headers may have changed with it)
                            if last["build"]["active"] == true && v["build"]["active"] != true {
                                headers = headers_version();
                            }
                            last = v.clone();
                            send(Box::new(Msg::Read(v)));
                        }
                    }
                    let wait = next_look(last["build"]["active"] == true || fast > 0, last["other"] == true, sandboxed(), check_at.map(|t| t.saturating_duration_since(Instant::now())));
                    fast = fast.saturating_sub(1);
                    let mut woke = match wait {
                        Some(w) => match rx.recv_timeout(w) {
                            Ok(w) => Some(w),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        },
                        None => match rx.recv() {
                            Ok(w) => Some(w),
                            Err(_) => return,
                        },
                    };
                    if matches!(woke, Some(Wake::Files)) {
                        // (one look for a burst of writes)
                        std::thread::sleep(Duration::from_millis(120));
                    }
                    while let Some(w) = woke {
                        match w {
                            Wake::Files => {}
                            Wake::Packages => check_at = Some(check_at.unwrap_or_else(Instant::now).max(Instant::now() + QUIET)),
                            Wake::Fast => fast = 25,
                        }
                        woke = rx.try_recv().ok();
                    }
                    if running.is_empty() {
                        running = running_version();
                    }
                }
            })
            .ok();
        self.publish(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, _args: &Value) {
        match call {
            "glassbuild.start" => self.start_build(h),
            "glassbuild.log" => self.show_log(),
            _ => {}
        }
    }
    fn settled(&mut self, h: &mut Host) {
        if self.rebuild {
            self.rebuild_stale(h);
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<Msg>() else { return };
        let v = match *m {
            Msg::Read(mut v) => {
                // (its own state: Settings' feed doesn't hear of every step)
                let any = v.as_object_mut().and_then(|o| o.remove("any")).unwrap_or(Value::Null);
                h.set_state("build", any);
                v
            }
            Msg::Stale => {
                self.rebuild = true;
                return self.rebuild_stale(h);
            }
        };
        let active = v["build"]["active"] == true;
        // (Build pressed: until its build shows, or 20 s)
        if let Some(t) = self.starting {
            let id_ms = v["build"]["id"].as_f64().unwrap_or(0.0) * 1000.0;
            if (v["build"].is_object() && id_ms + 2000.0 >= t as f64) || now_ms() - t > 20_000 {
                self.starting = None;
            }
        }
        let ended = (self.was_active && !active) || (v["build"]["done"] == true && v["build"]["id"] != self.read["build"]["id"]);
        if ended {
            // The build ended: is the plugin there now? (asked again shortly
            // after: Hyprland may take a moment with a plugin it just loaded)
            eprintln!("tessera-ui: glass plugin: build {}", if v["build"]["failed"] == true { "failed" } else { "ended" });
            let glass = h.st.shell.glass.clone();
            glass.ping();
            slint::Timer::single_shot(Duration::from_millis(1500), move || glass.ping());
        }
        self.was_active = active;
        self.read = v;
        self.publish(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(xyz("v0.57.2-b"), "0.57.2");
        assert_eq!(xyz("Hyprland 0.57.2 built from branch main"), "0.57.2");
        assert_eq!(xyz("0.57.2\n"), "0.57.2");
        assert_eq!(xyz(""), "");
    }

    #[test]
    fn where_it_builds() {
        let tmp = std::env::temp_dir().join(format!("tessera-glassbuild-{}", std::process::id()));
        let co = tmp.join("checkout");
        std::fs::create_dir_all(co.join("tools")).unwrap();
        std::fs::create_dir_all(co.join("hypr/plugin/tessera-glass")).unwrap();
        let data = tmp.join("data");
        // (no script, no sources: the installed copy)
        assert_eq!(source_dir(co.clone(), data.clone()), data.join("src"));
        std::fs::write(co.join("tools/build-plugin.sh"), "").unwrap();
        assert_eq!(source_dir(co.clone(), data.clone()), data.join("src"));
        std::fs::write(co.join("hypr/plugin/tessera-glass/Makefile"), "").unwrap();
        assert_eq!(source_dir(co.clone(), data.clone()), co);
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn its_build_only() {
        let snap = json!({"phase": "compile", "label": "tessera-glass", "title": "the glass plugin", "kind": "make", "step": "Building the glass plugin",
                          "fraction": 0.4, "elapsed_s": 16.0, "eta_s": 24.0, "started_at": 1000.0, "updated_at": 1016.0, "pid": 1, "log": "/l"});
        let b = build_of(&snap, 1016.0, true);
        assert_eq!((b["active"].clone(), b["fraction"].as_f64().map(|f| (f * 100.0).round())), (json!(true), Some(40.0)));
        assert!(!other_of(&snap, 1016.0, true));
        // (gone: its process ended without a word)
        assert_eq!(build_of(&snap, 1016.0, false), Value::Null);
        // another build: not this one's, but one at a time
        let mut shell = snap.clone();
        shell["label"] = json!("tessera-ui");
        assert_eq!(build_of(&shell, 1016.0, true), Value::Null);
        assert!(other_of(&shell, 1016.0, true));
        // a failure stays (however old) with its reason
        let mut f = snap.clone();
        f["phase"] = json!("failed");
        f["error"] = json!("error: Hyprland's headers (0.57.2) don't match the running Hyprland (0.57.1)");
        let b = build_of(&f, 1_000_000.0, false);
        assert_eq!((b["failed"].clone(), b["error"].as_str().unwrap().starts_with("error: Hyprland's headers")), (json!(true), true));
        // done: which one, nothing more
        f["phase"] = json!("done");
        assert_eq!(build_of(&f, 1016.0, false), json!({"active": false, "failed": false, "done": true, "id": 1000.0}));
        // (an old snapshot without a label, or none)
        assert_eq!(build_of(&Value::Null, 1016.0, false), Value::Null);
    }

    #[test]
    fn any_build_for_the_island() {
        let mut s = json!({"phase": "compile", "label": "tessera-ui", "title": "the shell", "step": "Compiling slint (212 of 431)", "fraction": 0.4, "elapsed_s": 16.0, "started_at": 9.0, "updated_at": 1016.0, "pid": 1});
        let b = any_build(&s, 1016.0, true);
        assert_eq!((b["active"].clone(), b["title"].as_str(), b["glass"].clone()), (json!(true), Some("Building the shell"), json!(false)));
        s["phase"] = json!("done");
        assert_eq!(any_build(&s, 1016.0, false), json!({"done": true, "id": 9.0, "title": "Built the shell", "glass": false}));
        assert_eq!(any_build(&Value::Null, 0.0, false), Value::Null);
    }

    #[test]
    fn nothing_is_looked_at_on_a_clock_at_rest() {
        assert_eq!(next_look(false, false, false, None), None);
        assert_eq!(next_look(true, false, false, None), Some(Duration::from_secs(1)));
        assert_eq!(next_look(false, false, false, Some(QUIET)), Some(QUIET));
        assert_eq!(next_look(false, true, false, Some(QUIET)), Some(Duration::from_secs(3)));
    }

    #[test]
    fn made_up_states() {
        for k in ["missing", "updated", "unloaded", "outdated", "failed", "headers", "building", "waiting", "ok"] {
            assert!(fake(k).is_some(), "{k}");
        }
        assert!(fake("").is_none());
        assert_eq!(fake("outdated").unwrap().1, 4);
    }
}
