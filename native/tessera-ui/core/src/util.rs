//! Small helpers every surface may want: local time, desktop entries, the
//! shell's folders, files written whole, the repo's assets.

use std::path::PathBuf;

/// Milliseconds since the epoch (JavaScript's Date.now())
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// An XDG base folder: `$var` when it's set to an absolute path (the spec:
/// an empty or relative value is ignored), else `~/<home_rel>`
/// (xdg("XDG_STATE_HOME", ".local/state"))
pub fn xdg(var: &str, home_rel: &str) -> PathBuf {
    xdg_from(std::env::var_os(var), std::env::var_os("HOME"), home_rel)
}

fn xdg_from(val: Option<std::ffi::OsString>, home: Option<std::ffi::OsString>, home_rel: &str) -> PathBuf {
    val.map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| PathBuf::from(home.unwrap_or_default()).join(home_rel))
}

/// One of your folders (DESKTOP, DOWNLOAD, DOCUMENTS, PICTURES, VIDEOS,
/// MUSIC…): $XDG_<KIND>_DIR, else its line in $XDG_CONFIG_HOME/user-dirs.dirs
/// (what xdg-user-dirs wrote, in your language: ~/Téléchargements,
/// ~/Bilder…), else ~/<fallback>
pub fn user_dir(kind: &str, fallback: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    if let Some(v) = std::env::var(format!("XDG_{kind}_DIR")).ok().filter(|v| v.starts_with('/')) {
        return PathBuf::from(v);
    }
    let dirs = std::fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config").join("user-dirs.dirs")).unwrap_or_default();
    user_dir_in(&dirs, kind, &home).unwrap_or_else(|| PathBuf::from(&home).join(fallback))
}

/// `XDG_<KIND>_DIR="$HOME/…"` of a user-dirs.dirs text (None when it's
/// missing, or set to $HOME itself: "no such folder" to xdg-user-dirs)
pub fn user_dir_in(text: &str, kind: &str, home: &str) -> Option<PathBuf> {
    let key = format!("XDG_{kind}_DIR=");
    let line = text.lines().map(str::trim).filter(|l| !l.starts_with('#')).find_map(|l| l.strip_prefix(&key))?;
    let v = line.trim().trim_matches('"');
    let path = if let Some(rest) = v.strip_prefix("$HOME") {
        format!("{home}{rest}")
    } else if v.starts_with('/') {
        v.to_string()
    } else {
        return None;
    };
    let path = path.trim_end_matches('/').to_string();
    (!path.is_empty() && path != home.trim_end_matches('/')).then(|| PathBuf::from(path))
}

/// Which package manager this system has (/etc/os-release ID and ID_LIKE):
/// "arch", "debian", "fedora", "suse", or "" when it's none of those
pub fn distro_family() -> &'static str {
    static F: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let t = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
        family_of(&t)
    })
}

pub fn family_of(os_release: &str) -> &'static str {
    let field = |k: &str| {
        os_release.lines().find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix('='))).map(|v| v.trim().trim_matches('"').to_lowercase()).unwrap_or_default()
    };
    let ids = format!("{} {}", field("ID"), field("ID_LIKE"));
    let has = |n: &str| ids.split_whitespace().any(|w| w == n);
    if has("arch") || has("archlinux") {
        "arch"
    } else if has("debian") || has("ubuntu") {
        "debian"
    } else if has("fedora") || has("rhel") || has("centos") {
        "fedora"
    } else if has("suse") || has("opensuse") {
        "suse"
    } else {
        ""
    }
}

/// The command that installs a package here: `arch` names it on Arch
/// (pacman), `debian` on Debian and Ubuntu (apt), `fedora` on Fedora (dnf)
/// and openSUSE (zypper). An empty name: Arch's. Elsewhere "install <arch>"
pub fn install_hint(arch: &str, debian: &str, fedora: &str) -> String {
    install_hint_for(distro_family(), arch, debian, fedora)
}

