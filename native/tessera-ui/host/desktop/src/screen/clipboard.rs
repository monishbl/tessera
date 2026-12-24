//! The clipboard's write side (shell/services/Clipboard.qml). The history
//! itself is read by core (services/clipboard.rs: cliphist's list, previews,
//! the pins and times files); what only the shell did is here:
//!   * `clipboard.refresh`, `.pin`, `.unpin` (the panel's calls);
//!   * stamping when each entry was copied (clip-times.json beside state.json:
//!     a thread watches cliphist's database, stamps ids not seen before with
//!     now, all as "from before" on the very first run, forgets dropped ones);
//!   * pins in state.json's `clipPins`, pinned pictures copied to clip-pins/;
//!   * copy / paste / remove / clear / copyText, for Search, Live Text and
//!     Dictation (pub fns).

use super::util;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use tessera_core::host::{Host, Service};
use tessera_core::services::clipboard as cb;

pub fn pin_dir() -> PathBuf {
    tessera_core::util::state_dir().join("clip-pins")
}

fn db() -> String {
    cb::db_path()
}

/// What the shell shows and stamps: the newest 200 (as the QML keeps)
const SHOWN: usize = 200;

/// cliphist's list, newest first: (id, its preview)
fn list_rows(db: &str) -> Vec<(String, String)> {
    let out = Command::new("cliphist").args(["-db-path", db, "list"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('\t').map(|(id, t)| (id.to_string(), t.to_string()))).collect()
}

/// Settings → Privacy & Security → Clipboard history: what was copied longer
/// ago than this many ms goes (0: kept, the default)
pub fn keep_ms(cfg: &Value) -> i64 {
    cfg["clipboard"]["keepHours"].as_f64().unwrap_or(0.0).max(0.0) as i64 * 3_600_000
}

/// The entries whose time is up. Never a pinned one. One past the 200 stamped
/// is older than those: gone with the oldest of them.
pub fn expired(rows: &[(String, String)], stamps: &HashMap<String, i64>, pins: &[cb::Pin], keep: i64, now: i64) -> Vec<String> {
    if keep <= 0 {
        return Vec::new();
    }
    let mut at = now;
    rows.iter()
        .filter(|(id, text)| {
            at = stamps.get(id).copied().filter(|t| *t > 0).unwrap_or(at);
            let pinned = pins.iter().any(|p| p.source.as_deref() == Some(id.as_str())) || cb::is_pinned(&cb::Entry { id: id.clone(), text: text.clone(), image: None }, pins);
            now - at > keep && !pinned
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// Drop these from cliphist, and their decoded pictures
fn forget(db: &str, ids: &[String]) {
    use std::io::Write;
    let Ok(mut c) = Command::new("cliphist").args(["-db-path", db, "delete"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return };
    if let Some(mut i) = c.stdin.take() {
        let _ = i.write_all(ids.iter().map(|id| format!("{id}\t\n")).collect::<String>().as_bytes());
    }
    let _ = c.wait();
    for f in std::fs::read_dir(cb::preview_dir()).into_iter().flatten().flatten() {
        if f.path().file_stem().and_then(|s| s.to_str()).is_some_and(|s| ids.iter().any(|i| i == s)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

fn stamps_path() -> PathBuf {
    tessera_core::util::state_dir().join("clip-times.json")
}

/// Clipboard.stampRows: stamp the ids not seen before, forget the dropped;
/// true when the file changed
pub fn stamp_rows(stamps: &mut HashMap<String, i64>, existed: &mut bool, ids: &[String], now: i64) -> bool {
    let fresh = !*existed && stamps.is_empty();
    let mut next = HashMap::new();
    let mut changed = false;
    for id in ids {
        match stamps.get(id) {
            Some(t) => {
                next.insert(id.clone(), *t);
            }
            None => {
                next.insert(id.clone(), if fresh { 0 } else { now });
                changed = true;
            }
        }
    }
    if changed || next.len() != stamps.len() {
        *stamps = next;
        *existed = true;
        return true;
    }
    false
}

/// The watcher thread: lists when the database was written (told `false`, by
/// core's watch on it) or when asked (`true`). It looked at the file's time
/// every 600 ms for as long as the shell ran, until 24 Dec; the slow look
/// left is for a session with no inotify watch to be had.
fn watch(ask: mpsc::Receiver<bool>) {
    let db = db();
    let (mut stamps, mut existed): (HashMap<String, i64>, bool) = match std::fs::read_to_string(stamps_path()) {
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(v) => (v.as_object().into_iter().flatten().filter_map(|(k, t)| Some((k.clone(), t.as_f64()? as i64))).collect(), true),
            Err(_) => (HashMap::new(), false),
        },
        Err(_) => (HashMap::new(), false),
    };
    let mut seen = None;
    let mut first = true;
    let (mut kept, mut kept_for): (Vec<i64>, i64) = (Vec::new(), 0);
    loop {
        // (the first listing at once)
        let mut asked = false;
        if !first {
            match ask.recv_timeout(Duration::from_secs(60)) {
                Ok(a) => asked = a,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        // (a copy is a burst of writes: one look for them all)
        while let Ok(a) = ask.try_recv() {
            asked |= a;
        }
        let m = std::fs::metadata(&db).and_then(|m| m.modified()).ok();
        // (with a time limit, looked at by the clock too: something copied
        // before a long quiet spell goes on time)
        let keep = keep_ms(&tessera_core::cfgfile::config_value());
        let due = keep > 0 && {
            let now = tessera_core::util::now_ms();
            stamps.values().any(|t| *t > 0 && now - *t > keep && !kept.contains(t)) || (keep != kept_for && !first)
        };
        if !(asked || first || m != seen || due) {
            continue;
        }
        kept_for = keep;
        first = false;
        seen = m;
        if !util::has("cliphist") {
            continue;
        }
        std::thread::sleep(Duration::from_millis(if asked { 0 } else { 300 }));
        let mut rows = list_rows(&db);
        let now = tessera_core::util::now_ms();
        let ids: Vec<String> = rows.iter().take(SHOWN).map(|(id, _)| id.clone()).collect();
        let mut changed = stamp_rows(&mut stamps, &mut existed, &ids, now);
        if keep > 0 {
            // (copied before the shell kept times: counted from now)
            for t in stamps.values_mut().filter(|t| **t == 0) {
                *t = now;
                changed = true;
            }
            let gone = expired(&rows, &stamps, &cb::parse_pins(&json!({"clipPins": pins()}).to_string()), keep, now);
            if !gone.is_empty() {
                forget(&db, &gone);
                rows.retain(|(id, _)| !gone.contains(id));
                stamps.retain(|id, _| !gone.contains(id));
                changed = true;
                seen = std::fs::metadata(&db).and_then(|m| m.modified()).ok();
            }
            // (what is past its time and stays is pinned: not a reason to look again)
            kept = stamps.values().filter(|t| now - **t > keep).copied().collect();
        }
        if changed {
            let j: serde_json::Map<String, Value> = stamps.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let _ = tessera_core::util::write_atomic(&stamps_path(), Value::Object(j).to_string().as_bytes());
            // (core reads the times: once more, now they're in)
            cb::refresh();
        }
    }
}

// ── Copy and paste (pub: Search, Live Text, Dictation) ──────────────────

/// The command line that copies an item (history row by id, or a pin by
/// image/text). plain: text only. A text goes in through wl-copy's input
/// (on its command line, one starting with "-" was read as wl-copy's options
/// and nothing was copied), a
/// pinned picture with its type said (guessing it needs xdg-mime)
fn copy_argv(id: Option<&str>, image: Option<&str>, text: &str, plain: bool, db: &str) -> Vec<String> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match (id, image) {
        (Some(id), None) => v(&["sh", "-c", &format!("cliphist -db-path \"$2\" decode \"$1\" | wl-copy{}", if plain { " --type text/plain" } else { "" }), "sh", id, db]),
        (Some(id), Some(_)) => v(&["sh", "-c", "cliphist -db-path \"$2\" decode \"$1\" | wl-copy", "sh", id, db]),
        (None, Some(img)) => match image_type(img) {
            Some(t) => v(&["sh", "-c", "wl-copy --type \"$2\" < \"$1\"", "sh", img, t]),
            None => v(&["sh", "-c", "wl-copy < \"$1\"", "sh", img]),
        },
        (None, None) => v(&["sh", "-c", "printf %s \"$1\" | wl-copy --type text/plain", "sh", text]),
    }
}

/// A picture's type by its name ("a.png": image/png); None: unknown
pub fn image_type(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// Copy an item (history row by id, or a pin by image/text). plain: text only
pub fn copy(id: Option<&str>, image: Option<&str>, text: &str, plain: bool) {
    let argv = copy_argv(id, image, text, plain, &db());
    let a: Vec<&str> = argv.iter().map(String::as_str).collect();
    util::detached(&a);
}

/// Copy, then paste into the window that had focus before the panel opened
/// (Ctrl+V; terminals Ctrl+Shift+V) after the panel releases the keyboard
/// and once the copy is done (a picture decoded from the history could take
/// longer than the 180 ms, and the paste put in what was there before)
pub fn paste(h: &mut Host, id: Option<&str>, image: Option<&str>, text: &str, plain: bool) {
    let argv = copy_argv(id, image, text, plain, &db());
    let class = h.st.shell.get::<tessera_core::services::clients::Windows>().and_then(|w| w.active_client()).map(|c| c.class.to_lowercase()).unwrap_or_default();
    std::thread::spawn(move || {
        let asked = std::time::Instant::now();
        let copied = Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        if !copied {
            eprintln!("tessera-ui: clipboard: the copy didn't work, so nothing is pasted");
            return;
        }
        std::thread::sleep(Duration::from_millis(180).saturating_sub(asked.elapsed()));
        tessera_core::util::paste_shortcut(&class);
    });
}

pub fn remove(id: &str, text: &str, image: Option<&str>) {
    util::detached(&["sh", "-c", "printf '%s\\t%s\\n' \"$1\" \"$2\" | cliphist -db-path \"$3\" delete", "sh", id, text, &db()]);
    if let Some(i) = image {
        util::detached(&["rm", "-f", "--", i]);
    }
    cb::refresh();
}

pub fn clear() {
    util::detached(&["cliphist", "-db-path", &db(), "wipe"]);
    util::detached(&["sh", "-c", "rm -f -- \"$1\"/*", "sh", &cb::preview_dir().to_string_lossy()]);
    cb::refresh();
}

// ── Pins ─────────────────────────────────────────────────────────────────

fn pins() -> Vec<Value> {
    util::state_get("clipPins").as_array().cloned().unwrap_or_default()
}

/// (by the history entry it came from too: the panel's quick re-toggle sends
/// the history preview's path, not the pinned copy's)
fn pin_matches(x: &Value, p: &Value) -> bool {
    x == p
        || (x["text"].is_string() && x["text"] == p["text"])
        || (x["image"].as_str().is_some_and(|s| !s.is_empty()) && x["image"] == p["image"])
        || (x["source"].as_str().is_some_and(|s| !s.is_empty()) && x["source"] == p["source"])
}

/// A pinned picture's own copy (clip-pins/), the one kind unpin deletes:
/// never a history preview or any other path a caller sends
fn in_pin_dir(path: &str, dir: &std::path::Path) -> bool {
    let p = std::path::Path::new(path);
    p.parent() == Some(dir) && !p.components().any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Clipboard.unpin: the stored pins that match go, and only their own
/// copies (in clip-pins/) are deleted
pub fn unpin(p: &Value) {
    let (gone, keep): (Vec<Value>, Vec<Value>) = pins().into_iter().partition(|x| pin_matches(x, p));
    util::state_set("clipPins", Value::Array(keep));
    let dir = pin_dir();
    for x in &gone {
        if let Some(i) = x["image"].as_str().filter(|i| in_pin_dir(i, &dir)) {
            util::detached(&["rm", "-f", "--", i]);
        }
    }
    cb::refresh();
}

/// Message from the decode thread: a text to pin in full
struct PinText(String);

/// Message from the copy thread: a picture's pinned copy is ready (its path,
/// the history id it came from)
struct PinImage(String, String);

/// `umask 077; mkdir -p dir && cp src dest`, without a shell: the folder
/// 0700, the copy 0600
fn copy_private(dir: &std::path::Path, src: &str, dest: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::copy(src, dest)?;
    std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o600))
}

/// A history entry decoded into `dest` (its folder there already), 0600
fn decode_private(db: &str, id: &str, dest: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let out = Command::new("cliphist").args(["-db-path", db, "decode", id]).stdin(Stdio::null()).stderr(Stdio::null()).output()?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(dest)?.write_all(&out.stdout)
}

pub struct ClipboardSvc {
    ask: Option<mpsc::Sender<bool>>,
}

impl ClipboardSvc {
    pub fn new() -> Self {
        Self { ask: None }
    }

    fn pin(&mut self, h: &mut Host, item: &Value) {
        let id = item["id"].as_str().map(String::from).or_else(|| item["id"].as_i64().map(|n| n.to_string())).unwrap_or_default();
        if id.is_empty() {
            return;
        }
        let text = item["text"].as_str().unwrap_or("").to_string();
        let image = item["image"].as_str().unwrap_or("").to_string();
        let entry = cb::Entry { id: id.clone(), text: text.clone(), image: (!image.is_empty()).then(|| PathBuf::from(&image)) };
        let cur: Vec<cb::Pin> = cb::parse_pins(&json!({"clipPins": pins()}).to_string());
        if cb::is_pinned(&entry, &cur) {
            return;
        }
        if !image.is_empty() {
            let ext = image.rsplit('.').next().unwrap_or("png").to_string();
            let dest = format!("{}/{}.{}", pin_dir().display(), tessera_core::util::now_ms(), ext);
            let dir = pin_dir();
            // (the copy first, off the loop: the pin points at it once it's there)
            let send = h.sender("Clipboard");
            let db = db();
            std::thread::spawn(move || {
                // (its preview's file may be gone, over their limit: decoded again)
                if copy_private(&dir, &image, &dest).is_ok() || decode_private(&db, &id, &dest).is_ok() {
                    send(Box::new(PinImage(dest, id)));
                }
            });
        } else {
            // cliphist list truncates long text; pin the full entry
            let send = h.sender("Clipboard");
            let db = db();
            std::thread::spawn(move || {
                let out = Command::new("cliphist").args(["-db-path", &db, "decode", &id]).stdin(Stdio::null()).stderr(Stdio::null()).output();
                if let Ok(o) = out {
                    let t = String::from_utf8_lossy(&o.stdout).into_owned();
                    if !t.is_empty() {
                        send(Box::new(PinText(t)));
                    }
                }
            });
        }
    }
}

impl Default for ClipboardSvc {
    fn default() -> Self {
        Self::new()
    }
}

impl Service for ClipboardSvc {
    fn name(&self) -> &'static str {
        "Clipboard"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["clipboard"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("clipboard");
        h.st.shell.want("clients");
        let (tx, rx) = mpsc::channel();
        let written = tx.clone();
        cb::watch_db(&db(), move || written.send(false).is_ok());
        self.ask = Some(tx);
        std::thread::spawn(move || watch(rx));
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call {
            "clipboard.refresh" => {
                // (it stamps new entries with when they came)
                cb::refresh();
                if let Some(a) = &self.ask {
                    let _ = a.send(true);
                }
            }
            "clipboard.pin" if args[0]["id"].is_string() || args[0]["id"].is_number() => self.pin(h, &args[0]),
            "clipboard.unpin" if args[0].is_object() => unpin(&args[0]),
            _ => {}
        }
    }
    fn message(&mut self, _h: &mut Host, msg: Box<dyn std::any::Any + Send>) {
        let msg = match msg.downcast::<PinImage>() {
            Ok(p) => {
                let PinImage(dest, source) = *p;
                let mut next = vec![json!({"image": dest, "source": source})];
                next.extend(pins());
                util::state_set("clipPins", Value::Array(next));
                cb::refresh();
                return;
            }
            Err(m) => m,
        };
        if let Ok(p) = msg.downcast::<PinText>() {
            let mut next = vec![json!({"text": p.0})];
            next.extend(pins());
            util::state_set("clipPins", Value::Array(next));
            cb::refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_keep_text_off_the_options_and_say_picture_types() {
        // a text starting with "-" (an OCR'd list) is wl-copy's input, never an option
        let t = copy_argv(None, None, "- one\n- two", false, "/db");
        assert_eq!(t, vec!["sh", "-c", "printf %s \"$1\" | wl-copy --type text/plain", "sh", "- one\n- two"]);
        let p = copy_argv(None, Some("/s/clip-pins/1.png"), "", false, "/db");
        assert_eq!(p, vec!["sh", "-c", "wl-copy --type \"$2\" < \"$1\"", "sh", "/s/clip-pins/1.png", "image/png"]);
        assert_eq!(copy_argv(None, Some("/s/x"), "", false, "/db")[2], "wl-copy < \"$1\"");
        let h = copy_argv(Some("7"), None, "", true, "/db");
        assert!(h[2].ends_with("| wl-copy --type text/plain") && h[4] == "7" && h[5] == "/db");
    }

    #[test]
    fn first_run_is_from_before_then_new_entries_get_now() {
        let (mut s, mut existed) = (HashMap::new(), false);
        let ids = vec!["2".to_string(), "1".to_string()];
        assert!(stamp_rows(&mut s, &mut existed, &ids, 1000));
        assert_eq!(s["1"], 0);
        let ids = vec!["3".to_string(), "2".to_string()];
        assert!(stamp_rows(&mut s, &mut existed, &ids, 2000));
        assert_eq!((s["3"], s.contains_key("1")), (2000, false));
        assert!(!stamp_rows(&mut s, &mut existed, &ids, 3000));
    }

    #[test]
    fn old_copies_go_but_never_pinned_ones() {
        let row = |id: &str, t: &str| (id.to_string(), t.to_string());
        let rows = [row("5", "new"), row("4", "a password"), row("3", "pinned  text"), row("2", "[[ binary data 12 KiB png 6x4 ]]"), row("1", "past the 200")];
        let stamps: HashMap<String, i64> = [("5", 9_000), ("4", 1_000), ("3", 1_000), ("2", 900)].map(|(k, v)| (k.to_string(), v)).into();
        let pin = |text: Option<&str>, source: Option<&str>| cb::Pin { text: text.map(String::from), image: source.map(|_| "/p/1.png".into()), source: source.map(String::from) };
        assert_eq!(expired(&rows, &stamps, &[], 5_000, 10_000), ["4", "3", "2", "1"]);
        assert_eq!(expired(&rows, &stamps, &[pin(Some("pinned text"), None), pin(None, Some("2"))], 5_000, 10_000), ["4", "1"]);
        // off, the default; and nothing old yet
        assert!(expired(&rows, &stamps, &[], 0, 10_000).is_empty());
        assert!(expired(&rows, &stamps, &[], 20_000, 10_000).is_empty());
        assert_eq!((keep_ms(&json!({})), keep_ms(&json!({"clipboard": {"keepHours": 24}}))), (0, 86_400_000));
    }

    #[test]
    fn unpin_finds_the_pin_by_its_source_and_deletes_only_its_own_copies() {
        let stored = json!({"image": "/s/clip-pins/1.png", "source": "42"});
        // (the panel's optimistic pin: the history preview's path, same source)
        let quick = json!({"image": "/c/tessera-clip/42.png", "source": "42"});
        assert!(pin_matches(&stored, &quick));
        assert!(!pin_matches(&json!({"text": "hi"}), &quick));
        let dir = std::path::Path::new("/s/clip-pins");
        assert!(in_pin_dir("/s/clip-pins/1.png", dir));
        assert!(!in_pin_dir("/c/tessera-clip/42.png", dir));
        assert!(!in_pin_dir("/s/clip-pins/../state.json", dir));
        assert!(!in_pin_dir("/s/clip-pins", dir));
    }

    #[test]
    fn a_pinned_picture_is_copied_privately() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("tessera-pin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("a.png");
        std::fs::write(&src, b"png").unwrap();
        let dir = base.join("clip-pins");
        let dest = dir.join("1.png");
        copy_private(&dir, &src.to_string_lossy(), &dest.to_string_lossy()).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"png");
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&base);
    }
}
