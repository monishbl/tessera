//! Files that may sit on a drive that doesn't answer: a network share, a
//! FUSE folder (gvfs, sshfs, a cloud drive, an AppImage's own), a stick or
//! disk under /run/media, /media or /mnt. Asking about a file there can wait
//! for ever, and the UI thread is the whole desktop: every bar, the dock and
//! the lock screen froze with it (24 Dec).
//!
//! So paths a person chose (a wallpaper, a sound, an app's own icon) are asked
//! about through here. On a drive of this machine, or off the UI thread,
//! nothing changes: the file is read where it's asked. On an away drive, from
//! the UI thread, the question goes to that drive's own thread and is waited
//! for WAIT at most, which a drive that answers never needs. One that doesn't
//! gives the last answer known (None: never answered, which isn't "not
//! there"), isn't waited for again until it does, and an answer that came
//! late and differs has the parts look again (`tell`).
//!
//! Which mounts there are comes from /proc/self/mountinfo, never from the
//! mounts themselves; a path's links are followed only on this machine's drives.

use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How long the UI thread waits for an away drive's answer
const WAIT: Duration = Duration::from_millis(80);
/// How long the list of mounts is trusted
const TABLE_KEPT: Duration = Duration::from_millis(250);
/// A drive's thread ends after this long without a question
const IDLE: Duration = Duration::from_secs(30);
/// The most questions waiting for one drive, and answers remembered
const MOST: usize = 512;

// ── Which mounts are away ───────────────────────────────────────────────────

/// Mount points, and whether each is away
type Table = HashMap<PathBuf, bool>;

const NETWORK: &[&str] = &["nfs", "nfs4", "cifs", "smb3", "smbfs", "9p", "virtiofs", "ceph", "afs", "coda", "lustre", "beegfs", "orangefs", "autofs"];

/// mountinfo's \040 and the like
fn unescape(s: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = b.get(i + 1..i + 4).filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match code {
            Some(d) => {
                out.push(d.iter().fold(0u32, |n, c| n * 8 + (c - b'0') as u32) as u8);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

/// The mounts of a mountinfo text (the last one on a point is the one seen).
/// The drive the home folder is on never counts as away: without it there is
/// no desktop, and every path would be
fn table(mountinfo: &str, home: &Path) -> Table {
    let mut t = Table::new();
    for l in mountinfo.lines() {
        let Some((left, right)) = l.split_once(" - ") else { continue };
        let (Some(point), Some(kind)) = (left.split(' ').nth(4), right.split(' ').next()) else { continue };
        let point = unescape(point);
        let away = NETWORK.contains(&kind) || kind.starts_with("fuse") || ["/run/media", "/media", "/mnt"].iter().any(|d| point.starts_with(d));
        let away = away && !home.starts_with(&point);
        t.insert(point, away);
    }
    t
}

/// The away mount `path` leads to, if it does: walked part by part from the
/// root, links followed with `link`, which is never asked about anything on
/// the away mount itself
fn mount_in(t: &Table, path: &Path, link: impl Fn(&Path) -> Option<PathBuf>) -> Option<PathBuf> {
    if !path.is_absolute() || !t.values().any(|away| *away) {
        return None;
    }
    let parts = |p: &Path| -> Vec<OsString> {
        p.components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_os_string()),
                Component::ParentDir => Some("..".into()),
                _ => None,
            })
            .collect()
    };
    let mut todo: VecDeque<OsString> = parts(path).into();
    let mut at = PathBuf::from("/");
    let mut links = 0;
    while let Some(c) = todo.pop_front() {
        if c == ".." {
            at.pop();
            continue;
        }
        let next = at.join(&c);
        if t.get(&next).copied().unwrap_or(false) {
            return Some(next);
        }
        match link(&next) {
            Some(to) => {
                links += 1;
                if links > 40 {
                    return None; // (a loop: opening it fails at once)
                }
                if to.is_absolute() {
                    at = PathBuf::from("/");
                }
                for p in parts(&to).into_iter().rev() {
                    todo.push_front(p);
                }
            }
            None => at = next,
        }
    }
    None
}

/// The away mount `path` is on (None: this machine's own drives)
fn mount_of(path: &Path) -> Option<PathBuf> {
    static TABLE: Mutex<Option<(Instant, Arc<Table>)>> = Mutex::new(None);
    let t = {
        let mut kept = TABLE.lock().ok()?;
        match &*kept {
            Some((at, t)) if at.elapsed() < TABLE_KEPT => t.clone(),
            _ => {
                let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
                let t = Arc::new(table(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default(), &home));
                *kept = Some((Instant::now(), t.clone()));
                t
            }
        }
    };
    mount_in(&t, path, |p| std::fs::read_link(p).ok())
}