pub fn install_hint_for(family: &str, arch: &str, debian: &str, fedora: &str) -> String {
    let pick = |n: &str| if n.is_empty() { arch.to_string() } else { n.to_string() };
    match family {
        "arch" => format!("sudo pacman -S {arch}"),
        "debian" => format!("sudo apt install {}", pick(debian)),
        "fedora" => format!("sudo dnf install {}", pick(fedora)),
        "suse" => format!("sudo zypper install {}", pick(fedora)),
        _ => format!("install {arch}"),
    }
}

/// Make a command's output the same in every language, for reading it:
/// untranslated words, "." decimals, still UTF-8 (file and Wi-Fi names).
/// Not for what the user sees run (apps, terminals)
pub fn plain_locale(c: &mut std::process::Command) -> &mut std::process::Command {
    c.env("LC_ALL", "C.UTF-8").env_remove("LANGUAGE")
}

/// A notification from the shell itself: notify-send when it's installed,
/// else straight to the notification server over D-Bus (notify-send is
/// libnotify-bin on Debian, not always there). On a thread
pub fn notify(app: &str, icon: &str, urgency: &str, title: &str, body: &str) {
    notify_live(app, icon, urgency, &Live::default(), title, body);
}

/// What makes one of the shell's notifications a live entry (services/
/// notify/live.rs): its event id (the same id again changes the one entry,
/// quietly unless it's more urgent), how urgent it is (0–3), and whether it's
/// over ("done": it stays as this last state; "remove": it goes)
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub key: String,
    pub severity: Option<u8>,
    pub resolved: String,
}

impl Live {
    pub fn key(key: &str, severity: u8) -> Self {
        Self { key: key.to_string(), severity: Some(severity), resolved: String::new() }
    }
    pub fn resolved(key: &str, how: &str) -> Self {
        Self { key: key.to_string(), severity: None, resolved: how.to_string() }
    }
}

/// notify, as one live entry (`live`: its event id, severity, resolution)
pub fn notify_live(app: &str, icon: &str, urgency: &str, live: &Live, title: &str, body: &str) {
    let (app, icon, urgency, title, body, live) = (app.to_string(), icon.to_string(), urgency.to_string(), title.to_string(), body.to_string(), live.clone());
    std::thread::spawn(move || {
        if on_path("notify-send") {
            let mut c = std::process::Command::new("notify-send");
            c.args(["-a", &app]);
            if !icon.is_empty() {
                c.args(["-i", &icon]);
            }
            if !urgency.is_empty() {
                c.args(["-u", &urgency]);
            }
            if !live.key.is_empty() {
                c.args(["-h", &format!("string:x-tessera-key:{}", live.key)]);
            }
            if let Some(v) = live.severity {
                c.args(["-h", &format!("int:x-tessera-severity:{v}")]);
            }
            if !live.resolved.is_empty() {
                c.args(["-h", &format!("string:x-tessera-resolved:{}", live.resolved)]);
            }
            let _ = c.arg("--").arg(&title).arg(&body).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
            return;
        }
        let Ok(conn) = zbus::blocking::Connection::session() else { return };
        let level: u8 = match urgency.as_str() {
            "low" => 0,
            "critical" => 2,
            _ => 1,
        };
        let mut hints: std::collections::HashMap<&str, zbus::zvariant::Value> = std::collections::HashMap::new();
        hints.insert("urgency", zbus::zvariant::Value::U8(level));
        if !live.key.is_empty() {
            hints.insert("x-tessera-key", zbus::zvariant::Value::from(live.key.as_str()));
        }
        if let Some(v) = live.severity {
            hints.insert("x-tessera-severity", zbus::zvariant::Value::I32(v as i32));
        }
        if !live.resolved.is_empty() {
            hints.insert("x-tessera-resolved", zbus::zvariant::Value::from(live.resolved.as_str()));
        }
        let _ = conn.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(app.as_str(), 0u32, icon.as_str(), title.as_str(), body.as_str(), Vec::<&str>::new(), hints, -1i32),
        );
    });
}

/// $XDG_STATE_HOME/tessera, as shell/common/Paths.qml's `state`
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("tessera")
}

