//! Search's index of your files (24 Dec; Rust only): when it's brought up to
//! date, and what Settings shows of it. The work is a short-lived helper's
//! (assets/scripts/file-index.py run): file names, the text in documents,
//! the words shot-index.py read in screenshots, kept in
//! $XDG_CACHE_HOME/tessera/search/index.db, yours alone and only here.
//! Nothing runs between runs: inotify says which folders changed, those are
//! looked at half a minute later, at idle priority; a whole look comes at
//! start, when the folders in Settings change, and (only with more folders
//! than are watched) when Search opens after six hours.
//!
//! Calls: `index.opened` (Search opened), `index.delete` (what it holds goes
//! now; while it's on it's read again from the start), `index.shots` (the
//! screenshots' words are new), `index.paste [id | null, text]` (a clipboard
//! row; its text when it's a pin), `index.preview [path, words]` (Quick Look,
//! the words marked), `index.copy [path]` (the text kept for a file),
//! `index.copyClip` (as paste, without pasting). State: `fileIndex` {files, read, shots,
//! left, bytes, updated, full, pdf, running, held, error}.

use super::{clipboard, livetext, util};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tessera_core::host::{Host, Service};
use tessera_core::search_index::{db_file, folders, on, script};

const NAME: &str = "FileIndex";
/// After the shell starts: the session settles first
const FIRST: u64 = 60_000;
const SOON: u64 = 20_000;
/// Not now (battery, heat): a look again
const HELD: u64 = 300_000;
/// Changes are gathered this long before they're looked at
const GATHER: Duration = Duration::from_secs(30);
/// Past this many changed folders, everything is looked at
const MANY: usize = 200;
const STALE: Duration = Duration::from_secs(6 * 3600);

fn shot_words(cfg: &Value) -> bool {
    cfg["screenshot"]["textSearch"].as_bool().unwrap_or(true)
}

/// What's waiting to be looked at
#[derive(Clone, Debug, PartialEq, Default)]
enum Due {
    #[default]
    Nothing,
    /// these folders (none: only what's still to be read)
    Folders(BTreeSet<String>),
    Everything,
}

impl Due {
    fn add(&mut self, dirs: impl IntoIterator<Item = String>) {
        let mut set = match std::mem::take(self) {
            Due::Everything => {
                *self = Due::Everything;
                return;
            }
            Due::Folders(s) => s,
            Due::Nothing => BTreeSet::new(),
        };
        set.extend(dirs);
        *self = if set.len() > MANY { Due::Everything } else { Due::Folders(set) };
    }
    /// The helper's "changed": null looks at everything
    fn json(&self) -> Value {
        match self {
            Due::Folders(s) => json!(s),
            _ => Value::Null,
        }
    }
}

/// Which of the folders' events matter: not hidden files' (a lock file, an
/// editor's), and of a new entry only a folder (a file's text comes with its
/// close)
fn matters(mask: u32, name: &[u8]) -> bool {
    !name.starts_with(b".") && (mask & libc::IN_CREATE == 0 || mask & libc::IN_ISDIR != 0) && mask & libc::IN_IGNORED == 0
}

/// The watched folders: one inotify fd, one thread that sleeps in poll()
struct Watch {
    fd: Arc<OwnedFd>,
    dirs: HashMap<String, i32>,
    names: Arc<Mutex<HashMap<i32, String>>>,
    /// dropped: the thread ends
    _stop: OwnedFd,
}