// ── A thread for each away drive ────────────────────────────────────────────

type Job = Box<dyn FnOnce() + Send>;

struct Lane {
    tx: Sender<Job>,
    queued: Arc<AtomicUsize>,
    /// it kept the UI thread waiting: not waited for until it has caught up
    late: Arc<AtomicBool>,
}

static LANES: Mutex<Option<HashMap<PathBuf, Lane>>> = Mutex::new(None);

/// `job` on the drive's thread (a drive that hangs holds that one alone, not
/// the shell's few workers). None: too much waits for it already
fn push(mount: &Path, job: Job) -> Option<Arc<AtomicBool>> {
    let mut g = LANES.lock().ok()?;
    let lanes = g.get_or_insert_with(HashMap::new);
    if !lanes.contains_key(mount) {
        let (tx, rx) = channel::<Job>();
        let lane = Lane { tx, queued: Arc::default(), late: Arc::default() };
        let (queued, late, name) = (lane.queued.clone(), lane.late.clone(), mount.to_path_buf());
        std::thread::Builder::new()
            .name("tessera-away".into())
            .spawn(move || loop {
                match rx.recv_timeout(IDLE) {
                    Ok(j) => {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(j));
                        if queued.fetch_sub(1, Ordering::SeqCst) == 1 {
                            late.store(false, Ordering::SeqCst);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        // (questions are queued under this lock: none is lost)
                        let Ok(mut g) = LANES.lock() else { return };
                        if queued.load(Ordering::SeqCst) == 0 {
                            if let Some(l) = g.as_mut() {
                                l.remove(&name);
                            }
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            })
            .ok()?;
        lanes.insert(mount.to_path_buf(), lane);
    }
    let lane = lanes.get(mount)?;
    if lane.queued.load(Ordering::SeqCst) >= MOST {
        return None;
    }
    lane.queued.fetch_add(1, Ordering::SeqCst);
    lane.tx.send(job).ok()?;
    Some(lane.late.clone())
}

/// A job that touches `path`: on its drive's thread when that's away, else
/// on the shell's workers (work::spawn). Its answer goes back by message
pub fn run(path: &Path, job: impl FnOnce() + Send + 'static) {
    match mount_of(path) {
        Some(m) => {
            push(&m, Box::new(job));
        }
        None => crate::work::spawn(job),
    }
}

// ── Questions ───────────────────────────────────────────────────────────────

struct Known {
    value: Option<Box<dyn Any + Send>>,
    /// a question about it is on its way
    asked: bool,
    /// the UI thread is waiting for that one
    waiting: bool,
}

static KNOWN: Mutex<Option<HashMap<String, Known>>> = Mutex::new(None);

/// What `read` says of `path` (`what`: a name for the question, one kind of
/// answer each). None only on the UI thread, for an away drive that hasn't
/// answered yet: not known, which isn't "not there"
pub fn known<T, F>(what: &str, path: &Path, read: F) -> Option<T>
where
    T: Clone + PartialEq + Send + 'static,
    F: FnOnce(&Path) -> T + Send + 'static,
{
    if !crate::work::on_ui_thread() {
        return Some(read(path));
    }
    match mount_of(path) {
        Some(m) => known_on(&m, what, path, WAIT, read),
        None => Some(read(path)),
    }
}

fn known_on<T, F>(mount: &Path, what: &str, path: &Path, wait: Duration, read: F) -> Option<T>
where
    T: Clone + PartialEq + Send + 'static,
    F: FnOnce(&Path) -> T + Send + 'static,
{
    fn value<T: Clone + 'static>(k: &Known) -> Option<T> {
        k.value.as_ref().and_then(|v| v.downcast_ref::<T>()).cloned()
    }
    let key = format!("{what}\n{}", path.to_string_lossy());
    {
        let mut g = KNOWN.lock().ok()?;
        let all = g.get_or_insert_with(HashMap::new);
        if all.len() > MOST {
            all.retain(|_, k| k.asked);
        }
        let k = all.entry(key.clone()).or_insert(Known { value: None, asked: false, waiting: false });
        if k.asked {
            return value(k);
        }
        k.asked = true;
        k.waiting = true;
    }
    let (tx, rx) = channel::<()>();
    let (k2, p2) = (key.clone(), path.to_path_buf());
    let late = push(
        mount,
        Box::new(move || {
            let v = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&p2))).ok();
            let mut news = false;
            if let Ok(mut g) = KNOWN.lock() {
                if let Some(k) = g.as_mut().and_then(|a| a.get_mut(&k2)) {
                    k.asked = false;
                    if let Some(v) = v {
                        news = !k.waiting && value::<T>(k).as_ref() != Some(&v);
                        k.value = Some(Box::new(v));
                    }
                }
            }
            let _ = tx.send(());
            if news {
                tell();
            }
        }),
    );
    match &late {
        Some(l) if !l.load(Ordering::SeqCst) => {
            if matches!(rx.recv_timeout(wait), Err(RecvTimeoutError::Timeout)) {
                l.store(true, Ordering::SeqCst);
            }
        }
        _ => {}
    }
    let mut g = KNOWN.lock().ok()?;
    let k = g.as_mut()?.get_mut(&key)?;
    k.waiting = false;
    if late.is_none() {
        k.asked = false; // (not queued: asked again next time)
    }
    value(k)
}

