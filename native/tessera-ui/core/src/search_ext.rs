//! Search extensions (docs/search-extensions.md): your own programs in
//! ~/.config/tessera/spotlight.d/ answer what's typed in Search. Each is run
//! with the query as its one argument (never through a shell), a minimal
//! environment and no input, and prints JSON lines
//! `{"title", "subtitle"?, "icon"?, "action": {"open": url|path} | {"copy": text}}`;
//! what it prints in 800 ms counts (then its process group is killed), at
//! most 10 results in all. A program runs only when it, and the folder, are
//! yours and nobody else can change them (not group- or world-writable),
//! for 3+ characters, after a pause in typing (spotlight's search.rs).
//! Off with `search.extensions` (Settings → Default Apps → Search); with
//! no programs in the folder nothing runs at all.
//!
//! Here (Search and Settings both read it): which programs count, what a
//! line may say, running them.

use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a program has to answer
pub const TIMEOUT: Duration = Duration::from_millis(800);
/// The most results, from all programs together
pub const MOST: usize = 10;
/// The most programs run for one query (the first by name)
pub const MOST_PROGRAMS: usize = 8;
/// The fewest characters typed before they run
pub const MIN_CHARS: usize = 3;
/// What's read of a program's output (the rest is ignored)
const MOST_BYTES: usize = 64 * 1024;

/// What a result does when it's run
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// a web address (http or https) or a file or folder (an absolute path)
    Open(String),
    Copy(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub title: String,
    pub subtitle: String,
    /// an icon theme name or an absolute path to a picture ("" none)
    pub icon: String,
    pub act: Act,
    /// the program's file name (the subtitle when it gave none)
    pub from: String,
}

/// The setting (`search.extensions`, on unless turned off)
pub fn enabled(cfg: &serde_json::Value) -> bool {
    cfg["search"]["extensions"].as_bool().unwrap_or(true)
}

/// ~/.config/tessera/spotlight.d
pub fn dir() -> PathBuf {
    crate::util::xdg("XDG_CONFIG_HOME", ".config").join("tessera/spotlight.d")
}

/// Whether a file (or the folder) with this owner and mode may be run for
/// this user: theirs, and nobody else can write to it
pub fn trusted(owner: u32, mode: u32, me: u32) -> bool {
    owner == me && mode & 0o022 == 0
}

/// A regular file the owner can run, trusted (`trusted`)
pub fn runnable(owner: u32, mode: u32, me: u32, is_file: bool) -> bool {
    is_file && mode & 0o100 != 0 && trusted(owner, mode, me)
}

fn me() -> u32 {
    unsafe { libc::getuid() }
}

/// The programs in `dir` that may run, by name (none when the folder
/// itself isn't trusted). Hidden files and editors' backups are skipped; a
/// link counts when what it points to is trusted and the link is yours.
pub fn programs_in(dir: &Path, me: u32) -> Vec<PathBuf> {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return Vec::new() };
    if !meta.is_dir() || !trusted(meta.uid(), meta.mode(), me) {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = rd
        .filter_map(Result::ok)
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            !n.starts_with('.') && !n.ends_with('~')
        })
        .map(|e| e.path())
        .filter(|p| {
            let Ok(link) = std::fs::symlink_metadata(p) else { return false };
            if link.file_type().is_symlink() && link.uid() != me {
                return false;
            }
            std::fs::metadata(p).is_ok_and(|m| runnable(m.uid(), m.mode(), me, m.is_file()))
        })
        .collect();
    out.sort();
    out.truncate(MOST_PROGRAMS);
    out
}

/// The programs in ~/.config/tessera/spotlight.d that may run
pub fn programs() -> Vec<PathBuf> {
    programs_in(&dir(), me())
}

/// What's typed, when it's for extensions: 3+ characters, not one of
/// Search's own modes (AI, commands, emoji, files, the clipboard)
pub fn query_for(text: &str) -> Option<String> {
    let q = text.trim();
    (q.chars().count() >= MIN_CHARS && !q.starts_with(['?', '>', ':', '/', ';'])).then(|| q.to_string())
}

/// Text from a program, shown: no control characters, at most `most` characters
fn clean(s: &str, most: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(most).collect::<String>().trim().to_string()
}

/// What `open` may be: an http(s) address or an absolute path (no other
/// schemes: file:, javascript:, a desktop file's …)
pub fn openable(target: &str) -> bool {
    if target.len() > 2048 || target.chars().any(char::is_control) {
        return false;
    }
    let low = target.to_ascii_lowercase();
    if let Some(rest) = low.strip_prefix("https://").or_else(|| low.strip_prefix("http://")) {
        return !rest.is_empty() && !rest.starts_with('/');
    }
    target.starts_with('/') && !target.split('/').any(|c| c == "..")
}