impl Watch {
    fn new(changed: impl Fn(Option<Vec<String>>) + Send + 'static) -> Option<Self> {
        // SAFETY: each fd is checked, then owned
        let (fd, end, stop) = unsafe {
            let fd = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
            if fd < 0 {
                return None;
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let mut p = [0i32; 2];
            if libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) < 0 {
                return None;
            }
            (Arc::new(fd), OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1]))
        };
        let names: Arc<Mutex<HashMap<i32, String>>> = Default::default();
        let (rfd, rnames) = (fd.clone(), names.clone());
        std::thread::Builder::new().name("tessera-index".into()).spawn(move || Self::listen(&rfd, &end, &rnames, changed)).ok()?;
        Some(Self { fd, dirs: HashMap::new(), names, _stop: stop })
    }

    fn listen(fd: &OwnedFd, end: &OwnedFd, names: &Mutex<HashMap<i32, String>>, changed: impl Fn(Option<Vec<String>>)) {
        let mut found = BTreeSet::new();
        let (mut lost, mut due) = (false, None::<Instant>);
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let wait = due.map_or(-1, |t| t.saturating_duration_since(Instant::now()).as_millis() as i32 + 1);
            let mut p = [libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: end.as_raw_fd(), events: 0, revents: 0 }];
            // SAFETY: two valid pollfds
            let n = unsafe { libc::poll(p.as_mut_ptr(), 2, wait) };
            if p[1].revents != 0 {
                return;
            }
            if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return;
            }
            if n > 0 && p[0].revents != 0 {
                // SAFETY: at most buf.len() bytes into buf
                let got = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                if got > 0 {
                    let names = names.lock().unwrap_or_else(|e| e.into_inner());
                    for (wd, mask, name) in tessera_core::util::inotify_events_of(&buf[..got as usize]) {
                        if mask & libc::IN_Q_OVERFLOW != 0 {
                            lost = true;
                        } else if matters(mask, name) {
                            found.extend(names.get(&wd).cloned());
                        }
                    }
                }
                if due.is_none() && (lost || !found.is_empty()) {
                    due = Some(Instant::now() + GATHER);
                }
            }
            if due.is_some_and(|t| t <= Instant::now()) {
                due = None;
                let dirs = std::mem::take(&mut found).into_iter().collect();
                changed(if std::mem::take(&mut lost) { None } else { Some(dirs) });
            }
        }
    }

    /// Watch these folders and no others: (the ones not watched before, all
    /// of them are watched)
    fn set(&mut self, dirs: Vec<String>) -> (Vec<String>, bool) {
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        let want: std::collections::HashSet<&str> = dirs.iter().map(String::as_str).collect();
        // (the gone ones first: a renamed folder keeps its watch's number)
        self.dirs.retain(|d, wd| {
            let keep = want.contains(d.as_str());
            if !keep {
                // SAFETY: a number inotify gave; an unknown one is refused
                unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), *wd) };
                names.remove(&*wd);
            }
            keep
        });
        let mask = libc::IN_CLOSE_WRITE | libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_ONLYDIR | libc::IN_DONT_FOLLOW | libc::IN_EXCL_UNLINK;
        let (mut new, mut all) = (Vec::new(), true);
        for d in dirs {
            if self.dirs.contains_key(&d) {
                continue;
            }
            let Ok(c) = CString::new(d.as_bytes()) else { continue };
            // SAFETY: a NUL-ended path
            let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), mask) };
            if wd < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSPC) {
                    // (the system's bound on watches: the rest stay for others)
                    all = false;
                    break;
                }
                continue;
            }
            names.insert(wd, d.clone());
            self.dirs.insert(d.clone(), wd);
            new.push(d);
        }
        (new, all)
    }
}

enum Heard {
    /// time to look (the wait of this number)
    Go(u64),
    /// folders changed (None: too much at once to say which)
    Changed(Option<Vec<String>>),
    /// a line of the helper's, and its end, of the run of this number
    Line(u64, Value),
    Ended(u64),
}

/// One run's helper: its process (0: not yet, or over), and whether it was
/// told to stop (perhaps before it had started)
#[derive(Default)]
struct Helper {
    pid: AtomicU32,
    stop: AtomicBool,
}