/// A late answer changed something: the parts look again (the icons, then
/// the settings, as when a picture's colours arrive: theme.rs). Once for all
/// the answers that come together
fn tell() {
    static TOLD: AtomicBool = AtomicBool::new(false);
    if TOLD.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(100));
        TOLD.store(false, Ordering::SeqCst);
        crate::icon_theme::forget();
        // (at start the loop may not be there yet)
        for _ in 0..100 {
            if let Some(tx) = crate::shell::loop_sender() {
                if let Some(icons) = crate::services::icons::shared() {
                    let _ = tx.send(crate::Msg::Data(Box::new(icons)));
                }
                let _ = tx.send(crate::Msg::ConfigChanged);
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

/// What is at a path (links followed)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stat {
    pub there: bool,
    pub dir: bool,
    pub file: bool,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

fn stat_now(path: &Path) -> Stat {
    std::fs::metadata(path).map_or_else(|_| Stat::default(), |m| Stat { there: true, dir: m.is_dir(), file: m.is_file(), len: m.len(), modified: m.modified().ok() })
}

/// `std::fs::metadata`, for a path that may be away (None: not known yet)
pub fn stat(path: &Path) -> Option<Stat> {
    known("stat", path, stat_now)
}

/// `Path::is_file`, for a path that may be away; `unknown`: what a drive that
/// hasn't answered counts as
pub fn is_file(path: &Path, unknown: bool) -> bool {
    stat(path).map_or(unknown, |s| s.file)
}

/// A small picture's file the UI thread can load (an app's icon, by its
/// path): the file itself, or, from an away drive, a copy in the cache. None:
/// not there, or not here yet
pub fn file(path: &Path) -> Option<PathBuf> {
    if !crate::work::on_ui_thread() || mount_of(path).is_none() {
        return path.is_file().then(|| path.to_path_buf());
    }
    known("copy", path, copy_in).flatten()
}

/// `file` for a name looked up in a folder with `find` (an AppImage's tray
/// icons are in its own mount)
pub fn file_in(dir: &Path, name: &str, find: fn(&Path, &str) -> Option<PathBuf>) -> Option<PathBuf> {
    if !crate::work::on_ui_thread() || mount_of(dir).is_none() {
        return find(dir, name);
    }
    let n = name.to_string();
    known(&format!("icon {name}"), dir, move |d| find(d, &n).and_then(|p| copy_in(&p))).flatten()
}

/// The largest picture copied, and how many copies are kept
const COPY_MOST: u64 = 16 * 1024 * 1024;
const COPIES: usize = 300;

fn copy_in(path: &Path) -> Option<PathBuf> {
    copy_to(&crate::wallpaper::cache_dir().join("away"), path)
}

fn copy_to(dir: &Path, path: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let s = stat_now(path);
    if !s.file || s.len > COPY_MOST {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, s.len, s.modified).hash(&mut h);
    let mut name = format!("{:016x}", h.finish());
    if let Some(e) = path.extension() {
        name = format!("{name}.{}", e.to_string_lossy());
    }
    let to = dir.join(&name);
    if to.is_file() {
        return Some(to);
    }
    std::fs::create_dir_all(dir).ok()?;
    let tmp = dir.join(format!("{name}.tmp"));
    if std::fs::copy(path, &tmp).and_then(|_| std::fs::rename(&tmp, &to)).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let mut all: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if all.len() > COPIES {
        all.sort();
        for (_, p) in all.iter().take(all.len() - COPIES).filter(|(_, p)| *p != to) {
            let _ = std::fs::remove_file(p);
        }
    }
    Some(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "\
22 1 0:20 / / rw,relatime shared:1 - btrfs /dev/sda2 rw
30 22 0:25 / /home rw shared:2 - ext4 /dev/sda3 rw
40 22 0:30 / /srv/nas rw - nfs4 nas:/x rw
41 22 0:31 / /run/media/a/My\\040Stick rw shared:9 - vfat /dev/sdb1 rw
42 22 0:32 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw
43 22 0:33 / /data rw - autofs systemd-1 rw
44 43 0:34 / /data rw - ext4 /dev/sdc1 rw
garbage";

    fn away(path: &str) -> Option<String> {
        let t = table(INFO, Path::new("/home/a"));
        let link = |p: &Path| match p.to_str() {
            Some("/home/a/Pictures") => Some(PathBuf::from("/srv/nas/pictures")),
            Some("/home/a/up") => Some(PathBuf::from("../../srv/nas")),
            Some("/home/a/loop") => Some(PathBuf::from("/home/a/loop")),
            Some(p) if p.starts_with("/srv/nas/") => panic!("the away drive itself was asked"),
            _ => None,
        };
        mount_in(&t, Path::new(path), link).map(|p| p.to_string_lossy().into_owned())
    }

    #[test]
    fn away_drives_are_told_from_this_machines() {
        assert_eq!(away("/home/a/x.jpg"), None);
        assert_eq!(away("/srv/nasty/x.jpg"), None);
        assert_eq!(away("/srv/nas/deep/x.jpg").as_deref(), Some("/srv/nas"));
        assert_eq!(away("/run/media/a/My Stick/x.jpg").as_deref(), Some("/run/media/a/My Stick"));
        assert_eq!(away("/run/user/1000/gvfs/smb/x").as_deref(), Some("/run/user/1000/gvfs"));
        // (mounted over its automount point: the disk is what is seen)
        assert_eq!(away("/data/x"), None);
        assert_eq!(away("x.jpg"), None);
    }

    #[test]
    fn links_are_followed_to_the_drive() {
        assert_eq!(away("/home/a/Pictures/x.jpg").as_deref(), Some("/srv/nas"));
        assert_eq!(away("/home/a/up/x.jpg").as_deref(), Some("/srv/nas"));
        assert_eq!(away("/srv/nas2/../nas/x.jpg").as_deref(), Some("/srv/nas"));
        assert_eq!(away("/home/a/loop/x.jpg"), None);
    }

    #[test]
    fn a_home_on_the_network_is_not_away() {
        let t = table("30 22 0:25 / /home rw - nfs4 nas:/home rw", Path::new("/home/a"));
        assert_eq!(mount_in(&t, Path::new("/home/a/x"), |_| None), None);
    }

    #[test]
    fn a_drive_that_hangs_is_waited_for_once() {
        let (mount, path) = (Path::new("/test/hangs"), Path::new("/test/hangs/x"));
        let (open, gate) = channel::<()>();
        let wait = Duration::from_millis(40);
        // not known yet, which isn't an answer
        assert_eq!(known_on(mount, "t", path, wait, move |_| gate.recv().is_ok()), None::<bool>);
        // while it hangs nothing more is queued for that file, nor waited for
        let at = Instant::now();
        assert_eq!(known_on(mount, "t", path, Duration::from_secs(20), |_| false), None::<bool>);
        assert_eq!(known_on(mount, "t", Path::new("/test/hangs/y"), Duration::from_secs(20), |_| 7), None::<i32>);
        assert!(at.elapsed() < Duration::from_secs(5));
        open.send(()).unwrap();
        // it answers: the late answer is kept, and it's waited for again
        for _ in 0..200 {
            if KNOWN.lock().unwrap().as_ref().unwrap()["t\n/test/hangs/y"].value.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(known_on(mount, "t", path, Duration::from_secs(5), |_| false), Some(false));
        assert_eq!(known_on(mount, "t", Path::new("/test/hangs/y"), Duration::from_secs(5), |_| 8), Some(8));
    }

    #[test]
    fn an_away_icon_is_copied_once() {
        let d = std::env::temp_dir().join(format!("tessera-away-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("app.svg"), "<svg/>").unwrap();
        let a = copy_to(&d.join("c"), &d.join("app.svg")).unwrap();
        assert!(a.extension().is_some_and(|e| e == "svg"));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "<svg/>");
        assert_eq!(copy_to(&d.join("c"), &d.join("app.svg")), Some(a));
        assert_eq!(copy_to(&d.join("c"), &d.join("none.svg")), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