/// An icon a result may name: a theme icon's name, or an absolute path
fn icon_ok(icon: &str) -> bool {
    icon.len() <= 256
        && !icon.split('/').any(|c| c == "..")
        && (icon.starts_with('/') || (!icon.is_empty() && icon.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c))))
}

/// One line of a program's output, checked
pub fn parse_line(line: &str, from: &str) -> Option<Hit> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let title = clean(v["title"].as_str()?, 200);
    if title.is_empty() {
        return None;
    }
    let act = &v["action"];
    let act = match (act["open"].as_str(), act["copy"].as_str()) {
        (Some(o), None) if openable(o) => Act::Open(o.to_string()),
        (None, Some(c)) if !c.is_empty() && c.len() <= 16 * 1024 => Act::Copy(c.to_string()),
        _ => return None,
    };
    let icon = v["icon"].as_str().filter(|i| icon_ok(i)).unwrap_or("").to_string();
    Some(Hit { title, subtitle: clean(v["subtitle"].as_str().unwrap_or(""), 300), icon, act, from: from.to_string() })
}

/// A program's output: its good lines, at most MOST
pub fn parse_output(out: &str, from: &str) -> Vec<Hit> {
    out.lines().filter_map(|l| parse_line(l, from)).take(MOST).collect()
}

/// One program, for this query: what it printed in `timeout`, then it (and
/// whatever it started) is killed. Its output is read on a thread that's
/// never waited for (a child it left behind can hold the pipe open).
pub fn run(program: &Path, query: &str, timeout: Duration) -> Vec<Hit> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let home = std::env::var("HOME").unwrap_or_default();
    let mut cmd = Command::new(program);
    cmd.arg(query)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &home)
        .env("LANG", std::env::var("LANG").ok().filter(|l| l.len() < 64 && !l.contains(char::is_control)).unwrap_or_else(|| "C.UTF-8".into()))
        .current_dir(if home.is_empty() { "/" } else { &home })
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let Ok(mut child) = cmd.spawn() else { return Vec::new() };
    let pid = child.id() as i32;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut total = 0;
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
                total += n;
                if total >= MOST_BYTES {
                    break;
                }
            }
        });
    }
    let deadline = Instant::now() + timeout;
    let mut got: Vec<u8> = Vec::new();
    // (it isn't waited for until it's killed: unreaped, its number can't be
    // anyone else's process group's when the group is killed)
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(b) => {
                got.extend_from_slice(&b);
                if got.len() >= MOST_BYTES {
                    break;
                }
            }
            // (it, and all it started, closed its output: done)
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    // (it and anything it started: their process group)
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    let _ = child.wait();
    got.truncate(MOST_BYTES);
    let text = String::from_utf8_lossy(&got);
    // (a line cut off at the deadline isn't a result)
    let whole = match text.rfind('\n') {
        Some(i) => &text[..i],
        None => "",
    };
    let from = program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    parse_output(whole, &from)
}