/// Write a file whole (a temporary file renamed over it), so a reader never
/// sees half of it
/// (written to the file a link points at, so a dotfiles link stays a link;
/// the file's permissions kept; on disk before the rename, so a crash or a
/// power cut leaves the old file or the new, never an empty one; a
/// temporary name of its own per write, so two threads never share one)
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = link_target(path);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.tmp-{}-{n}", std::process::id()));
    let done = (|| {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // (made private, and given its mode before any byte is in it: the
        // old file's, else what a new file gets under the umask; a 0600
        // file's content is never readable under the temporary name)
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        let mode = std::fs::metadata(&path).map(|m| m.permissions().mode() & 0o7777).unwrap_or_else(|_| 0o644 & !umask());
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        // (the new name on disk too, after a power cut)
        if let Some(d) = path.parent() {
            if let Ok(dir) = std::fs::File::open(d) {
                let _ = dir.sync_all();
            }
        }
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// This process's umask (from /proc: reading it with umask() would change it
/// for every thread meanwhile); 022 when it can't be read
fn umask() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("Umask:").and_then(|v| u32::from_str_radix(v.trim(), 8).ok())))
        .unwrap_or(0o022)
}

/// The file a path names: the one a symbolic link points at (followed to
/// the end), else the path itself
pub fn link_target(path: &std::path::Path) -> PathBuf {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        if let Ok(t) = std::fs::canonicalize(path) {
            return t;
        }
    }
    path.to_path_buf()
}

/// A file of the repo's (shell/assets/…): from the checkout the shell runs
/// from (crate::env::root), else the source tree (17 Nov: the source tree
/// came first, and it's the build machine's path in a ready-made binary)
pub fn asset(rel: &str) -> Option<PathBuf> {
    std::iter::once(crate::env::root())
        .chain(crate::env::built_root())
        .map(|r| r.join(rel))
        .find(|p| p.exists())
}

/// Run a program with `input` on its stdin, in the background (a thread
/// waits for it). Text that shouldn't be on a command line (any program can
/// read those) goes this way
pub fn pipe_to(cmd: &[&str], input: Vec<u8>) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Some((prog, args)) = cmd.split_first() else { return };
    let child = Command::new(prog).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else {
        eprintln!("tessera-ui: can't run {prog}");
        return;
    };
    std::thread::spawn(move || {
        if let Some(mut i) = child.stdin.take() {
            let _ = i.write_all(&input);
        }
        let _ = child.wait();
    });
}

/// `pipe_to`, but here, until the program ends: true when it took all of
/// `input` and exited 0 (wl-copy: the clipboard holds it then, so a paste
/// after this gets it, not what was there before). On a thread
pub fn pipe_to_wait(cmd: &[&str], input: &[u8]) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Some((prog, args)) = cmd.split_first() else { return false };
    let Ok(mut child) = Command::new(prog).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
        eprintln!("tessera-ui: can't run {prog}");
        return false;
    };
    let wrote = child.stdin.take().is_some_and(|mut i| i.write_all(input).is_ok());
    child.wait().is_ok_and(|s| s.success()) && wrote
}

/// Terminals, by window class (lower case): their paste is Ctrl+Shift+V
/// (Ctrl+V types a literal ^V there). One list for every paste (clipboard
/// history, emoji, dictation): three copies of it had drifted apart, so
/// Konsole (org.kde.konsole) got Ctrl+V from the clipboard history
pub const TERMINALS: &[&str] = &["kitty", "foot", "footclient", "alacritty", "org.wezfurlong.wezterm", "com.mitchellh.ghostty", "ghostty", "org.kde.konsole", "konsole", "org.gnome.terminal", "gnome-terminal-server", "org.gnome.console", "org.gnome.ptyxis", "xterm", "urxvt", "st", "tilix", "blackbox", "xfce4-terminal"];

/// The modifiers that paste in a window of this class ("CTRL" or "CTRL SHIFT")
pub fn paste_mods(class: &str) -> &'static str {
    let c = class.to_ascii_lowercase();
    if TERMINALS.iter().any(|t| c == *t) { "CTRL SHIFT" } else { "CTRL" }
}

