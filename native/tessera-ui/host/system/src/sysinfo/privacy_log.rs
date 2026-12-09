//! The privacy history: which app started or stopped using the microphone,
//! the camera, your location or the screen, for the last 7 days (Settings →
//! Privacy & Security → Recently used). Privacy writes a line per change it
//! sees, never more: no audio, no pictures, no places, only "Firefox started
//! using the camera at 14:02".
//!
//! ~/.local/state/tessera/privacy-log.jsonl, one JSON object a line:
//!   {"t": ms since the epoch, "res": "mic"|"camera"|"location"|"screen",
//!    "app": "Firefox", "ev": "start"|"stop"}
//! Only you may read it (0600, never through a link); it's appended to, and
//! rewritten without what's older than 7 days once it grows past 256 KB (or
//! when the shell starts), keeping at most the newest 4000 lines.

use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How long a line is kept
pub const KEEP_MS: i64 = 7 * 24 * 3600 * 1000;
/// Past this the file is compacted on the next write
pub const MAX_BYTES: u64 = 256 * 1024;
/// The most lines kept (an app flapping its microphone all week)
pub const MAX_LINES: usize = 4000;
/// The resources, in the order Settings lists them, with their names there
pub const RESOURCES: &[(&str, &str)] = &[("camera", "Camera"), ("mic", "Microphone"), ("location", "Location"), ("screen", "Screen sharing")];

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub t: i64,
    pub res: String,
    pub app: String,
    pub start: bool,
}

impl Entry {
    pub fn new(t: i64, res: &str, app: &str, start: bool) -> Self {
        Self { t, res: res.into(), app: app.into(), start }
    }

    /// Its line in the file (no newline)
    pub fn line(&self) -> String {
        json!({"t": self.t, "res": self.res, "app": self.app, "ev": if self.start { "start" } else { "stop" }}).to_string()
    }
}

/// The apps that started and stopped between two readings, each once
/// (started, stopped), in the order they were listed
pub fn changes(before: &[String], after: &[String]) -> (Vec<String>, Vec<String>) {
    let mut started: Vec<String> = Vec::new();
    for a in after {
        if !before.contains(a) && !started.contains(a) {
            started.push(a.clone());
        }
    }
    let mut stopped: Vec<String> = Vec::new();
    for b in before {
        if !after.contains(b) && !stopped.contains(b) {
            stopped.push(b.clone());
        }
    }
    (started, stopped)
}

/// The file's lines; a line that isn't one of ours (cut short by a crash,
/// edited by hand) is passed over
pub fn parse(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l.trim()).ok()?;
            let t = v["t"].as_i64()?;
            let res = v["res"].as_str()?;
            let app = v["app"].as_str().filter(|a| !a.is_empty())?;
            let start = match v["ev"].as_str()? {
                "start" => true,
                "stop" => false,
                _ => return None,
            };
            RESOURCES.iter().any(|r| r.0 == res).then(|| Entry::new(t, res, app, start))
        })
        .collect()
}

/// What's kept at `now`: the last 7 days (and nothing from the future: a
/// clock set back), at most MAX_LINES, oldest first
pub fn compact(mut entries: Vec<Entry>, now: i64) -> Vec<Entry> {
    entries.retain(|e| e.t >= now - KEEP_MS && e.t <= now + 60_000);
    entries.sort_by_key(|e| e.t);
    if entries.len() > MAX_LINES {
        entries.drain(..entries.len() - MAX_LINES);
    }
    entries
}

