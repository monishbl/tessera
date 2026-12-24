//! The shell's shared logic from shell/common/: Paths, Config's reading and
//! writing, UiState, Launch, SettingsMap's aliases, TimeFormat, Daylight,
//! CoolDown's rules, KeptProcess. (The widgets there are Slint's now: PORT-NOTES.md.)

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

// ── Paths.qml ───────────────────────────────────────────────────────────────

/// $XDG_CONFIG_HOME/tessera (Tessera's settings folder)
pub fn config_dir() -> PathBuf {
    tessera_core::theme::config_path().parent().map(Path::to_path_buf).unwrap_or_default()
}

/// $XDG_STATE_HOME/tessera
pub fn state_dir() -> PathBuf {
    tessera_core::util::state_dir()
}

/// $XDG_CACHE_HOME/tessera
pub fn cache_dir() -> PathBuf {
    tessera_core::wallpaper::cache_dir()
}

/// $XDG_DATA_HOME/tessera
pub fn data_dir() -> PathBuf {
    tessera_core::util::xdg("XDG_DATA_HOME", ".local/share").join("tessera")
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// $XDG_RUNTIME_DIR, else /run/user/<uid> (as shell-ipc.sh and the scripts
/// look; never the shared /tmp, where another user could make the folders first)
pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })))
}

/// The shell's folder (shell/), where assets/scripts/ are
pub fn shell_dir() -> PathBuf {
    tessera_core::wallpaper::shell_dir()
}

/// A script of the shell's (assets/scripts/<name>)
pub fn script(name: &str) -> PathBuf {
    shell_dir().join("assets/scripts").join(name)
}

pub fn sandboxed() -> bool {
    tessera_core::env::sandboxed()
}

pub fn now_ms() -> i64 {
    tessera_core::util::now_ms()
}

// ── Config.qml: reading and writing the settings ────────────────────────────

/// `a.b.c` in a JSON value (Null when any part is missing)
pub fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(v, |v, k| &v[k])
}

pub fn cfg_str<'a>(cfg: &'a Value, path: &str, default: &'a str) -> &'a str {
    at(cfg, path).as_str().unwrap_or(default)
}

pub fn cfg_bool(cfg: &Value, path: &str, default: bool) -> bool {
    at(cfg, path).as_bool().unwrap_or(default)
}

pub fn cfg_num(cfg: &Value, path: &str, default: f64) -> f64 {
    at(cfg, path).as_f64().unwrap_or(default)
}

/// Set `a.b.c` in a value, making the objects on the way
pub fn put(v: &mut Value, path: &str, x: Value) {
    let keys: Vec<&str> = path.split('.').collect();
    let mut at = v;
    for k in &keys[..keys.len() - 1] {
        if !at[*k].is_object() {
            at[*k] = json!({});
        }
        at = &mut at[*k];
    }
    at[keys[keys.len() - 1]] = x;
}

/// `Config.options.<path> = value`: read config.json, change that key, write
/// it whole (Config.qml writes the adapter 300 ms after a change; the shell
/// and this process both watch the file, so the change comes back as
/// config_changed). Returns whether it was written.
pub fn set_config(path: &str, x: Value) -> bool {
    // (cfgfile: the file as it is now, under a lock; a broken one kept
    // aside, never written over)
    tessera_core::cfgfile::set_config(path, x)
}

/// Config.qml's welcome / defaultsVersion upgrades that standalone needs when
/// it reads a file written by an older shell (once, at start)
pub fn upgrade_config() {
    let cfg = tessera_core::theme::read_json();
    for (path, x) in upgrades(&cfg) {
        set_config(path, x);
    }
    // 28 Nov (voice2): the wake word's switch became the talk mode, and the
    // spoken filler gave way to the thinking tone (core services::talk)
    for e in tessera_core::services::talk::migrate(&cfg) {
        match e {
            tessera_core::services::talk::Edit::Set(path, x) => {
                set_config(path, x);
            }
            tessera_core::services::talk::Edit::Remove(path) => {
                tessera_core::cfgfile::unset_config(path);
            }
        }
    }
}

/// 24 Dec: the island's layout suggestions became learned setups. Turned off,
/// they also stopped the learning ("which apps you use together"), so that
/// answer is kept: learned setups start off there, on everywhere else. The
/// old setting goes back to its default, so this is asked once.
fn setups_from_suggestions(cfg: &Value) -> Vec<(&'static str, Value)> {
    if cfg["workspaces"]["layoutSuggestions"].as_bool() != Some(false) {
        return vec![];
    }
    vec![("workspaces.learnSetups", json!(false)), ("workspaces.layoutSuggestions", json!(true))]
}