impl Helper {
    fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.term();
    }
    fn started(&self, pid: u32) {
        self.pid.store(pid, Ordering::SeqCst);
        if self.stop.load(Ordering::SeqCst) {
            self.term();
        }
    }
    fn term(&self) {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 {
            // SAFETY: our child, not waited for yet (the pid goes first)
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
    }
}

#[derive(Default)]
pub struct IndexSvc {
    due: Due,
    /// the wait being counted (a newer, shorter one replaces it)
    wait: u64,
    waiting_until: Option<Instant>,
    run: u64,
    running: bool,
    helper: Arc<Helper>,
    /// what the run said at its end
    done: Option<Value>,
    /// remove the index once the run has ended
    wipe: bool,
    watch: Option<Watch>,
    unwatched: bool,
    looked: Option<Instant>,
    /// the settings it goes by, as last read
    set: Option<(bool, Vec<String>, Option<String>, bool)>,
    shown: Value,
}

/// The text the index keeps for a file ("": none)
fn said(req: &Value) -> String {
    use std::io::Write;
    let Some(py) = script() else { return String::new() };
    let Ok(mut c) = Command::new("python3").arg("-I").arg(py).arg("said").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return String::new() };
    if let Some(mut i) = c.stdin.take() {
        let _ = i.write_all(req.to_string().as_bytes());
    }
    c.wait_with_output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

impl IndexSvc {
    fn publish(&mut self, h: &mut Host) {
        h.set_state("fileIndex", self.shown.clone());
    }

    fn settings(h: &Host) -> (bool, Vec<String>, Option<String>, bool) {
        let (f, s) = folders(h.cfg());
        (on(h.cfg()), f, s, shot_words(h.cfg()))
    }

    /// Look after `ms`, unless a sooner look is waited for already
    fn after(&mut self, h: &mut Host, ms: u64) {
        let at = Instant::now() + Duration::from_millis(ms);
        if self.waiting_until.is_some_and(|t| t <= at) {
            return;
        }
        self.waiting_until = Some(at);
        self.wait += 1;
        util::later(h.sender(NAME), ms, Box::new(Heard::Go(self.wait)));
    }

    /// The index off the disk (not while the helper writes it)
    fn remove(&mut self, h: &mut Host) {
        self.watch = None;
        self.unwatched = false;
        self.looked = None;
        self.due = Due::Nothing;
        if self.running {
            self.wipe = true;
            self.helper.stop();
            return;
        }
        self.wipe = false;
        for end in ["", "-wal", "-shm", "-journal"] {
            let mut p = db_file().into_os_string();
            p.push(end);
            let _ = std::fs::remove_file(p);
        }
        self.shown = json!({"running": false});
        self.publish(h);
        if on(h.cfg()) {
            self.due = Due::Everything;
            self.after(h, SOON);
        }
    }