/// Settings' list: per resource (RESOURCES' order, only those used), the
/// apps that used it in the last 7 days, the most recent first:
/// [{"res", "what", "apps": [{"app", "last" (ms), "times"}]}]. An app still
/// using it counts as used now (`now`, the time given).
pub fn recent(entries: &[Entry], now: i64, in_use: &[(&str, Vec<String>)]) -> Value {
    let entries = compact(entries.to_vec(), now);
    let mut out = Vec::new();
    for (res, what) in RESOURCES {
        // (app, last, times started)
        let mut apps: Vec<(String, i64, i64)> = Vec::new();
        for e in entries.iter().filter(|e| e.res == *res) {
            match apps.iter_mut().find(|a| a.0 == e.app) {
                Some(a) => {
                    a.1 = a.1.max(e.t);
                    a.2 += e.start as i64;
                }
                None => apps.push((e.app.clone(), e.t, e.start as i64)),
            }
        }
        for (r, now_apps) in in_use {
            if r != res {
                continue;
            }
            for app in now_apps {
                match apps.iter_mut().find(|a| &a.0 == app) {
                    Some(a) => a.1 = now,
                    None => apps.push((app.clone(), now, 1)),
                }
            }
        }
        if apps.is_empty() {
            continue;
        }
        // (newest first; the same time, by name, so the list doesn't shuffle)
        apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        out.push(json!({
            "res": res, "what": what,
            "apps": apps.iter().map(|(app, last, times)| json!({"app": app, "last": last, "times": (*times).max(1)})).collect::<Vec<_>>(),
        }));
    }
    Value::Array(out)
}

// ── The file ─────────────────────────────────────────────────────────────

/// One writer at a time (the writes run on threads)
static LOCK: Mutex<()> = Mutex::new(());

pub fn path() -> PathBuf {
    tessera_core::util::state_dir().join("privacy-log.jsonl")
}

/// The file opened as only you may read it, never through a link (another
/// program's link there would have us write the history elsewhere)
fn open(p: &Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    let f = o.open(p)?;
    // (made before it was private, or by hand: made so)
    if f.metadata()?.permissions().mode() & 0o077 != 0 {
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(f)
}

fn read(p: &Path) -> String {
    // (O_NOFOLLOW here too: a link put there is read as nothing)
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(p);
    let mut s = String::new();
    if let Ok(mut f) = f {
        let _ = std::io::Read::read_to_string(&mut f, &mut s);
    }
    s
}

/// The file rewritten with what's kept (through a private file beside it)
fn rewrite(p: &Path, kept: &[Entry]) -> std::io::Result<()> {
    let tmp = p.with_extension("jsonl.tmp");
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = open(&tmp, false)?;
        let mut text = String::new();
        for e in kept {
            text.push_str(&e.line());
            text.push('\n');
        }
        f.write_all(text.as_bytes())?;
    }
    std::fs::rename(&tmp, p)
}

/// The lines added; compacted when it's grown too big
pub fn append(p: &Path, entries: &[Entry], now: i64) -> std::io::Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    {
        let mut f = open(p, true)?;
        let mut text = String::new();
        for e in entries {
            text.push_str(&e.line());
            text.push('\n');
        }
        f.write_all(text.as_bytes())?;
    }
    if std::fs::symlink_metadata(p).map(|m| m.len()).unwrap_or(0) > MAX_BYTES {
        rewrite(p, &compact(parse(&read(p)), now))?;
    }
    Ok(())
}

/// The last 7 days, read (and the file compacted when it had older lines)
pub fn load(p: &Path, now: i64) -> Vec<Entry> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let text = read(p);
    let all = parse(&text);
    let kept = compact(all.clone(), now);
    if kept.len() != text.lines().count() && p.exists() {
        let _ = rewrite(p, &kept);
    }
    kept
}

