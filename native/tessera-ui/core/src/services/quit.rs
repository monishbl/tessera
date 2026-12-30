//! Quit an app for real (the dock's, the menu bar's and Search's Quit, the
//! assistant's too): its windows are asked to close, then
//! assets/scripts/quit-app.sh sees to what's left. Nothing of it in sight
//! any more (it hides in the menu bar or minimizes itself, as Webex does):
//! its processes are ended. A window still up may be asking "Save changes?",
//! so that's yours to say: an alert with Force quit, and Force quit beside
//! Quit in its menus meanwhile (`waiting`). Never the session's own
//! processes, nor another app that has a window (`others`).

use super::apps::{shell_file, Apps, Entry};
use super::clients::{self, Client};
use std::path::{Path, PathBuf};

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

/// An app id as app-scope.sh writes it in a scope's name
fn scope_id(id: &str) -> String {
    id.strip_suffix(".desktop").unwrap_or(id).chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' { c } else { '_' }).take(60).collect::<String>().to_lowercase()
}

/// The app a systemd unit is for, as it may be written: "app-tessera-webex-0a1b2c3d.scope",
/// "app-webex@autostart.service", "app-flatpak-org.x.Y-123.scope"
fn unit_ids(unit: &str) -> Vec<String> {
    let Some(rest) = unit.strip_prefix("app-") else { return Vec::new() };
    let Some((rest, _)) = rest.rsplit_once('.') else { return Vec::new() };
    let rest = match rest.split_once('@') {
        Some((a, _)) => a,
        None => rest.rsplit_once('-').map_or(rest, |(a, _)| a),
    };
    let mut v = vec![scope_id(&rest.replace("\\x2d", "-"))];
    if let Some((_, app)) = rest.split_once('-') {
        v.push(scope_id(&app.replace("\\x2d", "-")));
    }
    v
}

/// The folder of the user's app units. None when this shell isn't the
/// session's own (a test's, with a runtime folder of its own: the units are
/// the real session's, and not its to end)
fn units() -> Option<PathBuf> {
    let run = std::env::var("XDG_RUNTIME_DIR").ok()?;
    (Path::new(&run) == Path::new(&format!("/run/user/{}", uid()))).then(|| PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{0}.slice/user@{0}.service/app.slice", uid())))
}

fn unit_names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("app-")).collect()).unwrap_or_default()
}

fn pids_in(dir: &Path, out: &mut Vec<i64>) {
    if let Ok(t) = std::fs::read_to_string(dir.join("cgroup.procs")) {
        out.extend(t.lines().filter_map(|l| l.parse::<i64>().ok()).filter(|p| *p > 1));
    }
    if let Ok(d) = std::fs::read_dir(dir) {
        d.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).for_each(|e| pids_in(&e.path(), out));
    }
}

/// The program an entry starts ("env A=b /opt/Webex/bin/CiscoCollabHost %U": CiscoCollabHost)
fn program(exec: &str) -> &str {
    let word = exec.split_whitespace().map(|w| w.trim_matches('"')).find(|w| *w != "env" && !w.ends_with("/env") && !w.split('/').next().unwrap_or("").contains('='));
    word.and_then(|w| w.rsplit('/').next()).unwrap_or("")
}

/// Whether a process (its command line, NUL between) is that program itself
/// or a script of that name an interpreter runs
fn runs(cmdline: &[u8], program: &str) -> bool {
    !program.is_empty() && cmdline.split(|b| *b == 0).take(2).any(|w| String::from_utf8_lossy(w).rsplit('/').next() == Some(program))
}

/// The processes of an app with no window left, by the unit it was started
/// in: the app's own, not a job left behind in it (a server started from a
/// terminal that's closed since)
pub fn background(e: &Entry) -> Vec<i64> {
    units().map(|d| background_in(&d, e)).unwrap_or_default()
}
fn background_in(dir: &Path, e: &Entry) -> Vec<i64> {
    let (want, prog) = (scope_id(&e.id), program(&e.exec));
    let mut v = Vec::new();
    if !want.is_empty() {
        unit_names(dir).iter().filter(|u| unit_ids(u).contains(&want)).for_each(|u| pids_in(&dir.join(u), &mut v));
    }
    // (a Flatpak's unit has only the app in it)
    if prog != "flatpak" {
        v.retain(|p| std::fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| runs(&c, prog)));
    }
    v
}

/// The apps that run, by entry id, and whether none of their windows is in sight
pub fn running(apps: &Apps, all: &[Client]) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = Vec::new();
    for c in all {
        let Some(e) = apps.entry_for(&c.class).filter(|e| !crate::wm::own_window(&e.id) && !crate::wm::own_window(&c.class)) else { continue };
        let out = c.minimized();
        match v.iter_mut().find(|x| x.0 == e.id) {
            Some(x) => x.1 &= out,
            None => v.push((e.id.clone(), out)),
        }
    }
    let ids: Vec<String> = units().map(|d| unit_names(&d)).unwrap_or_default().iter().flat_map(|u| unit_ids(u)).collect();
    if !ids.is_empty() {
        for e in apps.entries.iter().filter(|e| !e.no_display) {
            if ids.contains(&scope_id(&e.id)) && !v.iter().any(|x| x.0 == e.id) && !background(e).is_empty() {
                v.push((e.id.clone(), true));
            }
        }
    }
    v
}