    fn go(&mut self, h: &mut Host) {
        if !on(h.cfg()) || self.running || self.due == Due::Nothing {
            return;
        }
        let due = std::mem::take(&mut self.due);
        if due == Due::Everything {
            self.looked = Some(Instant::now());
        }
        let (folders, shots) = folders(h.cfg());
        let words = shot_words(h.cfg()).then(|| livetext::index_file().to_string_lossy().into_owned());
        let mut req = json!({"db": db_file().to_string_lossy(), "folders": folders, "shots": shots, "shot_text": words, "changed": due.json()});
        self.run += 1;
        self.running = true;
        self.done = None;
        self.helper = Arc::default();
        self.shown["running"] = json!(true);
        self.publish(h);
        let (n, send, helper, py) = (self.run, h.sender(NAME), self.helper.clone(), script());
        std::thread::spawn(move || {
            use std::io::{BufRead, Write};
            let Some(py) = py else {
                send(Box::new(Heard::Line(n, json!({"error": "other"}))));
                send(Box::new(Heard::Ended(n)));
                return;
            };
            let (battery, percent, saver) = livetext::power_now();
            req["read"] = json!(livetext::may_index(battery, percent, saver));
            // (nice and ionice each exec the next: the pid is python's)
            let mut c = Command::new("nice");
            c.args(["-n", "19", "ionice", "-c", "3", "python3", "-I"]).arg(py).arg("run").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
            tessera_core::util::dies_with_us(&mut c);
            match c.spawn() {
                Ok(mut child) => {
                    helper.started(child.id());
                    if let Some(mut i) = child.stdin.take() {
                        let _ = i.write_all(req.to_string().as_bytes());
                    }
                    if let Some(out) = child.stdout.take() {
                        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                            if let Ok(v) = serde_json::from_str(&line) {
                                send(Box::new(Heard::Line(n, v)));
                            }
                        }
                    }
                    helper.pid.store(0, Ordering::SeqCst);
                    let _ = child.wait();
                }
                Err(_) => send(Box::new(Heard::Line(n, json!({"error": "other"})))),
            }
            send(Box::new(Heard::Ended(n)));
        });
    }

    fn line(&mut self, h: &mut Host, v: Value) {
        if self.wipe {
            return;
        }
        if let Some(s) = v["status"].as_object() {
            self.shown = Value::Object(s.clone());
            self.shown["running"] = json!(true);
            self.publish(h);
        }
        if let Some(e) = v["error"].as_str() {
            self.shown = json!({"running": true, "error": e});
        }
        if let Some(d) = v["dirs"].as_array() {
            let dirs: Vec<String> = d.iter().filter_map(|x| x.as_str().map(String::from)).collect();
            if self.watch.is_none() {
                let send = h.sender(NAME);
                self.watch = Watch::new(move |d| send(Box::new(Heard::Changed(d))));
            }
            let (new, all) = self.watch.as_mut().map_or((Vec::new(), false), |w| w.set(dirs));
            self.unwatched = !all || v["unwatched"] == true;
            // (what changed between the look and the watch: looked at once more)
            if !new.is_empty() {
                self.due.add(new);
            }
        }
        if v["done"] == true {
            self.done = Some(v);
        }
    }

    fn ended(&mut self, h: &mut Host) {
        self.running = false;
        if self.wipe || !on(h.cfg()) {
            return self.remove(h);
        }
        self.shown["running"] = json!(false);
        let done = self.done.take().unwrap_or_default();
        let left = self.shown["left"].as_i64().unwrap_or(0) > 0;
        let held = left && (done["held"] == true || done["more"] != true);
        self.shown["held"] = json!(held);
        self.publish(h);
        if self.shown["error"].is_string() {
            // (nothing to try again for by itself: the next start, or Settings)
            self.due = Due::Nothing;
            return;
        }
        // (something new to look at: soon, though the reading is held)
        let fresh = self.due != Due::Nothing;
        if left || done["more"] == true {
            self.due.add([]);
        }
        if self.due != Due::Nothing {
            self.after(h, if held && !fresh { HELD } else { SOON });
        }
    }
}