/// Every program for this query, at once: their results in the programs'
/// order, at most MOST in all
pub fn run_all(programs: &[PathBuf], query: &str) -> Vec<Hit> {
    let handles: Vec<_> = programs
        .iter()
        .cloned()
        .map(|p| {
            let q = query.to_string();
            std::thread::spawn(move || run(&p, &q, TIMEOUT))
        })
        .collect();
    let mut out = Vec::new();
    for h in handles {
        out.extend(h.join().unwrap_or_default());
    }
    out.truncate(MOST);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_yours_and_nobody_elses_to_change() {
        assert!(trusted(1000, 0o755, 1000));
        assert!(trusted(1000, 0o700, 1000));
        assert!(!trusted(0, 0o755, 1000)); // (someone else's, even root's)
        assert!(!trusted(1000, 0o775, 1000)); // (group-writable)
        assert!(!trusted(1000, 0o757, 1000)); // (world-writable)
        assert!(runnable(1000, 0o700, 1000, true));
        assert!(!runnable(1000, 0o644, 1000, true)); // (not executable)
        assert!(!runnable(1000, 0o755, 1000, false)); // (a folder)
    }

    #[test]
    fn lines_checked() {
        let h = parse_line(r#"{"title":"Ticket 42","subtitle":"Open","icon":"bug","action":{"open":"https://example.org/t/42"}}"#, "tickets").unwrap();
        assert_eq!(h, Hit { title: "Ticket 42".into(), subtitle: "Open".into(), icon: "bug".into(), act: Act::Open("https://example.org/t/42".into()), from: "tickets".into() });
        let c = parse_line(r#"{"title":"x","action":{"copy":"hello"}}"#, "a").unwrap();
        assert_eq!(c.act, Act::Copy("hello".into()));
        assert_eq!(parse_line(r#"{"title":"f","action":{"open":"/home/u/notes.md"}}"#, "a").unwrap().act, Act::Open("/home/u/notes.md".into()));
        for bad in [
            r#"{"title":"","action":{"copy":"x"}}"#,
            r#"{"title":"x"}"#,
            r#"{"title":"x","action":{"open":"javascript:alert(1)"}}"#,
            r#"{"title":"x","action":{"open":"file:///etc/passwd"}}"#,
            r#"{"title":"x","action":{"open":"relative/path"}}"#,
            r#"{"title":"x","action":{"open":"/home/u/../../etc"}}"#,
            r#"{"title":"x","action":{"open":"https://a","copy":"b"}}"#,
            r#"{"title":"x","action":{"run":"rm -rf ~"}}"#,
            "not json",
        ] {
            assert!(parse_line(bad, "a").is_none(), "{bad}");
        }
        // (control characters gone; an icon that isn't a name or a path dropped)
        let h = parse_line("{\"title\":\"a\\u001b[31mb\",\"icon\":\"../x\",\"action\":{\"copy\":\"c\"}}", "a").unwrap();
        assert_eq!((h.title.as_str(), h.icon.as_str()), ("a[31mb", ""));
    }

    #[test]
    fn at_most_ten() {
        let line = r#"{"title":"x","action":{"copy":"y"}}"#;
        let out = vec![line; 15].join("\n");
        assert_eq!(parse_output(&out, "a").len(), MOST);
    }

    #[test]
    fn three_characters_and_not_searchs_own_modes() {
        assert_eq!(query_for("  abc "), Some("abc".into()));
        assert_eq!(query_for("ab"), None);
        for q in ["?abc", ">abc", ":abc", "/abc", ";abc"] {
            assert_eq!(query_for(q), None, "{q}");
        }
    }

    #[test]
    fn enabled_unless_turned_off() {
        assert!(enabled(&serde_json::json!({})));
        assert!(!enabled(&serde_json::json!({"search": {"extensions": false}})));
    }

    fn script(dir: &Path, name: &str, body: &str, mode: u32) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tessera-ext-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        d
    }

    #[test]
    fn which_programs_count() {
        let d = temp("which");
        let me = me();
        script(&d, "b-ok", "#!/bin/sh\n", 0o700);
        script(&d, "a-ok", "#!/bin/sh\n", 0o755);
        script(&d, "not-executable", "#!/bin/sh\n", 0o644);
        script(&d, "group-writable", "#!/bin/sh\n", 0o775);
        script(&d, ".hidden", "#!/bin/sh\n", 0o700);
        script(&d, "backup~", "#!/bin/sh\n", 0o700);
        let names: Vec<String> = programs_in(&d, me).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["a-ok", "b-ok"]);
        // (another user's: nothing runs)
        assert!(programs_in(&d, me + 1).is_empty());
        // (a folder others can write to: nothing runs)
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(programs_in(&d, me).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn runs_with_the_query_as_its_argument_and_a_bare_environment() {
        let d = temp("run");
        // (the query is $1 as it is: quotes and ; are text, never a shell's)
        let p = script(&d, "echo", "#!/bin/sh\nprintf '{\"title\":\"%s\",\"subtitle\":\"%s\",\"action\":{\"copy\":\"x\"}}\\n' \"$1\" \"${SECRET_TOKEN:-none}\"\n", 0o700);
        std::env::set_var("SECRET_TOKEN", "leak");
        let hits = run(&p, "a'b; touch /tmp/nope", TIMEOUT);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "a'b; touch /tmp/nope");
        assert_eq!(hits[0].subtitle, "none");
        assert_eq!(hits[0].from, "echo");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn too_slow_is_killed_and_what_came_counts() {
        let d = temp("slow");
        let p = script(&d, "slow", "#!/bin/sh\necho '{\"title\":\"fast\",\"action\":{\"copy\":\"x\"}}'\nsleep 5 &\nsleep 5\necho '{\"title\":\"late\",\"action\":{\"copy\":\"x\"}}'\n", 0o700);
        let t = Instant::now();
        let hits = run(&p, "abc", Duration::from_millis(300));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(hits.iter().map(|h| h.title.as_str()).collect::<Vec<_>>(), vec!["fast"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