/// Paste into the focused window: Hyprland sends Ctrl+V (terminals
/// Ctrl+Shift+V) with the real keyboard's keymap (wtype's own keymap gave
/// Electron apps boxes and Firefox ones stray shortcuts). True when Hyprland
/// said "ok". Blocking: on a thread
pub fn paste_shortcut(class: &str) -> bool {
    let r = crate::services::hypr::request(&format!("dispatch hl.dsp.send_shortcut({{ mods = \"{}\", key = \"V\" }})", paste_mods(class)));
    match r {
        Ok(s) if s.trim() == "ok" => true,
        Ok(s) => {
            eprintln!("tessera-ui: paste: Hyprland said {}", s.trim());
            false
        }
        Err(e) => {
            eprintln!("tessera-ui: paste: {e}");
            false
        }
    }
}

/// The focused window's class, lower case ("" none). Blocking: on a thread
pub fn active_class() -> String {
    crate::services::hypr::request("j/activewindow")
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["class"].as_str().map(str::to_lowercase))
        .unwrap_or_default()
}

/// strftime for a time (seconds since the epoch) in the local time zone
pub fn strftime(fmt: &str, secs: i64) -> String {
    let fmt = std::ffi::CString::new(fmt).unwrap_or_default();
    let mut buf = [0u8; 128];
    unsafe {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let n = libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), fmt.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// The local calendar day of a time, as a day number (consecutive days
/// differ by one, whatever the clocks did in between)
pub fn local_day(secs: i64) -> i64 {
    let (y, m, d) = unsafe {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (tm.tm_year as i64 + 1900, tm.tm_mon as i64 + 1, tm.tm_mday as i64)
    };
    // (days from civil, proleptic Gregorian)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy
}

/// Noon on a local date, in ms
#[cfg(test)]
pub fn local_noon_ms(y: i32, m: i32, d: i32) -> i64 {
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = y - 1900;
        tm.tm_mon = m - 1;
        tm.tm_mday = d;
        tm.tm_hour = 12;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm) as i64 * 1000
    }
}

/// strftime in the local time zone
pub fn now(fmt: &str) -> String {
    let fmt = std::ffi::CString::new(fmt).unwrap();
    let mut buf = [0u8; 128];
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let n = libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), fmt.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// An app's name from its desktop entry (by file name or StartupWMClass)
pub fn desktop_name(class: &str) -> Option<String> {
    desktop_field(class, "Name")
}

/// A key of an app's desktop entry's [Desktop Entry] group ("Name", "Icon")
pub fn desktop_field(class: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(desktop_entry(class)?).ok()?;
    entry_field(&text, key)
}

/// `key=` in a desktop entry's [Desktop Entry] group
pub fn entry_field(text: &str, key: &str) -> Option<String> {
    let mut in_entry = false;
    for l in text.lines() {
        if l.starts_with('[') {
            in_entry = l == "[Desktop Entry]";
        } else if in_entry {
            if let Some(v) = l.strip_prefix(key).and_then(|r| r.strip_prefix('=')) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// An app's desktop entry, by file name (or its last dotted part) or
/// StartupWMClass, remembered per class
pub fn desktop_entry(class: &str) -> Option<std::path::PathBuf> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    // (a miss is kept a minute only: the app may be installed later in the
    // session, and a miss reads every desktop file again)
    const MISS_FOR: std::time::Duration = std::time::Duration::from_secs(60);
    static CACHE: Mutex<Option<HashMap<String, (Option<std::path::PathBuf>, std::time::Instant)>>> = Mutex::new(None);
    let hit = CACHE.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(class).cloned()));
    if let Some((found, at)) = hit {
        if found.is_some() || at.elapsed() < MISS_FOR {
            return found;
        }
    }
    let found = find_entry(class);
    if let Ok(mut c) = CACHE.lock() {
        c.get_or_insert_with(HashMap::new).insert(class.to_string(), (found.clone(), std::time::Instant::now()));
    }
    found
}