impl Service for IndexSvc {
    fn name(&self) -> &'static str {
        NAME
    }
    fn calls(&self) -> &'static [&'static str] {
        &["index"]
    }
    fn start(&mut self, h: &mut Host) {
        self.set = Some(Self::settings(h));
        self.shown = json!({"running": false});
        self.publish(h);
        if on(h.cfg()) {
            self.due = Due::Everything;
            self.after(h, FIRST);
        } else if db_file().exists() {
            // (turned off while the shell wasn't running)
            self.remove(h);
        }
    }
    fn config_changed(&mut self, h: &mut Host) {
        let now = Self::settings(h);
        if self.set.as_ref() == Some(&now) {
            return;
        }
        self.set = Some(now.clone());
        if !now.0 {
            return self.remove(h);
        }
        // (a folder taken off the list goes from the index at once, not
        // after a long run with the old list)
        self.helper.stop();
        self.due = Due::Everything;
        self.waiting_until = None;
        self.after(h, 2_000);
    }
    fn call(&mut self, h: &mut Host, call: &str, a: &Value) {
        match call {
            "index.delete" => self.remove(h),
            "index.shots" if on(h.cfg()) && self.looked.is_some() => {
                self.due.add([]);
                self.after(h, SOON);
            }
            "index.opened" if on(h.cfg()) && self.unwatched && self.looked.is_some_and(|t| t.elapsed() > STALE) => {
                self.due = Due::Everything;
                self.after(h, 2_000);
            }
            "index.paste" => {
                let id = a[0].as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
                let text = a[1].as_str().unwrap_or("");
                if id.is_some() || !text.is_empty() {
                    clipboard::paste(h, id, None, text, false);
                }
            }
            // (Quick Look takes the words once when it opens, as a screenshot's)
            "index.preview" if a[0].as_str().is_some_and(|p| p.starts_with('/')) => {
                h.set_state("livetext.query", json!(a[1].as_str().unwrap_or("")));
                h.ask("panels.quickLook", json!([a[0]]));
            }
            "index.copyClip" => {
                let id = a[0].as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
                clipboard::copy(id, None, a[1].as_str().unwrap_or(""), false);
            }
            "index.copy" => {
                let req = json!({"db": db_file().to_string_lossy(), "path": a[0]});
                std::thread::spawn(move || {
                    let text = said(&req);
                    if text.is_empty() {
                        util::notify("Search", "Nothing to copy", "No text was found in this file.");
                    } else {
                        util::copy_text(&text);
                    }
                });
            }
            _ => {}
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn std::any::Any + Send>) {
        let Ok(m) = msg.downcast::<Heard>() else { return };
        match *m {
            Heard::Go(n) if n == self.wait => {
                self.waiting_until = None;
                self.go(h);
            }
            Heard::Changed(d) if on(h.cfg()) => {
                match d {
                    Some(d) => self.due.add(d),
                    None => self.due = Due::Everything,
                }
                // (gathered already; while one runs, its end looks again)
                self.after(h, 100);
            }
            Heard::Line(n, v) if n == self.run => self.line(h, v),
            Heard::Ended(n) if n == self.run => self.ended(h),
            _ => {}
        }
    }
    fn quit(&mut self, _h: &mut Host) {
        self.helper.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_due_gathers() {
        let mut d = Due::default();
        d.add([]);
        assert_eq!(d.json(), json!([]));
        d.add(["/b".to_string(), "/a".to_string()]);
        d.add(["/a".to_string()]);
        assert_eq!(d.json(), json!(["/a", "/b"]));
        d.add((0..=MANY).map(|i| format!("/{i}")));
        assert_eq!(d, Due::Everything);
        d.add(["/a".to_string()]);
        assert_eq!(d.json(), Value::Null);
    }

    #[test]
    fn hidden_files_and_half_made_ones_dont_wake_it() {
        assert!(!matters(libc::IN_CLOSE_WRITE, b".lock"));
        assert!(!matters(libc::IN_CREATE, b"a.txt"));
        assert!(matters(libc::IN_CREATE | libc::IN_ISDIR, b"new"));
        assert!(matters(libc::IN_CLOSE_WRITE, b"a.txt"));
        assert!(!matters(libc::IN_IGNORED, b""));
    }

    #[test]
    fn a_renamed_folder_is_watched_under_its_new_name() {
        let root = std::env::temp_dir().join(format!("tessera-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let mut w = Watch::new(|_| {}).unwrap();
        assert_eq!(w.set(vec![s(&a)]), (vec![s(&a)], true));
        assert_eq!(w.set(vec![s(&a)]).0, Vec::<String>::new());
        std::fs::rename(&a, &b).unwrap();
        assert_eq!(w.set(vec![s(&b)]).0, vec![s(&b)]);
        assert_eq!(w.names.lock().unwrap().values().cloned().collect::<Vec<_>>(), vec![s(&b)]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