/// What upgrade_config writes for a settings file, in order: (key, value)
/// pairs (none for a file that isn't an object)
pub fn upgrades(cfg: &Value) -> Vec<(&'static str, Value)> {
    let mut out = vec![];
    if !cfg.is_object() {
        return out;
    }
    // Config.qml's onLoaded, on every load: names from before (the old
    // name's, the badge's own "circle"), and the display switch cue from
    // before it had styles (Empty: from dimOthers)
    if [tessera_core::old_names::SETTING_VALUE, "circle"].contains(&cfg_str(cfg, "appearance.menuIcon", "")) {
        out.push(("appearance.menuIcon", json!("tessera")));
    }
    if cfg_str(cfg, "screenshot.editor", "") == tessera_core::old_names::SETTING_VALUE {
        out.push(("screenshot.editor", json!("tessera")));
    }
    if cfg["workspaces"]["switchCue"].as_str() == Some("") {
        out.push(("workspaces.switchCue", json!(if cfg["workspaces"]["dimOthers"].as_bool().unwrap_or(true) { "glow" } else { "off" })));
    }
    out.extend(saver_fold(cfg));
    out.extend(setups_from_suggestions(cfg));
    // 28 Nov: the assistant always opens in the centre (the island only when
    // a conversation is pinned there); the old "Show the assistant" choice
    // (island | centre) is cleared, so nothing reads it again
    if !cfg_str(cfg, "assistant.show", "").is_empty() {
        out.push(("assistant.show", json!("")));
    }
    // 24 Nov: the spaces in Overview and All Windows show the wallpaper
    // behind their windows (they were blank dark tiles). Config.qml's
    // default is off (frozen) and was written into every settings file, so
    // it's turned on once for every install; turned off after, it stays off.
    once(&tessera_core::util::state_dir().join("migrations/overview-wallpapers-on"), || set_config("overview.wallpapers", json!(true)));
    // 24 Dec: Spaces return to their display is on. Off used to mean only
    // "leave it to Hyprland's rules", which sent them home all the same, and
    // Config.qml wrote that off into every settings file; now off keeps them
    // where they are. Once for every install; turned off after, it stays off.
    once(&tessera_core::util::state_dir().join("migrations/spaces-return-on"), || cfg_bool(cfg, "workspaces.spacesReturn", true) || set_config("workspaces.spacesReturn", json!(true)));
    // 28 Nov: one model system (core registry.rs). The assistant's own model
    // (`assistant.model`) or the default local model becomes the one choice
    // `ai.model` (local first everywhere), and the cloud model it held is
    // kept as `ai.cloudModel`, a pick away. Once for every install.
    let moves = tessera_core::services::ai::registry::migrate(cfg);
    once(&tessera_core::util::state_dir().join("migrations/ai-one-model"), || {
        if cfg!(test) {
            return false;
        }
        for (k, v) in &moves {
            set_config(k, v.clone());
        }
        true
    });
    // (a version that isn't a number, "3" or 3.0, reads as what it says)
    let version = match &cfg["defaultsVersion"] {
        Value::Number(n) => n.as_f64().unwrap_or(0.0) as i64,
        Value::String(s) => s.trim().parse::<f64>().map_or(0, |v| v as i64),
        _ => 0,
    };
    if version >= 3 {
        return out;
    }
    if version < 1 {
        out.push(("sidebar.booru", json!(false)));
    }
    if version < 2 && cfg.get("welcome").is_none() {
        out.push(("welcome.done", json!(true)));
    }
    if version < 3 {
        if cfg_str(cfg, "appearance.iconStyle", "default") == "default" {
            out.push(("appearance.iconStyle", json!("look")));
        }
        if cfg_str(cfg, "appearance.cursor", "") == "macos" {
            out.push(("appearance.cursor", json!("bibata")));
        }
    }
    out.push(("defaultsVersion", json!(3)));
    out
}

/// 27 Nov (#920): the older "Low Power when the battery is low"
/// (power.batterySaver, batterySaverAuto, batterySaverLevel) folded into
/// Battery saver. Automatic: Battery saver comes on when low (if it was off,
/// at the old level, to the nearest 5%) and also uses Low Power; then the old
/// setting is off for good (its "Ask" offer was quiet while Battery saver
/// came on by itself anyway). Nothing for a file that says false.
pub fn saver_fold(cfg: &Value) -> Vec<(&'static str, Value)> {
    let pw = &cfg["power"];
    if pw["batterySaver"].as_bool() != Some(true) {
        return vec![];
    }
    let mut out = vec![];
    if pw["batterySaverAuto"].as_bool() == Some(true) {
        if pw["saver"].as_str() == Some("off") {
            let level = pw["batterySaverLevel"].as_f64().filter(|v| v.is_finite()).unwrap_or(20.0).clamp(10.0, 50.0);
            out.push(("power.saver", json!("auto")));
            out.push(("power.saverLevel", json!(((level / 5.0).round() * 5.0) as i64)));
        }
        out.push(("power.saverProfile", json!(true)));
    }
    out.push(("power.batterySaver", json!(false)));
    out
}