fn find_entry(class: &str) -> Option<std::path::PathBuf> {
    if class.is_empty() {
        return None;
    }
    let home = xdg("XDG_DATA_HOME", ".local/share").to_string_lossy().into_owned();
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let lc = class.to_lowercase();
    let mut by_wmclass = None;
    for d in std::iter::once(home.as_str()).chain(dirs.split(':')) {
        let Ok(rd) = std::fs::read_dir(format!("{d}/applications")) else { continue };
        for e in rd.flatten() {
            let f = e.file_name().to_string_lossy().to_lowercase();
            let Some(stem) = f.strip_suffix(".desktop") else { continue };
            if stem == lc || stem.rsplit('.').next() == Some(lc.as_str()) {
                return Some(e.path());
            }
            if by_wmclass.is_some() {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            if text.lines().any(|l| l.strip_prefix("StartupWMClass=").is_some_and(|c| c.eq_ignore_ascii_case(class))) {
                by_wmclass = Some(e.path());
            }
        }
    }
    by_wmclass
}

/// A watcher child (a `… monitor`, a script that runs as long as the shell)
/// that ends with the thread that started it, and hears signals: the shell
/// blocks SIGTERM, SIGINT and SIGUSR1/2 for its signalfd and std's spawn
/// keeps that mask, so a child's PDEATHSIG (and any `kill`) stayed pending
/// for good. 20 Nov (system1): every shell restart left avahi-browse,
/// phone.py, udevadm and dbus-monitor running, five sets of them by night.
pub fn dies_with_us(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        command.pre_exec(|| {
            child_signals();
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}

/// In a child before exec: every signal unblocked, SIGPIPE at its default
/// (std ignores it in this process, and an ignored signal stays ignored
/// across exec). Async-signal-safe.
pub fn child_signals() {
    unsafe {
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// An executable of that name on $PATH
pub fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// How long `has_tool` trusts what it found
pub const TOOL_TTL: std::time::Duration = std::time::Duration::from_secs(30);

fn tools_seen() -> &'static std::sync::Mutex<std::collections::HashMap<String, (bool, std::time::Instant)>> {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (bool, std::time::Instant)>>> = std::sync::OnceLock::new();
    SEEN.get_or_init(Default::default)
}

/// `on_path`, remembered for TOOL_TTL (#571: Settings' and Control
/// Center's feeds asked for dozens of tools several times a second, each a
/// stat in every PATH folder, on the thread that draws the bar). Something
/// installed shows within that, or at once after `tools_changed`
pub fn has_tool(bin: &str) -> bool {
    let mut seen = tools_seen().lock().unwrap_or_else(|e| e.into_inner());
    remembered(&mut seen, bin, std::time::Instant::now(), TOOL_TTL, on_path)
}

/// Tools were (un)installed, or Settings asked to look again (tools.recheck)
pub fn tools_changed() {
    tools_seen().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn remembered(seen: &mut std::collections::HashMap<String, (bool, std::time::Instant)>, bin: &str, now: std::time::Instant, ttl: std::time::Duration, probe: impl Fn(&str) -> bool) -> bool {
    if let Some((has, at)) = seen.get(bin) {
        if now.saturating_duration_since(*at) < ttl {
            return *has;
        }
    }
    let has = probe(bin);
    seen.insert(bin.to_string(), (has, now));
    has
}

/// A file's contents as read and parsed, read again only when its time or
/// size changes (#571: Settings' feeds read the same files every second)
pub struct FileMemo<T> {
    stamp: Option<(Option<std::time::SystemTime>, u64)>,
    value: Option<T>,
}

impl<T> Default for FileMemo<T> {
    fn default() -> Self {
        Self { stamp: None, value: None }
    }
}

impl<T: Clone> FileMemo<T> {
    pub fn get(&mut self, path: &std::path::Path, read: impl FnOnce(&std::path::Path) -> T) -> T {
        let meta = std::fs::metadata(path).ok();
        let stamp = (meta.as_ref().and_then(|m| m.modified().ok()), meta.as_ref().map_or(u64::MAX, |m| m.len()));
        match &self.value {
            Some(v) if self.stamp == Some(stamp) => v.clone(),
            _ => {
                let v = read(path);
                self.stamp = Some(stamp);
                self.value = Some(v.clone());
                v
            }
        }
    }
}

/// Calls `on_change` on a thread of its own: once when `dir` is being
/// watched, then whenever an entry is added to it, removed or moved (one
/// call per batch of events read together). Inotify, not a timer: nothing
/// runs while the folder doesn't change. While `dir` doesn't exist (or goes
/// away) it looks again every `retry`.
pub fn watch_dir(dir: PathBuf, retry: std::time::Duration, on_change: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new().name("tessera-watch".into()).spawn(move || {
        let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else { return };
        let mask = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_ONLYDIR;
        let ev_size = std::mem::size_of::<libc::inotify_event>();
        loop {
            // SAFETY: plain inotify calls on an fd this loop owns and closes
            let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
            if fd < 0 {
                return;
            }
            if unsafe { libc::inotify_add_watch(fd, c.as_ptr(), mask) } < 0 {
                unsafe { libc::close(fd) };
                std::thread::sleep(retry);
                continue;
            }
            on_change();
            let mut buf = [0u8; 4096];
            'read: loop {
                let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                if n <= 0 {
                    if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                let (mut off, mut gone) = (0usize, false);
                while off + ev_size <= n as usize {
                    // SAFETY: the kernel wrote whole events into buf; read
                    // unaligned (a byte buffer: dereferencing it as the
                    // 4-aligned struct panicked in debug builds, 18 Nov)
                    let ev = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const libc::inotify_event) };
                    gone |= ev.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED) != 0;
                    off += ev_size + ev.len as usize;
                }
                on_change();
                if gone {
                    break 'read;
                }
            }
            unsafe { libc::close(fd) };
            std::thread::sleep(retry);
        }
    });
}

/// The events one read() of an inotify fd gave: each one's mask and name
/// (without its padding NULs). Read unaligned: the buffer is bytes, and
/// taking a reference to the 4-aligned struct in it is undefined (it
/// panicked in debug builds, 18 Nov; audit #49)
pub fn inotify_events(buf: &[u8]) -> Vec<(u32, &[u8])> {
    inotify_events_of(buf).into_iter().map(|(_, m, n)| (m, n)).collect()
}

/// The same, with which watch each is of (one fd watching many folders)
pub fn inotify_events_of(buf: &[u8]) -> Vec<(i32, u32, &[u8])> {
    let size = std::mem::size_of::<libc::inotify_event>();
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + size <= buf.len() {
        // SAFETY: `size` bytes are there at `off`; an unaligned copy, no reference
        let ev = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const libc::inotify_event) };
        let start = off + size;
        let end = start.saturating_add(ev.len as usize).min(buf.len());
        let raw = &buf[start..end];
        let name = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())];
        out.push((ev.wd, ev.mask, name));
        off = start.saturating_add(ev.len as usize);
    }
    out
}