fn pids_of(wins: &[&Client]) -> Vec<i64> {
    let mut p: Vec<i64> = wins.iter().map(|c| c.pid).filter(|p| *p > 1).collect();
    p.sort();
    p.dedup();
    p
}

/// Other apps' windows' processes: one started from this app (a link's
/// browser, a program from a terminal), or the one it shares (a web app's
/// browser), isn't this app's to end. A window of no known app may be this one's
fn others(apps: Option<&Apps>, all: &[Client], id: &str, wins: &[&Client]) -> Vec<i64> {
    let Some(a) = apps else { return Vec::new() };
    let mut v: Vec<i64> = all
        .iter()
        .filter(|c| c.pid > 1 && !wins.iter().any(|w| w.address == c.address))
        .filter(|c| a.entry_for(&c.class).is_some_and(|e| e.id != id))
        .map(|c| c.pid)
        .collect();
    v.sort();
    v.dedup();
    v
}

fn list<T: ToString>(v: &[T]) -> String {
    v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")
}

/// quit-app.sh's arguments
fn args(name: &str, icon: &str, wins: &[&Client], keep: &[i64], pids: &[i64], wait: u32, force: bool) -> Vec<String> {
    let was: Vec<String> = wins.iter().filter(|c| !c.minimized()).map(|c| if c.address.starts_with("0x") { c.address.clone() } else { format!("0x{}", c.address) }).collect();
    let mut v = vec!["--name".to_string(), if name.trim().is_empty() { "The app".into() } else { name.trim().into() }, "--icon".into(), icon.into(), "--was".into(), list(&was), "--keep".into(), list(keep), "--wait".into(), wait.to_string()];
    if force {
        v.push("--force".into());
    }
    v.push("--".into());
    v.extend(pids.iter().map(|p| p.to_string()));
    v
}

fn script(args: Vec<String>) {
    let Some(q) = shell_file("shell/assets/scripts/quit-app.sh") else { return };
    std::thread::spawn(move || {
        let mut c = std::process::Command::new("setsid");
        c.arg("-f").arg(q).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        {
            use std::os::unix::process::CommandExt;
            // (a newer Quit, or logging out, stops it by SIGTERM: not blocked)
            unsafe {
                c.pre_exec(|| {
                    crate::util::child_signals();
                    Ok(())
                });
            }
        }
        let _ = c.status();
    });
}

/// Quit the app with these windows (none: by its entry id, in the background).
/// `force`: you pressed Force quit
pub fn app(id: &str, name: &str, wins: &[&Client], all: &[Client], apps: Option<&Apps>, force: bool) {
    let entry = apps.and_then(|a| a.by_id(id));
    let mut pids = pids_of(wins);
    if let (true, Some(e)) = (wins.is_empty(), entry) {
        pids = background(e);
    }
    let keep = others(apps, all, entry.map_or(id, |e| &e.id), wins);
    // (a web app's windows are its browser's: only they close)
    pids.retain(|p| !keep.contains(p));
    if !force {
        wins.iter().for_each(|c| clients::close(&c.address));
    }
    if !pids.is_empty() {
        script(args(name, entry.map_or("", |e| &e.icon), wins, &keep, &pids, 3, force));
    }
}

/// An app told to quit by its own menu bar icon: longer to do it (Steam
/// takes a while), then as Quit does
pub fn told(name: &str, pids: &[i64]) {
    if !pids.is_empty() {
        script(args(name, "", &[], &[], pids, 10, false));
    }
}

/// A process's app when it only speaks for it (a Flatpak's bus proxy): the
/// others in its unit
pub fn behind(pid: i64) -> Vec<i64> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    if !comm.starts_with("xdg-dbus-proxy") {
        return vec![pid];
    }
    let unit = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok().and_then(|t| t.trim().strip_prefix("0::").map(String::from)).unwrap_or_default();
    let mut v = Vec::new();
    if unit.rsplit('/').next().is_some_and(|u| u.starts_with("app-") && u.ends_with(".scope")) {
        pids_in(Path::new(&format!("/sys/fs/cgroup{unit}")), &mut v);
    }
    v
}

/// Quit was pressed and a window of theirs is still up (quit-app.sh waits
/// for your answer): the menus have Force quit
pub fn waiting(pids: &[i64]) -> bool {
    let Ok(run) = std::env::var("XDG_RUNTIME_DIR") else { return false };
    pids.iter().any(|p| {
        let Ok(by) = std::fs::read_to_string(format!("{run}/tessera-quit/{p}")) else { return false };
        by.trim().parse::<u32>().is_ok_and(|by| std::fs::read(format!("/proc/{by}/cmdline")).is_ok_and(|c| String::from_utf8_lossy(&c).contains("quit-app.sh")))
    })
}

