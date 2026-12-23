//! Tessera's settings as they were (Settings → Software Update → Snapshots,
//! "Tessera settings"): whenever Tessera changes config.json (cfgfile's one
//! write, `edit`), the settings as they were just before are kept as a copy
//! in ~/.local/state/tessera/settings-history/: at most one every 10 minutes
//! (a slider dragged for a minute is one change, not sixty), sooner when the
//! change is a big one (many settings at once: an import, a restore, a
//! look switched), never twice the same. The last 20 are kept.
//!
//! Your files alone: the folder 0700, each copy 0600 (the settings can hold
//! names, places, keys).
//!
//! Restore writes a copy back through cfgfile (the same lock and whole-file
//! write as any setting), after keeping the settings as they are now as a
//! copy of their own, which is what Undo restores.

use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// How many copies are kept
pub const KEEP: usize = 20;
/// A copy at most this often (seconds)…
pub const GAP_SECS: i64 = 600;
/// …unless at least this many settings changed at once
pub const BIG: usize = 8;

/// One copy kept
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    /// its file's name without ".json" (seconds since the epoch, "-2" for a second one that second)
    pub id: String,
    /// when it was kept (seconds since the epoch)
    pub at: i64,
}

/// Where the copies are
pub fn dir() -> PathBuf {
    crate::util::state_dir().join("settings-history")
}

/// Does this write of the settings keep a copy? Only Tessera's real
/// config.json, never a test's file
pub fn follows(path: &Path) -> bool {
    !cfg!(test) && path == crate::theme::config_path()
}

/// cfgfile's hook: the settings were `old` and are now `new`
pub fn note(old: &Map<String, Value>, new: &Map<String, Value>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    if let Err(e) = note_at(&dir(), old, new, now) {
        eprintln!("tessera-ui: can't keep the settings' history: {e}");
    }
}