/// A change made once per install: `apply` runs while `marker` isn't there,
/// and the marker is written when it worked (false: tried again next start)
fn once(marker: &std::path::Path, apply: impl FnOnce() -> bool) -> bool {
    if marker.exists() || !apply() {
        return false;
    }
    if let Some(d) = marker.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(marker, "done\n");
    true
}

// ── Theme.qml's dark, Daylight.qml, TimeFormat.qml ──────────────────────────

pub fn dark(cfg: &Value) -> bool {
    tessera_core::wallpaper::dark_now(cfg)
}

pub fn material(cfg: &Value) -> bool {
    cfg_str(cfg, "appearance.look", "glass") == "material"
}

/// TimeFormat.hm: "9:41 AM" or "09:41" (Settings → Appearance → 24-hour time)
pub fn hm(cfg: &Value, secs: i64) -> String {
    tessera_core::util::strftime(if tessera_core::locale::clock24(cfg) { "%H:%M" } else { "%-I:%M %p" }, secs)
}

// ── Processes ───────────────────────────────────────────────────────────────

/// A command on a thread, output ignored (Quickshell.execDetached)
pub fn run(cmd: &[&str]) {
    let cmd: Vec<String> = cmd.iter().map(|s| s.to_string()).collect();
    run_owned(cmd);
}

pub fn run_owned(cmd: Vec<String>) {
    if cmd.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let _ = Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    });
}