/// Whether this row of an app's own menu ends it ("Quit", "Exit Discord")
pub fn ends_it(label: &str) -> bool {
    let l = label.trim().trim_end_matches(['…', '.']).to_lowercase();
    ["quit", "exit"].iter().any(|w| l == *w || l.strip_prefix(w).is_some_and(|r| r.starts_with(' '))) || l == "close"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::apps::Entry;
    use crate::services::clients::WsRef;

    fn win(addr: &str, pid: i64, class: &str, ws: &str) -> Client {
        Client { address: addr.into(), pid, class: class.into(), workspace: WsRef { id: 1, name: ws.into() }, ..Default::default() }
    }
    fn apps() -> Apps {
        let e = |id: &str, name: &str| Entry { id: id.into(), name: name.into(), ..Default::default() };
        Apps::from_entries(vec![e("webex", "Webex"), e("firefox", "Firefox"), e("kitty", "Kitty")])
    }

    #[test]
    fn a_units_app() {
        assert!(unit_ids("app-tessera-webex-0a1b2c3d.scope").contains(&"webex".into()));
        assert!(unit_ids("app-webex@autostart.service").contains(&"webex".into()));
        assert!(unit_ids("app-org.x\\x2dy.Z@1f.service").contains(&scope_id("org.x-y.Z")));
        assert!(unit_ids("app-flatpak-org.x.Y-123.scope").contains(&"org.x.y".into()));
        assert!(unit_ids("app-marktext-1299764.scope").contains(&"marktext".into()));
        assert!(unit_ids("session-2.scope").is_empty() && unit_ids("app-").is_empty());
        // (another app that starts the same isn't it)
        assert!(!unit_ids("app-tessera-webex_beta-0a1b2c3d.scope").contains(&"webex".into()));
    }

    #[test]
    fn what_the_script_is_told() {
        let (a, b) = (win("5f1", 40, "Webex", "1"), win("0x5f2", 40, "Webex", "special:minimized"));
        let v = args(" Webex ", "webex", &[&a, &b], &[7, 9], &[40], 3, false);
        // (only the ones in sight as Quit was pressed)
        assert_eq!(v, ["--name", "Webex", "--icon", "webex", "--was", "0x5f1", "--keep", "7,9", "--wait", "3", "--", "40"]);
        assert!(args("", "", &[], &[], &[40], 10, true).join(" ").contains("--name The app --icon  --was  --keep  --wait 10 --force -- 40"));
    }

    #[test]
    fn another_apps_window_is_never_this_ones_to_end() {
        let all = vec![win("0x1", 40, "kitty", "1"), win("0x2", 41, "firefox", "1"), win("0x3", 42, "some-dialog", "1")];
        assert_eq!(others(Some(&apps()), &all, "kitty", &[&all[0]]), [41]);
        assert!(others(None, &all, "kitty", &[&all[0]]).is_empty());
        // (a web app in the browser's process)
        let all = vec![win("0x1", 41, "webex", "1"), win("0x2", 41, "firefox", "1")];
        assert_eq!(others(Some(&apps()), &all, "webex", &[&all[0]]), [41]);
    }

    #[test]
    fn a_background_app_is_its_own_program() {
        assert_eq!(program("env QT_QPA_PLATFORM=xcb /opt/Webex/bin/CiscoCollabHost %U"), "CiscoCollabHost");
        assert_eq!((program("\"/opt/A/a\" --x"), program("kitty"), program("")), ("a", "kitty", ""));
        assert!(runs(b"/opt/Webex/bin/CiscoCollabHost\0", "CiscoCollabHost") && runs(b"python3\0/usr/bin/meld\0x", "meld"));
        // (a server left running from a closed terminal isn't the terminal)
        assert!(!runs(b"python3\0-m\0http.server\0kitty", "kitty") && !runs(b"", "") && !runs(b"a\0", ""));
        let d = std::env::temp_dir().join(format!("tessera-quit-units-{}", std::process::id()));
        let unit = d.join("app-tessera-me-0a1b2c3d.scope");
        std::fs::create_dir_all(&unit).unwrap();
        std::fs::write(unit.join("cgroup.procs"), format!("{}\n1\n", std::process::id())).unwrap();
        let me = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let e = |exec: &str| Entry { id: "me".into(), exec: exec.into(), ..Default::default() };
        assert_eq!(background_in(&d, &e(&me)), [std::process::id() as i64]);
        assert!(background_in(&d, &e("other")).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hidden_only_when_no_window_is_in_sight() {
        let all = vec![win("0x1", 40, "webex", "special:minimized"), win("0x2", 41, "firefox", "1"), win("0x3", 41, "firefox", "special:minimized")];
        let r = running(&apps(), &all);
        assert!(r.contains(&("webex".into(), true)) && r.contains(&("firefox".into(), false)));
    }

    #[test]
    fn rows_that_end_an_app() {
        assert!(["Quit", "Exit", "Quit Webex", "Exit Steam…", "Close"].iter().all(|l| ends_it(l)));
        assert!(["Close to tray", "Quiet hours", "Exit-node", "Open", "Close window", ""].iter().all(|l| !ends_it(l)));
    }
}