/// The settings paths ("dock.iconSize") whose values differ between two
/// objects (a section added or taken out counts each setting in it)
pub fn changed_paths(a: &Map<String, Value>, b: &Map<String, Value>) -> Vec<String> {
    fn walk(prefix: &str, a: Option<&Value>, b: Option<&Value>, out: &mut Vec<String>) {
        match (a, b) {
            (Some(Value::Object(x)), Some(Value::Object(y))) => {
                let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
                keys.sort();
                keys.dedup();
                for k in keys {
                    let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                    walk(&p, x.get(k), y.get(k), out);
                }
            }
            (Some(Value::Object(x)), None) | (None, Some(Value::Object(x))) => {
                for (k, v) in x {
                    let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                    walk(&p, Some(v), None, out);
                }
                if x.is_empty() {
                    out.push(prefix.to_string());
                }
            }
            (x, y) if x != y => out.push(prefix.to_string()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let (a, b) = (Value::Object(a.clone()), Value::Object(b.clone()));
    walk("", Some(&a), Some(&b), &mut out);
    out.sort();
    out
}

/// The sections (config.json's top-level keys) two objects differ in
pub fn changed_sections(a: &Map<String, Value>, b: &Map<String, Value>) -> Vec<String> {
    let mut out: Vec<String> = changed_paths(a, b).into_iter().map(|p| p.split('.').next().unwrap_or("").to_string()).filter(|s| !s.is_empty()).collect();
    out.dedup();
    out
}

/// Whether a change from `old` to `new` keeps a copy of `old` now: none
/// when nothing changed; one when the newest copy is 10 minutes old or
/// more, or the change is big; never the same settings as the newest copy
pub fn note_at(dir: &Path, old: &Map<String, Value>, new: &Map<String, Value>, now: i64) -> std::io::Result<Option<String>> {
    let changed = changed_paths(old, new).len();
    if changed == 0 {
        return Ok(None);
    }
    if let Some(newest) = list_at(dir).first() {
        if now - newest.at < GAP_SECS && changed < BIG {
            return Ok(None);
        }
    }
    keep_at(dir, old, now)
}

/// Keep `m` as a copy now, whatever the time since the last (a restore's
/// "before"): its id, or None when the newest copy already is that
pub fn keep_at(dir: &Path, m: &Map<String, Value>, now: i64) -> std::io::Result<Option<String>> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(newest) = list_at(dir).first() {
        if read_at(dir, &newest.id).as_ref() == Some(m) {
            return Ok(None);
        }
    }
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let text = crate::cfgfile::config_text(&Value::Object(m.clone()));
    let mut n = 1;
    loop {
        let id = if n == 1 { now.to_string() } else { format!("{now}-{n}") };
        let path = dir.join(format!("{id}.json"));
        // (0600 from the first byte; a name never taken twice)
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text.as_bytes()).and_then(|_| f.sync_all()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                prune(dir);
                return Ok(Some(id));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// A copy's name as an id: digits, then perhaps "-" and digits
fn id_ok(id: &str) -> bool {
    let (secs, more) = id.split_once('-').unwrap_or((id, ""));
    !secs.is_empty() && secs.len() <= 12 && secs.bytes().all(|c| c.is_ascii_digit()) && (more.is_empty() || (more.len() <= 3 && more.bytes().all(|c| c.is_ascii_digit())))
}

/// The copies, newest first
pub fn list_at(dir: &Path) -> Vec<Kept> {
    let mut out: Vec<(i64, u32, Kept)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".json")?.to_string();
            if !id_ok(&id) {
                return None;
            }
            let (secs, more) = id.split_once('-').unwrap_or((&id, "1"));
            let at = secs.parse().ok()?;
            let nth = more.parse().unwrap_or(1);
            Some((at, nth, Kept { id, at }))
        })
        .collect();
    out.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
    out.into_iter().map(|x| x.2).collect()
}

/// A copy's settings (None: no such copy, or not a JSON object)
pub fn read_at(dir: &Path, id: &str) -> Option<Map<String, Value>> {
    if !id_ok(id) {
        return None;
    }
    match crate::cfgfile::read(&dir.join(format!("{id}.json"))) {
        crate::cfgfile::Read::Fine(m) => Some(m),
        _ => None,
    }
}

/// The newest copy with settings in it, and when it was kept (cfgfile: the
/// file was lost)
pub fn newest() -> Option<(i64, Map<String, Value>)> {
    let d = dir();
    list_at(&d).iter().find_map(|k| read_at(&d, &k.id).filter(|m| !m.is_empty()).map(|m| (k.at, m)))
}

/// Only the newest KEEP
fn prune(dir: &Path) {
    for c in list_at(dir).iter().skip(KEEP) {
        let _ = std::fs::remove_file(dir.join(format!("{}.json", c.id)));
    }
}

/// Put copy `id` back as the settings at `config` (cfgfile's edit, its lock
/// and whole write). With `keep_current`, the settings as they are first
/// kept as a copy: its id comes back, for Undo (None when it was already
/// the newest copy: then that one is the Undo)
pub fn restore_at(dir: &Path, config: &Path, id: &str, keep_current: bool, now: i64) -> Result<Option<String>, String> {
    let Some(copy) = read_at(dir, id) else { return Err("That copy isn't there any more.".into()) };
    let mut before = None;
    if keep_current {
        let current = match crate::cfgfile::read(config) {
            crate::cfgfile::Read::Fine(m) => m,
            crate::cfgfile::Read::Missing => Map::new(),
            _ => return Err("Your settings file can't be read now, so it wasn't replaced.".into()),
        };
        before = match keep_at(dir, &current, now) {
            Ok(Some(id)) => Some(id),
            // (the newest copy already is the settings now)
            Ok(None) => list_at(dir).first().map(|c| c.id.clone()),
            Err(e) => return Err(format!("Your settings now couldn't be kept first ({e}), so nothing changed.")),
        };
    }
    crate::cfgfile::edit_config_at(config, move |m| {
        if *m == copy {
            return false;
        }
        *m = copy;
        true
    })
    .map_err(|e| format!("The settings couldn't be written ({e})."))?;
    Ok(before)
}

/// `restore_at` on Tessera's own settings
pub fn restore(id: &str, keep_current: bool) -> Result<Option<String>, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    restore_at(&dir(), &crate::theme::config_path(), id, keep_current, now)
}