/// A command run to its end, its stdout (None when it can't run or fails)
pub fn capture(cmd: &[&str]) -> Option<String> {
    let out = Command::new(cmd.first()?).args(&cmd[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A command run to its end on a thread; `done` gets (exit code, stdout)
pub fn run_then(cmd: Vec<String>, done: impl FnOnce(i32, String) + Send + 'static) {
    std::thread::spawn(move || {
        let out = Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output();
        match out {
            Ok(o) => done(o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned()),
            Err(_) => done(127, String::new()),
        }
    });
}

pub fn on_path(bin: &str) -> bool {
    tessera_core::util::on_path(bin)
}

// ── Launch.qml ──────────────────────────────────────────────────────────────

/// The variables the tty session sandboxes, dropped so what Tessera starts gets
/// the user's real folders (Launch.scrub)
fn scrub() -> Vec<String> {
    if tessera_core::env::var("TTY").as_deref() != Some("1") {
        return Vec::new();
    }
    let mut v = vec!["env".to_string()];
    for k in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "TESSERA_SANDBOX", "TESSERA_ROOT", "TESSERA_TTY", "QML_IMPORT_PATH", "QML2_IMPORT_PATH"] {
        v.push("-u".into());
        v.push(k.into());
    }
    v
}

/// A command line in a scope of its own (assets/scripts/app-scope.sh)
pub fn scoped(cmd: &[String], id: &str) -> Vec<String> {
    let mut v = vec![script("app-scope.sh").to_string_lossy().into_owned(), "--id".into(), id.into(), "--".into()];
    v.extend(scrub());
    v.extend(cmd.iter().cloned());
    v
}

/// Launch.run
pub fn launch_run(cmd: &[&str], id: &str) {
    let cmd: Vec<String> = cmd.iter().map(|s| s.to_string()).collect();
    run_owned(scoped(&cmd, id));
}

/// Launch.open: a link, file or folder in its default app
pub fn launch_open(url: &str) {
    launch_run(&["xdg-open", url], "open");
}

/// Launch.openLink: a web link where Settings → Default apps says ("Open
/// links from Tessera in": tessera-web, Tessera's quick-look browser, or
/// your browser; tessera_core::weblink), anything else (mail) in its
/// default app; your browser too when tessera-web is missing or fails to start
pub fn open_link(url: &str) {
    use tessera_core::weblink;
    let u = url.trim().to_string();
    if u.is_empty() {
        return;
    }
    // (the settings file and the PATH looked at off the UI thread)
    std::thread::spawn(move || {
        let cfg = tessera_core::cfgfile::config_value();
        if weblink::route(&u, weblink::links_in_tessera(&cfg), weblink::bin().is_some()) == weblink::Route::Web {
            let back = u.clone();
            weblink::start_or(vec![u], move || launch_open(&back));
        } else {
            launch_open(&u);
        }
    });
}

/// Launch.linkAllowed: only web and mail links from outside
pub fn link_allowed(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:")
}

/// Launch.terminal: a command in the chosen terminal (assets/scripts/open-app.sh)
pub fn launch_terminal(args: &[&str], hold: bool) {
    let mut cmd: Vec<String> = vec!["env".into(), format!("TESSERA_USER_DIR={}", config_dir().display()), "bash".into(), script("open-app.sh").to_string_lossy().into_owned(), "terminal".into()];
    if hold {
        cmd.push("--hold".into());
    }
    cmd.push("--".into());
    cmd.extend(args.iter().map(|s| s.to_string()));
    run_owned(scoped(&cmd, "terminal"));
}

// ── SettingsMap.js: where an older page id goes now ─────────────────────────

/// (page, part) an older settings page id is now; None when it is current
pub fn settings_alias(page: &str) -> Option<(&'static str, &'static str)> {
    Some(match page {
        "dock" => ("menubar", "Dock"),
        "controlcenter" => ("menubar", "Quick Settings"),
        "menubar/island" => ("notifications/island", ""),
        "appearance/windows" => ("windowrules", "Windows, Stages and Overview"),
        "appearance/cooldown" => ("power/cooldown", ""),
        "bluetooth" => ("network", "Bluetooth"),
        "trackpad" => ("mouse", "Trackpad"),
        "trackpad/gestures" => ("mouse/gestures", ""),
        "dictation" => ("shortcuts", "Dictation"),
        "sharing" => ("phone", "Sharing"),
        "google" => ("accounts", "Google"),
        "icloud" => ("accounts", "iCloud"),
        "microsoft" => ("accounts", "Microsoft 365"),
        "sidebar" => ("ai", "Sidebar"),
        "loginitems" => ("about/loginitems", ""),
        "bugreport" => ("about/bugreport", ""),
        _ => return None,
    })
}

// ── UiState.qml: state.json, changed through journals and state-merge.py ────

/// One key of state.json (Null when there is none)
pub fn ui_get(key: &str) -> Value {
    tessera_core::cfgfile::state_get(key)
}

/// `UiState.data.<key> = value`: a journal first (a crash can't lose it), then
/// the merge (assets/scripts/state-merge.py, which two shells can share)
pub fn ui_set(key: &str, value: Value) {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let id = format!("rs{}-{}", std::process::id(), now_ms());
    let dir = state_dir();
    let journal = json!({ key: { "revision": [now_ms(), id, seq], "value": value } });
    let merger = script("state-merge.py").to_string_lossy().into_owned();
    // (the journal is synced to disk: on the files lane, in order, never on the loop)
    tessera_core::cfgfile::FILES.run(move || {
        let _ = std::fs::create_dir_all(dir.join("pending"));
        if tessera_core::util::write_atomic(&dir.join("pending").join(format!("{id}-{seq}.json")), journal.to_string().as_bytes()).is_err() {
            return;
        }
        // (the merge, here too: one after another, no thread of its own)
        let _ = Command::new("python3").arg("-I").arg(&merger).arg(&dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    });
}

/// UiState.widget(id): an overlay widget's state, with the defaults
pub fn overlay_widget(id: &str) -> Value {
    let mut w = json!({ "open": false, "pinned": false, "clickthrough": false, "x": 100, "y": 100, "w": 320, "h": 240 });
    let defaults = overlay_defaults();
    if let Some(d) = defaults.get(id) {
        w = d.clone();
    }
    if let Value::Object(saved) = &ui_get("overlay")[id] {
        for (k, v) in saved {
            w[k] = v.clone();
        }
    }
    w
}

/// UiState's overlay defaults (id -> { open, pinned, clickthrough, x, y, w, h })
pub fn overlay_defaults() -> Value {
    json!({
        "notes": { "open": false, "pinned": false, "clickthrough": false, "x": 80, "y": 120, "w": 340, "h": 300 },
        "resources": { "open": true, "pinned": false, "clickthrough": false, "x": 440, "y": 120, "w": 320, "h": 260 },
        "recorder": { "open": false, "pinned": false, "clickthrough": false, "x": 780, "y": 120, "w": 300, "h": 170 },
        "mixer": { "open": false, "pinned": false, "clickthrough": false, "x": 1100, "y": 120, "w": 340, "h": 300 },
        "image": { "open": false, "pinned": false, "clickthrough": false, "x": 80, "y": 460, "w": 360, "h": 280 },
        "crosshair": { "open": false, "pinned": false, "clickthrough": false, "x": 460, "y": 420, "w": 300, "h": 230 },
        "fps": { "open": false, "pinned": false, "clickthrough": false, "x": 780, "y": 330, "w": 300, "h": 170 }
    })
}

/// UiState.data.overlay as the QML builds it: the defaults, each widget's saved fields on top
pub fn overlay_all() -> Value {
    let mut all = overlay_defaults();
    if let Value::Object(saved) = ui_get("overlay") {
        for (id, w) in saved {
            if let Value::Object(w) = w {
                for (k, v) in w {
                    all[id.as_str()][k] = v;
                }
            }
        }
    }
    all
}

pub fn crosshair_state() -> Value {
    let mut c = json!({ "enabled": false, "color": "#30D158", "size": 12, "thickness": 2, "gap": 4, "dot": true });
    if let Value::Object(saved) = ui_get("crosshair") {
        for (k, v) in saved {
            c[k] = v;
        }
    }
    c
}

// ── CoolDown.qml's rules ────────────────────────────────────────────────────

/// Cool-down's state: what the glass, motion and live wallpaper read
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Cool {
    /// set by the island's temperature watch
    pub hot: bool,
    pub accepted: bool,
    pub declined: bool,
    /// the Control Center control
    pub manual: bool,
    /// turned off by hand while hot or on battery
    pub snoozed: bool,
    pub on_battery: bool,
}

impl Cool {
    pub fn hot_on(&self, cfg: &Value) -> bool {
        cfg_bool(cfg, "cooling.whenHot", true) && self.hot && (cfg_str(cfg, "cooling.hotAction", "auto") != "ask" || self.accepted)
    }
    pub fn automatic(&self, cfg: &Value) -> bool {
        self.hot_on(cfg) || (cfg_bool(cfg, "cooling.onBattery", false) && self.on_battery)
    }
    pub fn active(&self, cfg: &Value) -> bool {
        self.manual || (self.automatic(cfg) && !self.snoozed)
    }
    /// The heat or the battery that turned it on is over: turned off by hand
    /// was for that spell, not for good (only the charger ended it, 24 Dec)
    pub fn spell_over(&mut self, cfg: &Value) {
        if !self.automatic(cfg) {
            self.snoozed = false;
        }
    }
    /// CoolDown.toggle
    pub fn toggle(&mut self, cfg: &Value) {
        if self.active(cfg) {
            self.manual = false;
            if self.automatic(cfg) {
                self.snoozed = true;
            }
        } else {
            self.snoozed = false;
            self.manual = true;
        }
    }
    /// keep | frosted | solid
    pub fn glass(&self, cfg: &Value) -> String {
        if self.active(cfg) {
            let g = cfg_str(cfg, "cooling.glass", "frosted");
            if ["keep", "frosted", "solid"].contains(&g) {
                return g.to_string();
            }
        }
        "keep".into()
    }
    pub fn motion_scale(&self, cfg: &Value) -> f64 {
        if self.active(cfg) && cfg_bool(cfg, "cooling.shortAnimations", true) {
            0.6
        } else {
            1.0
        }
    }
}

// ── KeptProcess.qml ─────────────────────────────────────────────────────────

/// A long-lived process kept running: started again after it ends (or fails to
/// start), waiting longer each time it ends quickly (10 s, 20 s… up to 5 min;
/// back to 10 s after a run of a minute or more). Its stdout lines go to `on_line`
/// (on its thread); `write` feeds its stdin.
pub struct Kept {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stdin: std::sync::mpsc::Sender<String>,
    /// how many times it ended within a minute of starting, in a row
    pub quick_ends: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

/// The wait before the next start after `quick_ends` quick ends (10 s, 20 s… 5 min)
pub fn kept_wait(quick_ends: u32) -> std::time::Duration {
    std::time::Duration::from_millis((10_000u64 << quick_ends.min(10)).min(300_000))
}

impl Kept {
    pub fn start(cmd: Vec<String>, on_line: impl Fn(String) + Send + 'static, on_exit: impl Fn(bool) + Send + 'static) -> Kept {
        use std::io::{BufRead, Write};
        use std::sync::atomic::Ordering;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let quick = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        // (in a Mutex: each run's writer thread borrows it, and a Receiver alone isn't Sync)
        let rx = std::sync::Mutex::new(rx);
        let (stop2, quick2) = (stop.clone(), quick.clone());
        // (an empty line, which write() never sends, tells a run's relay that its child ended)
        let ended = tx.clone();
        std::thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                let began = std::time::Instant::now();
                let child = Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
                let started = child.is_ok();
                if let Ok(mut child) = child {
                    let mut stdin = child.stdin.take();
                    let stdout = child.stdout.take();
                    // (what is written to us goes on to its stdin; the relay sleeps
                    // until a line comes or the child's output ends, no polling)
                    std::thread::scope(|sc| {
                        sc.spawn(|| loop {
                            let got = rx.lock().map(|r| r.recv());
                            let Ok(Ok(l)) = got else { break };
                            if l.is_empty() {
                                break;
                            }
                            if let Some(i) = stdin.as_mut() {
                                let _ = i.write_all(l.as_bytes());
                                let _ = i.flush();
                            }
                        });
                        if let Some(o) = stdout {
                            for l in std::io::BufReader::new(o).lines().map_while(Result::ok) {
                                on_line(l);
                            }
                        }
                        let _ = ended.send(String::new());
                    });
                    let _ = child.wait();
                }
                if stop2.load(Ordering::SeqCst) {
                    break;
                }
                on_exit(started);
                if began.elapsed() >= std::time::Duration::from_secs(60) {
                    quick2.store(0, Ordering::SeqCst);
                }
                let wait = kept_wait(quick2.fetch_add(1, Ordering::SeqCst));
                let until = std::time::Instant::now() + wait;
                while std::time::Instant::now() < until && !stop2.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
        });
        Kept { stop, stdin: tx, quick_ends: quick }
    }
    pub fn write(&self, line: &str) {
        let _ = self.stdin.send(format!("{line}\n"));
    }
    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

// ── The wallpaper's tone (Wallpaper.qml's ColorQuantizer + pickAccent) ──────

/// The picture's most colourful shade as "#rrggbb": the picture shrunk to 64 px,
/// its colours binned (4 levels a channel), the busiest eight scored by
/// saturation × (0.4 + value), the best kept. None when it can't be read.
pub fn wallpaper_tone(path: &str) -> Option<String> {
    let img = image::open(path).ok()?.thumbnail(64, 64).to_rgb8();
    let mut bins: std::collections::HashMap<(u8, u8, u8), (u64, [u64; 3])> = std::collections::HashMap::new();
    for p in img.pixels() {
        let e = bins.entry((p[0] >> 6, p[1] >> 6, p[2] >> 6)).or_insert((0, [0; 3]));
        e.0 += 1;
        for i in 0..3 {
            e.1[i] += p[i] as u64;
        }
    }
    let mut top: Vec<(u64, [f64; 3])> = bins.into_values().map(|(n, s)| (n, [s[0] as f64 / n as f64, s[1] as f64 / n as f64, s[2] as f64 / n as f64])).collect();
    top.sort_by(|a, b| b.0.cmp(&a.0));
    top.truncate(8);
    let mut best = ([128.0, 128.0, 128.0], -1.0f64);
    for (_, c) in top {
        let (mx, mn) = (c.iter().cloned().fold(0.0, f64::max), c.iter().cloned().fold(255.0, f64::min));
        let (value, sat) = (mx / 255.0, if mx == 0.0 { 0.0 } else { (mx - mn) / mx });
        let score = sat * (0.4 + value);
        if score > best.1 {
            best = (c, score);
        }
    }
    let c = best.0;
    Some(format!("#{:02x}{:02x}{:02x}", c[0].round() as u8, c[1].round() as u8, c[2].round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_in_a_value() {
        let mut v = json!({});
        put(&mut v, "a.b.c", json!(3));
        assert_eq!(at(&v, "a.b.c"), &json!(3));
        assert_eq!(at(&v, "a.x.c"), &Value::Null);
        assert_eq!(cfg_str(&v, "a.b.c", "d"), "d");
        assert!(cfg_bool(&v, "nothing", true));
    }

    #[test]
    fn a_change_made_once_per_install() {
        let dir = std::env::temp_dir().join(format!("tessera-once-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let marker = dir.join("migrations/overview-wallpapers-on");
        // (not written: tried again)
        assert!(!once(&marker, || false));
        assert!(!marker.exists());
        let mut runs = 0;
        assert!(once(&marker, || {
            runs += 1;
            true
        }));
        assert!(marker.exists());
        // (done: never again, so turning it off after stays off)
        assert!(!once(&marker, || {
            runs += 1;
            true
        }));
        assert_eq!(runs, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_settings_pages_go_to_new_ones() {
        assert_eq!(settings_alias("dock"), Some(("menubar", "Dock")));
        assert_eq!(settings_alias("appearance"), None);
    }

    #[test]
    fn only_web_and_mail_links_open() {
        assert!(link_allowed(" https://example.org"));
        assert!(link_allowed("MAILTO:a@b.c"));
        assert!(!link_allowed("file:///etc/passwd"));
        assert!(!link_allowed("smb://x"));
    }

    #[test]
    fn cool_down_toggles_like_the_control() {
        let cfg = json!({"cooling": {"whenHot": true, "hotAction": "auto", "glass": "frosted", "shortAnimations": true}});
        let mut c = Cool::default();
        assert_eq!(c.glass(&cfg), "keep");
        c.toggle(&cfg);
        assert!(c.active(&cfg));
        assert_eq!(c.glass(&cfg), "frosted");
        assert_eq!(c.motion_scale(&cfg), 0.6);
        c.hot = true;
        c.toggle(&cfg); // off by hand while hot: stays off until it cools
        assert!(!c.active(&cfg) && c.snoozed);
        // ask mode: hot alone does nothing until accepted
        let ask = json!({"cooling": {"whenHot": true, "hotAction": "ask"}});
        let mut d = Cool { hot: true, ..Default::default() };
        assert!(!d.active(&ask));
        d.accepted = true;
        assert!(d.active(&ask));
    }

    #[test]
    fn kept_waits_grow_then_stop_at_five_minutes() {
        assert_eq!(kept_wait(0).as_secs(), 10);
        assert_eq!(kept_wait(1).as_secs(), 20);
        assert_eq!(kept_wait(2).as_secs(), 40);
        assert_eq!(kept_wait(9).as_secs(), 300);
    }

    #[test]
    fn overlay_defaults_are_complete() {
        let d = overlay_defaults();
        for id in ["notes", "resources", "recorder", "mixer", "image", "crosshair", "fps"] {
            assert!(d[id]["w"].is_number(), "{id}");
        }
    }

    fn keys(u: &[(&'static str, Value)]) -> Vec<&'static str> {
        u.iter().map(|(k, _)| *k).collect()
    }

    fn value<'a>(u: &'a [(&'static str, Value)], key: &str) -> Option<&'a Value> {
        u.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    #[test]
    fn upgrades_a_file_from_before_any_version() {
        // v0, no welcome, no icon style: booru off, welcomed, icons "look"
        let u = upgrades(&json!({"appearance": {"cursor": "macos"}}));
        assert_eq!(keys(&u), vec!["sidebar.booru", "welcome.done", "appearance.iconStyle", "appearance.cursor", "defaultsVersion"]);
        assert_eq!(value(&u, "sidebar.booru"), Some(&json!(false)));
        assert_eq!(value(&u, "welcome.done"), Some(&json!(true)));
        assert_eq!(value(&u, "appearance.iconStyle"), Some(&json!("look")));
        assert_eq!(value(&u, "appearance.cursor"), Some(&json!("bibata")));
        assert_eq!(value(&u, "defaultsVersion"), Some(&json!(3)));
    }

    #[test]
    fn the_older_battery_saver_folds_into_battery_saver() {
        // (#920) Automatic, Battery saver off: on when low at the old level, with Low Power
        let u = saver_fold(&json!({"power": {"batterySaver": true, "batterySaverAuto": true, "batterySaverLevel": 23, "saver": "off"}}));
        assert_eq!(u, vec![("power.saver", json!("auto")), ("power.saverLevel", json!(25)), ("power.saverProfile", json!(true)), ("power.batterySaver", json!(false))]);
        // Automatic, Battery saver already on when low: its level stays
        let u = saver_fold(&json!({"power": {"batterySaver": true, "batterySaverAuto": true, "saver": "auto", "saverLevel": 30}}));
        assert_eq!(u, vec![("power.saverProfile", json!(true)), ("power.batterySaver", json!(false))]);
        // Ask: only the old setting off
        assert_eq!(saver_fold(&json!({"power": {"batterySaver": true}})), vec![("power.batterySaver", json!(false))]);
        // done, or never there: nothing (once only)
        assert!(saver_fold(&json!({"power": {"batterySaver": false, "batterySaverAuto": true}})).is_empty());
        assert!(saver_fold(&json!({})).is_empty());
    }

    #[test]
    fn suggestions_turned_off_keep_the_learning_off() {
        let off = json!({"defaultsVersion": 3, "workspaces": {"layoutSuggestions": false}});
        assert_eq!(upgrades(&off), vec![("workspaces.learnSetups", json!(false)), ("workspaces.layoutSuggestions", json!(true))]);
        // on, or never set: learned setups are on by default; nothing written
        assert!(upgrades(&json!({"defaultsVersion": 3, "workspaces": {"layoutSuggestions": true}})).is_empty());
        assert!(upgrades(&json!({"defaultsVersion": 3, "workspaces": {}})).is_empty());
        // turned on by hand later: it stays on
        assert!(upgrades(&json!({"defaultsVersion": 3, "workspaces": {"layoutSuggestions": true, "learnSetups": true}})).is_empty());
    }

    #[test]
    fn upgrades_v1_and_v2_files() {
        // v1 with a welcome already: no booru change, the welcome kept
        let u = upgrades(&json!({"defaultsVersion": 1, "welcome": {"done": false}, "appearance": {"iconStyle": "clear"}}));
        assert_eq!(keys(&u), vec!["defaultsVersion"]);
        // v1 without one: welcomed (written by a shell from before it)
        let u = upgrades(&json!({"defaultsVersion": 1, "appearance": {"iconStyle": "default"}}));
        assert_eq!(keys(&u), vec!["welcome.done", "appearance.iconStyle", "defaultsVersion"]);
        // v2: only the icon style and pointer step
        let u = upgrades(&json!({"defaultsVersion": 2, "appearance": {"iconStyle": "default", "cursor": "bibata"}}));
        assert_eq!(keys(&u), vec!["appearance.iconStyle", "defaultsVersion"]);
    }

    #[test]
    fn a_v3_file_keeps_its_choices() {
        // (a "default" icon style picked at v3 stays: the upgrade is once)
        let cfg = json!({"defaultsVersion": 3, "appearance": {"iconStyle": "default", "cursor": "macos"}});
        assert!(upgrades(&cfg).is_empty());
        // the version as a string or a float reads as what it says
        assert!(upgrades(&json!({"defaultsVersion": "3", "appearance": {"iconStyle": "default"}})).is_empty());
        assert!(upgrades(&json!({"defaultsVersion": 3.0})).is_empty());
        assert_eq!(keys(&upgrades(&json!({"defaultsVersion": " 2 ", "welcome": {}}))), vec!["appearance.iconStyle", "defaultsVersion"]);
        // nothing for a file that isn't an object
        assert!(upgrades(&json!([])).is_empty());
        assert!(upgrades(&Value::Null).is_empty());
    }

    #[test]
    fn the_assistants_place_choice_is_cleared() {
        // (island or centre, whichever it was: always the centre now)
        for v in ["island", "centre", "center"] {
            let u = upgrades(&json!({"defaultsVersion": 3, "assistant": {"show": v}}));
            assert_eq!(value(&u, "assistant.show"), Some(&json!("")), "{v}");
        }
        // (cleared already, or never set: nothing to write)
        assert!(value(&upgrades(&json!({"defaultsVersion": 3, "assistant": {"show": ""}})), "assistant.show").is_none());
        assert!(value(&upgrades(&json!({"defaultsVersion": 3})), "assistant.show").is_none());
    }

    #[test]
    fn old_names_and_the_switch_cue_on_every_load() {
        let old = tessera_core::old_names::SETTING_VALUE;
        let cfg = json!({"defaultsVersion": 3, "appearance": {"menuIcon": old}, "screenshot": {"editor": old},
                         "workspaces": {"switchCue": "", "dimOthers": true}});
        let u = upgrades(&cfg);
        assert_eq!(keys(&u), vec!["appearance.menuIcon", "screenshot.editor", "workspaces.switchCue"]);
        assert_eq!(value(&u, "appearance.menuIcon"), Some(&json!("tessera")));
        assert_eq!(value(&u, "screenshot.editor"), Some(&json!("tessera")));
        assert_eq!(value(&u, "workspaces.switchCue"), Some(&json!("glow")));
        // the badge's own "circle" is Tessera's too; no dimOthers: glow, as Config.qml and mode_of() read it
        let u = upgrades(&json!({"defaultsVersion": 3, "appearance": {"menuIcon": "circle"}, "workspaces": {"switchCue": ""}}));
        assert_eq!(value(&u, "appearance.menuIcon"), Some(&json!("tessera")));
        assert_eq!(value(&u, "workspaces.switchCue"), Some(&json!("glow")));
        let u = upgrades(&json!({"defaultsVersion": 3, "workspaces": {"switchCue": "", "dimOthers": false}}));
        assert_eq!(value(&u, "workspaces.switchCue"), Some(&json!("off")));
        // a cue already chosen and another menu icon stay
        assert!(upgrades(&json!({"defaultsVersion": 3, "appearance": {"menuIcon": "tessera"}, "workspaces": {"switchCue": "glow"}})).is_empty());
    }
}