/// encodeURIComponent
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_remembered_a_while() {
        let mut seen = std::collections::HashMap::new();
        let asked = std::cell::Cell::new(0);
        let probe = |b: &str| {
            asked.set(asked.get() + 1);
            b == "wtype"
        };
        let t0 = std::time::Instant::now();
        let ttl = std::time::Duration::from_secs(30);
        assert!(remembered(&mut seen, "wtype", t0, ttl, probe));
        assert!(remembered(&mut seen, "wtype", t0 + std::time::Duration::from_secs(5), ttl, probe));
        assert!(!remembered(&mut seen, "swappy", t0, ttl, probe));
        assert_eq!(asked.get(), 2);
        // (past its time: looked at again)
        assert!(remembered(&mut seen, "wtype", t0 + std::time::Duration::from_secs(31), ttl, probe));
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn a_file_is_read_again_only_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("tessera-memo-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("x.json");
        std::fs::write(&f, "one").unwrap();
        let mut m: FileMemo<String> = FileMemo::default();
        let reads = std::cell::Cell::new(0);
        let read = |p: &std::path::Path| {
            reads.set(reads.get() + 1);
            std::fs::read_to_string(p).unwrap_or_default()
        };
        assert_eq!(m.get(&f, read), "one");
        assert_eq!(m.get(&f, read), "one");
        assert_eq!(reads.get(), 1);
        // (a different size: read again, whatever the clock's resolution)
        std::fs::write(&f, "three").unwrap();
        assert_eq!(m.get(&f, read), "three");
        assert_eq!(reads.get(), 2);
        // gone: read (to the default) once, then remembered
        std::fs::remove_file(&f).unwrap();
        assert_eq!(m.get(&f, read), "");
        assert_eq!(m.get(&f, read), "");
        assert_eq!(reads.get(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminals_paste_with_shift() {
        for t in ["kitty", "org.kde.konsole", "konsole", "com.mitchellh.ghostty", "foot", "org.gnome.Ptyxis", "Alacritty"] {
            assert_eq!(paste_mods(t), "CTRL SHIFT", "{t}");
        }
        for a in ["com.microsoft.VSCode", "zen", "firefox", "org.gnome.TextEditor", ""] {
            assert_eq!(paste_mods(a), "CTRL", "{a}");
        }
    }

    #[test]
    fn a_wait_for_a_pipe_says_how_it_went() {
        assert!(pipe_to_wait(&["sh", "-c", "cat >/dev/null"], b"hello"));
        assert!(!pipe_to_wait(&["sh", "-c", "cat >/dev/null; exit 1"], b"hello"));
        assert!(!pipe_to_wait(&["tessera-no-such-program-xyz"], b""));
        assert!(!pipe_to_wait(&[], b""));
    }

    #[test]
    fn a_watched_folder_says_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("tessera-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        watch_dir(dir.clone(), std::time::Duration::from_millis(50), move || {
            let _ = tx.send(());
        });
        let wait = || rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        assert!(wait(), "once when watched");
        std::fs::write(dir.join("a"), b"x").unwrap();
        assert!(wait(), "a file added");
        while rx.try_recv().is_ok() {}
        std::fs::remove_file(dir.join("a")).unwrap();
        assert!(wait(), "a file removed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inotify_events_read_anywhere_in_the_buffer() {
        let ev = |mask: u32, name: &[u8], pad: usize| {
            let mut b = Vec::new();
            b.extend_from_slice(&1i32.to_ne_bytes());
            b.extend_from_slice(&mask.to_ne_bytes());
            b.extend_from_slice(&0u32.to_ne_bytes());
            b.extend_from_slice(&((name.len() + pad) as u32).to_ne_bytes());
            b.extend_from_slice(name);
            b.resize(b.len() + pad, 0);
            b
        };
        // (one byte in: the events sit off their alignment, never a panic)
        let mut buf = vec![0xffu8];
        buf.extend(ev(libc::IN_MOVED_TO, b"config.json", 5));
        buf.extend(ev(libc::IN_IGNORED, b"", 0));
        let got = inotify_events(&buf[1..]);
        assert_eq!(got, vec![(libc::IN_MOVED_TO, &b"config.json"[..]), (libc::IN_IGNORED, &b""[..])]);
        // (cut short: what's whole, and no read past the end)
        let cut = &buf[1..buf.len() - 20];
        assert_eq!(inotify_events(cut).len(), 1);
        assert!(inotify_events(&[]).is_empty());
    }

    #[test]
    fn xdg_folders_ignore_empty_and_relative_values() {
        let h = Some(std::ffi::OsString::from("/home/zoë m"));
        assert_eq!(xdg_from(Some("/x/state".into()), h.clone(), ".local/state"), PathBuf::from("/x/state"));
        assert_eq!(xdg_from(Some("".into()), h.clone(), ".local/state"), PathBuf::from("/home/zoë m/.local/state"));
        assert_eq!(xdg_from(Some("rel/dir".into()), h.clone(), ".cache"), PathBuf::from("/home/zoë m/.cache"));
        assert_eq!(xdg_from(None, h, ".config"), PathBuf::from("/home/zoë m/.config"));
    }

    #[test]
    fn a_watcher_child_starts_with_signals_unblocked() {
        // (this thread blocks SIGTERM as the shell's loop does; the child mustn't)
        std::thread::spawn(|| unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGTERM);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            // (grep itself, not a shell: bash clears its own mask)
            let mut cmd = std::process::Command::new("grep");
            cmd.args(["SigBlk", "/proc/self/status"]);
            super::dies_with_us(&mut cmd);
            let out = String::from_utf8_lossy(&cmd.output().unwrap().stdout).into_owned();
            let mask = u64::from_str_radix(out.split_whitespace().nth(1).unwrap_or("x"), 16).unwrap();
            assert_eq!(mask & (1 << (libc::SIGTERM - 1)), 0, "{out}");
        })
        .join()
        .unwrap();
    }

    #[test]
    fn user_dirs_in_your_language() {
        let t = "# written by xdg-user-dirs-update\nXDG_DESKTOP_DIR=\"$HOME/Bureau\"\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\nXDG_MUSIC_DIR=\"$HOME/\"\nXDG_PICTURES_DIR=\"/data/Fotos/\"\n";
        assert_eq!(user_dir_in(t, "DOWNLOAD", "/home/zoë m"), Some(PathBuf::from("/home/zoë m/Téléchargements")));
        assert_eq!(user_dir_in(t, "DESKTOP", "/home/a"), Some(PathBuf::from("/home/a/Bureau")));
        assert_eq!(user_dir_in(t, "PICTURES", "/home/a"), Some(PathBuf::from("/data/Fotos")));
        // ($HOME itself: no such folder; missing: the fallback)
        assert_eq!(user_dir_in(t, "MUSIC", "/home/a"), None);
        assert_eq!(user_dir_in(t, "VIDEOS", "/home/a"), None);
        assert_eq!(user_dir_in("", "DOWNLOAD", "/home/a"), None);
    }

    #[test]
    fn install_hints_per_distro() {
        assert_eq!(family_of("NAME=\"CachyOS Linux\"\nID=cachyos\nID_LIKE=arch\n"), "arch");
        assert_eq!(family_of("ID=endeavouros\nID_LIKE=arch\n"), "arch");
        assert_eq!(family_of("ID=manjaro\nID_LIKE=arch\n"), "arch");
        assert_eq!(family_of("ID=arch\n"), "arch");
        assert_eq!(family_of("ID=ubuntu\nID_LIKE=debian\n"), "debian");
        assert_eq!(family_of("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"), "debian");
        assert_eq!(family_of("ID=fedora\n"), "fedora");
        assert_eq!(family_of("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n"), "suse");
        assert_eq!(family_of("ID=void\n"), "");
        assert_eq!(install_hint_for("arch", "bluez bluez-utils", "bluez", ""), "sudo pacman -S bluez bluez-utils");
        assert_eq!(install_hint_for("debian", "bluez bluez-utils", "bluez", ""), "sudo apt install bluez");
        assert_eq!(install_hint_for("fedora", "curl", "", ""), "sudo dnf install curl");
        assert_eq!(install_hint_for("", "ddcutil", "", ""), "install ddcutil");
    }

    #[test]
    fn plain_locale_for_parsed_output() {
        let mut c = std::process::Command::new("true");
        plain_locale(&mut c);
        let envs: Vec<_> = c.get_envs().map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned()))).collect();
        assert!(envs.contains(&("LC_ALL".into(), Some("C.UTF-8".into()))));
        assert!(envs.contains(&("LANGUAGE".into(), None)));
    }

    #[test]
    fn fields_of_the_main_group_only() {
        let t = "[Desktop Entry]\nName=Files\nIcon=org.gnome.Nautilus\n[Desktop Action new]\nName=New Window\n";
        assert_eq!(entry_field(t, "Name").as_deref(), Some("Files"));
        assert_eq!(entry_field(t, "Icon").as_deref(), Some("org.gnome.Nautilus"));
        assert_eq!(entry_field(t, "Exec"), None);
        // (NameX= isn't Name=)
        assert_eq!(entry_field("[Desktop Entry]\nNameX=a\n", "Name"), None);
    }
}