/// The copies for the page, newest first: each with the sections changed
/// after it (against the next newer copy, the newest against `current`)
/// and how many settings
pub fn entries_at(dir: &Path, current: &Map<String, Value>) -> Vec<(Kept, Vec<String>, usize)> {
    let copies = list_at(dir);
    let mut newer: Option<Map<String, Value>> = Some(current.clone());
    let mut out = Vec::new();
    for c in copies {
        let Some(m) = read_at(dir, &c.id) else { continue };
        let (sections, n) = match &newer {
            Some(nw) => (changed_sections(&m, nw), changed_paths(&m, nw).len()),
            None => (vec![], 0),
        };
        out.push((c, sections, n));
        newer = Some(m);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => Map::new(),
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tessera-hist-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn what_changed() {
        let a = obj(json!({"dock": {"iconSize": 48, "hide": false}, "bar": {"clock": true}}));
        let b = obj(json!({"dock": {"iconSize": 56, "hide": false}, "look": {"style": "glass", "accent": "blue"}}));
        assert_eq!(changed_paths(&a, &b), vec!["bar.clock", "dock.iconSize", "look.accent", "look.style"]);
        assert_eq!(changed_sections(&a, &b), vec!["bar", "dock", "look"]);
        assert!(changed_paths(&a, &a).is_empty());
    }

    #[test]
    fn one_copy_per_ten_minutes_unless_the_change_is_big() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("throttle");
        let a = obj(json!({"dock": {"iconSize": 48}}));
        let b = obj(json!({"dock": {"iconSize": 50}}));
        let c = obj(json!({"dock": {"iconSize": 52}}));
        // nothing changed: nothing kept
        assert_eq!(note_at(&d, &a, &a, 1000).unwrap(), None);
        // the first change keeps the settings before it
        assert_eq!(note_at(&d, &a, &b, 1000).unwrap().as_deref(), Some("1000"));
        assert_eq!(read_at(&d, "1000").unwrap(), a);
        // a minute on: not again
        assert_eq!(note_at(&d, &b, &c, 1060).unwrap(), None);
        // ten minutes on: again
        assert_eq!(note_at(&d, &b, &c, 1000 + GAP_SECS).unwrap().as_deref(), Some("1600"));
        // a big change keeps one at once
        let mut big = c.clone();
        for i in 0..BIG {
            big.insert(format!("s{i}"), json!(i));
        }
        assert!(note_at(&d, &c, &big, 1601).unwrap().is_some());
        // private
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(d.join("1000.json")).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_same_settings_are_never_kept_twice_and_a_second_in_one_second_gets_a_number() {
        let d = tmp("dedupe");
        let a = obj(json!({"x": 1}));
        let b = obj(json!({"x": 2}));
        assert_eq!(keep_at(&d, &a, 50).unwrap().as_deref(), Some("50"));
        assert_eq!(keep_at(&d, &a, 51).unwrap(), None);
        assert_eq!(keep_at(&d, &b, 50).unwrap().as_deref(), Some("50-2"));
        assert_eq!(list_at(&d).iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["50-2", "50"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_the_newest_twenty_are_kept() {
        let d = tmp("rotate");
        for i in 0..(KEEP as i64 + 5) {
            keep_at(&d, &obj(json!({"n": i})), 100 + i).unwrap();
        }
        let l = list_at(&d);
        assert_eq!(l.len(), KEEP);
        assert_eq!(l[0].at, 100 + KEEP as i64 + 4);
        assert_eq!(l.last().unwrap().at, 105);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn odd_names_are_never_read() {
        let d = tmp("names");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("notes.json"), "{}").unwrap();
        assert!(list_at(&d).is_empty());
        assert!(read_at(&d, "../x").is_none());
        assert!(read_at(&d, "1-2-3").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn restore_keeps_the_settings_now_first_and_undo_puts_them_back() {
        let d = tmp("restore");
        let cfg_dir = tmp("restore-cfg");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let cfg = cfg_dir.join("config.json");
        let old = obj(json!({"dock": {"iconSize": 40}}));
        let now = obj(json!({"dock": {"iconSize": 64}, "bar": {"clock": false}}));
        std::fs::write(&cfg, crate::cfgfile::config_text(&Value::Object(now.clone()))).unwrap();
        keep_at(&d, &old, 10).unwrap();
        let before = restore_at(&d, &cfg, "10", true, 20).unwrap().expect("the settings now kept");
        assert_eq!(before, "20");
        assert_eq!(crate::cfgfile::read_object(&cfg), old);
        // Undo: the copy kept just before, back, without another copy
        assert_eq!(restore_at(&d, &cfg, &before, false, 30).unwrap(), None);
        assert_eq!(crate::cfgfile::read_object(&cfg), now);
        assert_eq!(list_at(&d).len(), 2);
        // a copy that's gone
        assert!(restore_at(&d, &cfg, "999", true, 40).is_err());
        // what changed after each copy, for the page
        let e = entries_at(&d, &now);
        assert_eq!(e[0].0.id, "20");
        assert!(e[0].1.is_empty());
        assert_eq!(e[1].1, vec!["bar", "dock"]);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&cfg_dir);
    }
}