/// Clear history: the file is gone
pub fn clear(p: &Path) {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(p);
    let _ = std::fs::remove_file(p.with_extension("jsonl.tmp"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn changes_are_who_came_and_who_went() {
        assert_eq!(changes(&v(&[]), &v(&["Zoom"])), (v(&["Zoom"]), v(&[])));
        assert_eq!(changes(&v(&["Zoom", "Firefox"]), &v(&["Firefox", "Firefox", "Obs"])), (v(&["Obs"]), v(&["Zoom"])));
        assert_eq!(changes(&v(&["A"]), &v(&["A"])), (v(&[]), v(&[])));
    }

    #[test]
    fn lines_round_trip_and_junk_is_passed_over() {
        let e = Entry::new(1000, "mic", "Discord", true);
        let text = format!("{}\n{{\"t\":5,\"res\":\"mic\"\ngarbage\n{}\n{}\n{}\n", e.line(), Entry::new(2000, "camera", "Zoom", false).line(), r#"{"t":3,"res":"keyboard","app":"x","ev":"start"}"#, r#"{"t":3,"res":"mic","app":"","ev":"start"}"#);
        assert_eq!(parse(&text), vec![e, Entry::new(2000, "camera", "Zoom", false)]);
    }

    #[test]
    fn compaction_keeps_seven_days_and_a_bounded_count() {
        let now = 100 * 24 * 3600 * 1000;
        let old = Entry::new(now - KEEP_MS - 1, "mic", "Old", true);
        let fresh = Entry::new(now - 1000, "mic", "New", true);
        let future = Entry::new(now + 3_600_000, "mic", "Future", true);
        assert_eq!(compact(vec![fresh.clone(), old, future], now), vec![fresh]);
        let many: Vec<Entry> = (0..MAX_LINES as i64 + 10).map(|i| Entry::new(now - 100_000 + i, "mic", "A", i % 2 == 0)).collect();
        let kept = compact(many, now);
        assert_eq!(kept.len(), MAX_LINES);
        // (the newest are the ones kept)
        assert_eq!(kept.last().unwrap().t, now - 100_000 + MAX_LINES as i64 + 9);
        assert_eq!(kept[0].t, now - 100_000 + 10);
    }

    #[test]
    fn recent_lists_apps_per_resource_newest_first() {
        let now = 50 * 24 * 3600 * 1000;
        let es = vec![
            Entry::new(now - 9000, "mic", "Discord", true),
            Entry::new(now - 8000, "mic", "Discord", false),
            Entry::new(now - 7000, "mic", "Zoom", true),
            Entry::new(now - 6000, "mic", "Zoom", false),
            Entry::new(now - 5000, "mic", "Discord", true),
            Entry::new(now - 4000, "mic", "Discord", false),
            Entry::new(now - 3000, "camera", "Zoom", true),
            Entry::new(now - KEEP_MS - 5, "location", "Maps", true),
        ];
        let r = recent(&es, now, &[]);
        // (camera before microphone, as Settings lists them; no location: too old)
        assert_eq!(r.as_array().unwrap().len(), 2);
        assert_eq!(r[0]["res"], "camera");
        assert_eq!(r[1]["what"], "Microphone");
        assert_eq!(r[1]["apps"][0]["app"], "Discord");
        assert_eq!(r[1]["apps"][0]["last"], now - 4000);
        assert_eq!(r[1]["apps"][0]["times"], 2);
        assert_eq!(r[1]["apps"][1]["app"], "Zoom");
        // an app using it now is the most recent
        let r = recent(&es, now, &[("mic", v(&["Zoom"])), ("location", v(&["Weather"]))]);
        assert_eq!(r[1]["apps"][0]["app"], "Zoom");
        assert_eq!(r[1]["apps"][0]["last"], now);
        assert_eq!(r[2]["res"], "location");
        assert_eq!(r[2]["apps"][0]["app"], "Weather");
        assert_eq!(recent(&[], now, &[]), json!([]));
    }

    #[test]
    fn the_file_is_private_compacted_and_cleared() {
        let dir = std::env::temp_dir().join(format!("tessera-privacy-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("privacy-log.jsonl");
        let now = 60 * 24 * 3600 * 1000;
        append(&p, &[Entry::new(now - KEEP_MS - 10, "mic", "Old", true), Entry::new(now - 10, "camera", "Zoom", true)], now).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // (a file someone made readable is made private again on the next write)
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        append(&p, &[Entry::new(now - 5, "camera", "Zoom", false)], now).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // loading drops what's too old, from the file too
        assert_eq!(load(&p, now).len(), 2);
        assert_eq!(parse(&std::fs::read_to_string(&p).unwrap()).len(), 2);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // past MAX_BYTES, a write compacts it
        let big: Vec<Entry> = (0..MAX_LINES as i64 * 2).map(|i| Entry::new(now - 1_000_000 + i, "mic", "A rather long application name", i % 2 == 0)).collect();
        append(&p, &big, now).unwrap();
        assert!(parse(&std::fs::read_to_string(&p).unwrap()).len() <= MAX_LINES);
        // a link put in its place is never written through
        clear(&p);
        assert!(!p.exists());
        let target = dir.join("elsewhere");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, &p).unwrap();
        assert!(append(&p, &[Entry::new(now, "mic", "A", true)], now).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
