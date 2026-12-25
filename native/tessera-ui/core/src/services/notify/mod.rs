//! The notification server: org.freedesktop.Notifications on the session
//! bus (the desktop notifications spec, 1.2, with KDE's inline replies), as
//! the QML shell's Quickshell NotificationServer serves it: the same
//! capabilities, ids, hints and signals. Readings arrive in the part as
//! `Msg::Data(Box<Event>)`, one per event (read at once in `data`).
//!
//! The name: asked for without taking it from anyone (no ReplaceExisting) and
//! waiting in the bus's queue when it's held. The QML shell's server holds it
//! for good once made (Quickshell's server lives as long as the process), so
//! the QML shell doesn't make it while tessera-ui serves notifications (see
//! services/Notifications.qml); `Event::Owner` says when the name is ours,
//! and only then does the part say it draws notifications. When this process
//! ends the name is free again and Quickshell's server (which watches it)
//! takes it back.
//!
//! What it keeps itself: the ids (the next one and the live ones, for
//! replaces_id and CloseNotification) and pictures sent as pixels (image-data),
//! saved as PNG files so the shell's own cards and the lock screen can show
//! them too. The list and everything shown is the part's
//! (surfaces/notifications); it answers through `Bus`.

pub mod digest;
pub mod live;
pub mod manners;
pub mod markup;
pub mod model;

use model::{Hints, Note};
use crate::Msg;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{OwnedValue, Value};
use zbus::MatchRule;

pub const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// What the server tells the part
#[derive(Debug)]
pub enum Event {
    /// The list kept from this tessera-ui's last run on the same bus
    Restored { bus: String, list: Vec<Note> },
    /// The name is ours (true) or not (false: lost, or still queued)
    Owner(bool),
    /// An app sent one (new, or replacing one with the same id)
    Notify(Note),
    /// An app took one back (CloseNotification)
    CloseRequest(u32),
    /// Another program pressed one's button ("default" the click) or typed
    /// its reply (Remote, below): done as if it was done here
    Press(u32, String),
    Reply(u32, String),
}

/// Why one closed (the spec's reasons)
pub const EXPIRED: u32 = 1;
pub const DISMISSED: u32 = 2;
pub const CLOSED: u32 = 3;

enum Out {
    Closed(u32, u32),
    Action(u32, String),
    Replied(u32, String),
}

/// The part's way back to the apps: signals, and forgetting ids
#[derive(Clone)]
pub struct Bus {
    out: mpsc::Sender<Out>,
    ids: Arc<Mutex<Ids>>,
    /// what a part made again after a panic must hear again (Restored and
    /// Owner are sent once, as events; audit #101): the bus id and whether
    /// the name is ours, and the way to the loop
    facts: Arc<Mutex<(String, bool)>>,
    tx: Arc<Mutex<Sender<Msg>>>,
}

impl Bus {
    /// A notifications part made again (after a panic) hears Restored and
    /// Owner again: the list as the last part saved it, and the name as it
    /// is now. Nothing before the server knows its bus
    pub fn resync(&self) {
        let (bus, owner) = self.facts.lock().map(|f| f.clone()).unwrap_or_default();
        if bus.is_empty() {
            return;
        }
        let kept = std::fs::read_to_string(history_path()).map(|t| model::history_read(&t, &bus)).unwrap_or_default();
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Msg::Data(Box::new(Event::Restored { bus, list: kept.list })));
            let _ = tx.send(Msg::Data(Box::new(Event::Owner(owner))));
        }
    }

    /// It's gone (dismissed, expired, taken back): the app hears why
    pub fn closed(&self, id: u32, reason: u32) {
        let mut aliases = Vec::new();
        if let Ok(mut ids) = self.ids.lock() {
            aliases = ids.forget(id);
            ids.live.remove(&id);
            ids.threads.retain(|_, t| t.0 != id);
            if let Some(p) = ids.pictures.remove(&id) {
                let _ = std::fs::remove_file(p);
            }
        }
        let _ = self.out.send(Out::Closed(id, reason));
        for a in aliases {
            let _ = self.out.send(Out::Closed(a, reason));
        }
    }
    pub fn action(&self, id: u32, key: &str) {
        let _ = self.out.send(Out::Action(id, key.to_string()));
    }
    pub fn replied(&self, id: u32, text: &str) {
        let _ = self.out.send(Out::Replied(id, text.to_string()));
    }
}

static BUS: OnceLock<Bus> = OnceLock::new();

/// The server's handle, once it's started (shell.want("notify"))
pub fn bus() -> Option<&'static Bus> {
    BUS.get()
}

#[derive(Default)]
struct Ids {
    next: u32,
    live: HashSet<u32>,
    /// pictures saved from image-data, by id (removed with the notification)
    pictures: HashMap<u32, PathBuf>,
    saved: u64,
    /// live entries (live.rs): a thread (an event id, or an app's title) ->
    /// its notification and when it last came
    threads: HashMap<String, (u32, i64)>,
    /// ids handed to apps for notifications that joined an entry (a second
    /// message from the same chat): alias -> the entry's id. Notify with no
    /// replaces_id must answer a new id (the spec); Chromium and Electron
    /// apps (WhatsApp) track their notifications by it, and the entry's own
    /// id answered again crashed them (1 Dec)
    aliases: HashMap<u32, u32>,
}

impl Ids {
    /// The entry an id an app holds stands for (itself, or what it joined)
    fn entry(&self, id: u32) -> u32 {
        self.aliases.get(&id).copied().unwrap_or(id)
    }

    /// A new id for an app, never one in use
    fn fresh(&mut self) -> u32 {
        loop {
            let id = self.next;
            self.next = self.next.wrapping_add(1).max(1);
            if !self.live.contains(&id) && !self.aliases.contains_key(&id) {
                return id;
            }
        }
    }

    /// What the app holds for this entry: a fresh alias when it joined one
    /// without asking to replace it, else the entry's own id
    fn answer(&mut self, entry: u32, joined: bool) -> u32 {
        if !joined {
            return entry;
        }
        let alias = self.fresh();
        self.aliases.insert(alias, entry);
        alias
    }

    /// The entry went: its aliases with it (each one is told it closed)
    fn forget(&mut self, entry: u32) -> Vec<u32> {
        let gone: Vec<u32> = self.aliases.iter().filter(|(_, e)| **e == entry).map(|(a, _)| *a).collect();
        for a in &gone {
            self.aliases.remove(a);
        }
        gone
    }
}

/// The kept list's live entries (live.rs), by their event id: an entry from
/// before a restart is still changed, or taken back, by its key (24 Dec:
/// "Tessera is ready to restart" stayed after that restart)
fn kept_threads(list: &[Note]) -> HashMap<String, (u32, i64)> {
    let mut out: HashMap<String, (u32, i64)> = HashMap::new();
    for n in list.iter().filter(|n| !n.key.is_empty()) {
        let t = out.entry(live::thread_key(&n.app_name, &n.key, &n.summary)).or_insert((n.id, n.at));
        if n.at > t.1 {
            *t = (n.id, n.at);
        }
    }
    out
}

/// Tessera's state folder ($XDG_STATE_HOME/tessera: Paths.qml's `state`)
pub fn state_dir() -> PathBuf {
    let base = crate::util::xdg("XDG_STATE_HOME", ".local/state");
    let name = crate::theme::config_path().parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "tessera".into());
    base.join(name)
}

pub fn history_path() -> PathBuf {
    state_dir().join("notifications.json")
}

fn pictures_dir() -> PathBuf {
    state_dir().join("notification-pictures")
}

// ── Hints ───────────────────────────────────────────────────────────────────

fn int(v: &Value) -> Option<i64> {
    Some(match v {
        Value::U8(x) => *x as i64,
        Value::I16(x) => *x as i64,
        Value::U16(x) => *x as i64,
        Value::I32(x) => *x as i64,
        Value::U32(x) => *x as i64,
        Value::I64(x) => *x,
        Value::U64(x) => *x as i64,
        Value::F64(x) => *x as i64,
        Value::Value(x) => return int(x),
        _ => return None,
    })
}

fn string(v: &Value) -> String {
    match v {
        Value::Str(s) => s.to_string(),
        Value::ObjectPath(p) => p.to_string(),
        Value::Value(x) => string(x),
        _ => String::new(),
    }
}

fn boolean(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Value(x) => boolean(x),
        other => int(other).is_some_and(|i| i != 0),
    }
}

/// The hints the shell uses (Quickshell's names, with their old spellings)
pub fn hints_from(h: &HashMap<String, OwnedValue>) -> Hints {
    let get = |k: &str| h.get(k).map(|v| &**v);
    let s = |k: &str| get(k).map(string).unwrap_or_default();
    let path = |p: String| p.strip_prefix("file://").map(str::to_string).unwrap_or(p);
    Hints {
        urgency: get("urgency").and_then(int).map(|u| u.clamp(0, 2) as u8),
        category: s("category"),
        desktop_entry: s("desktop-entry"),
        image_path: path(if h.contains_key("image-path") { s("image-path") } else { s("image_path") }),
        resident: get("resident").is_some_and(boolean),
        transient: get("transient").is_some_and(boolean),
        suppress_sound: get("suppress-sound").is_some_and(boolean),
        sound_file: s("sound-file"),
        value: get("value").and_then(int).map(|v| v as i32),
        reply_placeholder: s("x-kde-reply-placeholder-text"),
        key: s("x-tessera-key"),
        severity: get("x-tessera-severity").and_then(int).map(|v| v.clamp(0, 3) as u8),
        resolved: s("x-tessera-resolved"),
    }
}

/// The picture an app sent as pixels (image-data, or its older names): its
/// size and RGBA bytes
/// The most a notification keeps: its title's and body's characters, an
/// action's label's, and its picture's side (px)
const MAX_SUMMARY: usize = 200;
const MAX_BODY: usize = 4096;
const MAX_REPLY: usize = 4000;
const MAX_ACTION: usize = 64;
const MAX_PICTURE: u32 = 512;

/// `s`'s first `max` characters
fn cap(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map_or(s, |(i, _)| &s[..i])
}

pub fn image_data(h: &HashMap<String, OwnedValue>) -> Option<(u32, u32, Vec<u8>)> {
    let v = ["image-data", "image_data", "icon_data"].iter().find_map(|k| h.get(*k))?;
    let Value::Structure(s) = &**v else { return None };
    let f = s.fields();
    if f.len() != 7 {
        return None;
    }
    let n = |i: usize| int(&f[i]);
    let data: Vec<u8> = Vec::<u8>::try_from(f[6].try_clone().ok()?).ok()?;
    let (w, h) = (n(0)?, n(1)?);
    rgba(w as i32, h as i32, n(2)? as i32, boolean(&f[3]), n(4)? as i32, n(5)? as i32, &data).map(|px| (w as u32, h as u32, px))
}

/// (iiibiiay) pixels as RGBA, 8 bits a sample, 3 or 4 channels, rows `stride` apart
pub fn rgba(w: i32, h: i32, stride: i32, alpha: bool, bits: i32, channels: i32, data: &[u8]) -> Option<Vec<u8>> {
    // (a stride of 0 or less from an app: nothing, never a cast to a huge
    // number that wrapped the check and panicked on a slice, audit #10)
    if w <= 0 || h <= 0 || w > 4096 || h > 4096 || stride <= 0 || bits != 8 || !(channels == 3 || channels == 4) || (alpha && channels != 4) {
        return None;
    }
    let (w, h, stride, ch) = (w as usize, h as usize, stride as usize, channels as usize);
    let need = stride.checked_mul(h - 1).and_then(|n| n.checked_add(w * ch));
    if stride < w * ch || !matches!(need, Some(n) if data.len() >= n) {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &data[y * stride..y * stride + w * ch];
        for px in row.chunks(ch) {
            out.extend_from_slice(&[px[0], px[1], px[2], if ch == 4 { px[3] } else { 255 }]);
        }
    }
    Some(out)
}

// ── The interface ───────────────────────────────────────────────────────────

struct Server {
    tx: Sender<Msg>,
    ids: Arc<Mutex<Ids>>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    /// What the QML server offers (Notifications.qml's NotificationServer)
    fn get_capabilities(&self) -> Vec<&'static str> {
        vec!["persistence", "body", "body-markup", "body-hyperlinks", "actions", "action-icons", "icon-static", "inline-reply"]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(&self, app_name: &str, replaces_id: u32, app_icon: &str, summary: &str, body: &str, actions: Vec<String>, hints: HashMap<String, OwnedValue>, expire_timeout: i32) -> u32 {
        let h = hints_from(&hints);
        // (the pixels read before the ids are locked, and the picture saved
        // after: a big one doesn't hold up every other Notify and Close)
        let pixels = image_data(&hints);
        let Ok(mut ids) = self.ids.lock() else { return 0 };
        // (an alias it was given stands for the entry it joined)
        let replaces_id = ids.entry(replaces_id);
        let live = ids.live.clone();
        let now = now_ms();
        // One entry per thing (live.rs): the same event id, or the same app
        // and title again soon, joins the one that's here
        let thread = live::thread_key(app_name, &h.key, summary);
        let joins = ids.threads.get(&thread).filter(|t| live.contains(&t.0) && live::merges(&thread, t.1, now)).map(|t| t.0);
        let merged = if replaces_id != 0 && live.contains(&replaces_id) {
            model::Merged::Replaces
        } else if joins.is_some() {
            if h.key.is_empty() { model::Merged::Thread } else { model::Merged::Key }
        } else {
            model::Merged::No
        };
        let replaces = if replaces_id != 0 { replaces_id } else { joins.unwrap_or(0) };
        let mut next = ids.next;
        let (id, _) = model::assign_id(|i| live.contains(&i), &mut next, replaces);
        ids.next = next;
        // (joined without asking: the app gets an id of its own)
        let joined = replaces_id == 0 && merged != model::Merged::No;
        let answer = ids.answer(id, joined);
        // over, and to go: the entry closes (an unknown one: nothing to do)
        if live::Resolve::from_str(&h.resolved) == live::Resolve::Remove {
            ids.threads.remove(&thread);
            drop(ids);
            if merged != model::Merged::No {
                let _ = self.tx.send(Msg::Data(Box::new(Event::CloseRequest(id))));
            }
            return answer;
        }
        ids.live.insert(id);
        ids.threads.retain(|_, t| t.0 != id);
        ids.threads.insert(thread, (id, now));
        // pixels: saved as a picture file (a new name each time: a picture
        // that changes under the same name would stay cached)
        let mut picture = String::new();
        let saved_n = if pixels.is_some() {
            ids.saved += 1;
            Some(ids.saved)
        } else {
            None
        };
        drop(ids);
        if let (Some((w, hh, px)), Some(n)) = (pixels, saved_n) {
            let dir = pictures_dir();
            let file = dir.join(format!("{id}-{}-{n}.png", std::process::id()));
            // (a card shows it small: a big one is made 512 px at most before
            // it's encoded, which keeps the encode, and the file, small)
            let saved = std::fs::create_dir_all(&dir).is_ok()
                && image::RgbaImage::from_raw(w, hh, px).is_some_and(|img| {
                    let img = image::DynamicImage::ImageRgba8(img);
                    let img = if w > MAX_PICTURE || hh > MAX_PICTURE { img.thumbnail(MAX_PICTURE, MAX_PICTURE) } else { img };
                    img.save(&file).is_ok()
                });
            if saved {
                // (closed while it was saved: the file goes too)
                let kept = match self.ids.lock() {
                    Ok(mut ids) if ids.live.contains(&id) => {
                        if let Some(old) = ids.pictures.insert(id, file.clone()) {
                            let _ = std::fs::remove_file(old);
                        }
                        true
                    }
                    _ => false,
                };
                if kept {
                    picture = file.to_string_lossy().into_owned();
                } else {
                    let _ = std::fs::remove_file(&file);
                }
            }
        }
        // (what any app sends, kept to what a card can show: copied into the
        // history and parsed again on the UI thread)
        let actions: Vec<String> = actions.iter().enumerate().map(|(i, a)| if i % 2 == 1 { cap(a, MAX_ACTION).to_string() } else { a.clone() }).collect();
        let mut n = model::note_from(id, app_name, app_icon, cap(summary, MAX_SUMMARY), cap(body, MAX_BODY), &actions, &h, expire_timeout, &picture, now);
        n.merged = merged;
        let _ = self.tx.send(Msg::Data(Box::new(Event::Notify(n))));
        answer
    }

    fn close_notification(&self, id: u32) {
        let entry = self.ids.lock().ok().map(|ids| ids.entry(id)).filter(|e| *e != 0);
        let live = entry.is_some_and(|e| self.ids.lock().is_ok_and(|ids| ids.live.contains(&e)));
        if let (true, Some(e)) = (live, entry) {
            let _ = self.tx.send(Msg::Data(Box::new(Event::CloseRequest(e))));
        }
    }

    #[zbus(out_args("name", "vendor", "version", "spec_version"))]
    fn get_server_information(&self) -> (String, String, String, String) {
        ("tessera".into(), "tessera".into(), env!("CARGO_PKG_VERSION").into(), "1.2".into())
    }
}

/// Lets another program of yours press a notification's button or send its
/// typed reply: Mira, for a tap on the phone. The standard has no way to.
/// (No more than any program on this bus can do already: it could own the
/// name itself.) False: that one's gone, or nothing to do
struct Remote {
    tx: Sender<Msg>,
    ids: Arc<Mutex<Ids>>,
}

impl Remote {
    /// The entry on screen for an id an app was given
    fn live(&self, id: u32) -> Option<u32> {
        let ids = self.ids.lock().ok()?;
        Some(ids.entry(id)).filter(|e| *e != 0 && ids.live.contains(e))
    }
    fn say(&self, e: Event) -> bool {
        self.tx.send(Msg::Data(Box::new(e))).is_ok()
    }
}

#[zbus::interface(name = "org.tessera.Notifications1")]
impl Remote {
    fn invoke(&self, id: u32, key: &str) -> bool {
        self.live(id).is_some_and(|e| self.say(Event::Press(e, key.to_string())))
    }
    fn reply(&self, id: u32, text: &str) -> bool {
        let text = cap(text.trim(), MAX_REPLY);
        !text.is_empty() && self.live(id).is_some_and(|e| self.say(Event::Reply(e, text.to_string())))
    }
}

/// The bus's id (the same for every connection to one bus): the list's file
/// is kept for it
fn bus_id(conn: &Connection) -> String {
    conn.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "GetId", &())
        .ok()
        .and_then(|m| m.body().deserialize::<String>().ok())
        .unwrap_or_default()
}

pub fn spawn(tx: Sender<Msg>) {
    let (out_tx, out_rx) = mpsc::channel::<Out>();
    let ids = Arc::new(Mutex::new(Ids { next: 1, ..Default::default() }));
    let facts = Arc::new(Mutex::new((String::new(), false)));
    let _ = BUS.set(Bus { out: out_tx, ids: ids.clone(), facts: facts.clone(), tx: Arc::new(Mutex::new(tx.clone())) });
    std::thread::spawn(move || {
        let conn = loop {
            match Connection::session() {
                Ok(c) => break c,
                Err(e) => {
                    eprintln!("tessera-ui: notifications: no session bus ({e}); trying again");
                    std::thread::sleep(std::time::Duration::from_secs(5));
                }
            }
        };
        // The list kept from the last run on this bus, its ids still live
        let bus = bus_id(&conn);
        if let Ok(mut f) = facts.lock() {
            f.0 = bus.clone();
        }
        let text = std::fs::read_to_string(history_path()).unwrap_or_default();
        let kept = model::history_read(&text, &bus);
        if !text.is_empty() && model::history_stale(&text, &bus) {
            let _ = std::fs::remove_file(history_path());
        }
        // (and the half-written ones an older version could leave beside it)
        let _ = std::fs::remove_file(history_path().with_extension("json.tmp"));
        drop(text);
        if let Ok(mut i) = ids.lock() {
            i.next = kept.next_id();
            i.live = kept.list.iter().map(|n| n.id).collect();
            i.threads = kept_threads(&kept.list);
            let dir = pictures_dir();
            for n in &kept.list {
                if n.image.starts_with(dir.to_string_lossy().as_ref()) {
                    i.pictures.insert(n.id, PathBuf::from(&n.image));
                }
            }
            // Pictures no kept entry names (a run that crashed before its list
            // was saved, another session bus's) go: nothing else removes them.
            // (before serving: no picture of this run is there yet)
            let named: std::collections::HashSet<PathBuf> = i.pictures.values().cloned().collect();
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                if !named.contains(&p) && p.extension().is_some_and(|x| x == "png") {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        if tx.send(Msg::Data(Box::new(Event::Restored { bus, list: kept.list }))).is_err() {
            return;
        }
        if let Err(e) = conn.object_server().at(PATH, Server { tx: tx.clone(), ids: ids.clone() }) {
            eprintln!("tessera-ui: notifications: can't serve {PATH}: {e}");
            return;
        }
        if let Err(e) = conn.object_server().at(PATH, Remote { tx: tx.clone(), ids: ids.clone() }) {
            eprintln!("tessera-ui: notifications: other programs can't press buttons: {e}");
        }
        // Signals back to the apps, from the part
        let c2 = conn.clone();
        std::thread::spawn(move || {
            while let Ok(o) = out_rx.recv() {
                let r = match o {
                    Out::Closed(id, why) => c2.emit_signal(None::<&str>, PATH, NAME, "NotificationClosed", &(id, why)),
                    Out::Action(id, key) => c2.emit_signal(None::<&str>, PATH, NAME, "ActionInvoked", &(id, key.as_str())),
                    Out::Replied(id, text) => c2.emit_signal(None::<&str>, PATH, NAME, "NotificationReplied", &(id, text.as_str())),
                };
                if let Err(e) = r {
                    eprintln!("tessera-ui: notifications: signal: {e}");
                }
            }
        });
        // The name: watched before it's asked for (a NameAcquired can't slip
        // by), asked for with no flags: queued behind a holder, not taken
        let rule = |member: &'static str| MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.freedesktop.DBus").and_then(|b| b.member(member)).and_then(|b| b.arg(0, NAME)).map(|b| b.build());
        let (Ok(acq), Ok(lost)) = (rule("NameAcquired"), rule("NameLost")) else { return };
        let (Ok(mut acquired), Ok(lost)) = (MessageIterator::for_match_rule(acq, &conn, Some(8)), MessageIterator::for_match_rule(lost, &conn, Some(8))) else { return };
        let tx2 = tx.clone();
        let facts2 = facts.clone();
        std::thread::spawn(move || {
            for m in lost.flatten() {
                if m.body().deserialize::<&str>().is_ok_and(|n| n == NAME) {
                    if let Ok(mut f) = facts2.lock() {
                        f.1 = false;
                    }
                    if tx2.send(Msg::Data(Box::new(Event::Owner(false)))).is_err() {
                        return;
                    }
                }
            }
        });
        match conn.request_name_with_flags(NAME, Default::default()) {
            Ok(zbus::fdo::RequestNameReply::PrimaryOwner) | Ok(zbus::fdo::RequestNameReply::AlreadyOwner) => {
                if let Ok(mut f) = facts.lock() {
                    f.1 = true;
                }
                let _ = tx.send(Msg::Data(Box::new(Event::Owner(true))));
            }
            Ok(_) => eprintln!("tessera-ui: notifications: {NAME} is held (the QML shell's server?): waiting for it"),
            Err(e) => {
                eprintln!("tessera-ui: notifications: can't ask for {NAME}: {e}");
                return;
            }
        }
        // (queued: the bus hands it over when the holder leaves)
        for m in acquired.by_ref().flatten() {
            if m.body().deserialize::<&str>().is_ok_and(|n| n == NAME) {
                if let Ok(mut f) = facts.lock() {
                    f.1 = true;
                }
                if tx.send(Msg::Data(Box::new(Event::Owner(true)))).is_err() {
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_from_before_a_restart_is_taken_back_by_its_key() {
        let note = |id: u32, app: &str, key: &str, at: i64| Note { id, app_name: app.into(), key: key.into(), summary: "Ready".into(), at, ..Default::default() };
        let list = [note(4, "Tessera", "tessera-update", 10), note(7, "Tessera", "tessera-update", 20), note(5, "Chat", "", 30)];
        let threads = kept_threads(&list);
        assert_eq!(threads.len(), 1); // (one without a key joins nothing after a restart)
        let (tx, rx) = smithay_client_toolkit::reexports::calloop::channel::channel();
        let ids = Arc::new(Mutex::new(Ids { next: 8, live: list.iter().map(|n| n.id).collect(), threads, ..Default::default() }));
        let s = Server { tx, ids };
        let hint = |k: &str, v: &str| (k.to_string(), OwnedValue::try_from(Value::from(v.to_string())).unwrap());
        s.notify("Tessera", 0, "", "Tessera", "", vec![], HashMap::from([hint("x-tessera-key", "tessera-update"), hint("x-tessera-resolved", "remove")]), -1);
        let Ok(Msg::Data(d)) = rx.try_recv() else { panic!("nothing was closed") };
        assert!(matches!(d.downcast_ref::<Event>(), Some(Event::CloseRequest(7)))); // (the newest)
    }

    #[test]
    fn another_program_presses_and_replies() {
        let (tx, rx) = smithay_client_toolkit::reexports::calloop::channel::channel();
        let ids = Arc::new(Mutex::new(Ids { next: 1, ..Default::default() }));
        let s = Server { tx: tx.clone(), ids: ids.clone() };
        let first = s.notify("Chat", 0, "", "Ann", "Hi", vec![], HashMap::new(), -1);
        let second = s.notify("Chat", 0, "", "Ann", "Lunch?", vec![], HashMap::new(), -1);
        while rx.try_recv().is_ok() {}
        let r = Remote { tx, ids: ids.clone() };
        let mut heard = |want: &dyn Fn(&Event) -> bool| {
            let Ok(Msg::Data(d)) = rx.try_recv() else { return false };
            d.downcast_ref::<Event>().is_some_and(want)
        };
        // (by the id the app was given: the entry it joined)
        assert!(r.invoke(second, "read"));
        assert!(heard(&|e| matches!(e, Event::Press(i, k) if *i == first && k == "read")));
        assert!(r.reply(second, "  on my way "));
        assert!(heard(&|e| matches!(e, Event::Reply(i, t) if *i == first && t == "on my way")));
        assert!(!r.reply(first, "  ") && !r.invoke(99, "read") && !r.invoke(0, "read"));
        ids.lock().unwrap().live.clear();
        assert!(!r.invoke(first, "read") && !r.reply(first, "hi"), "gone");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_joined_notification_gets_an_id_of_its_own() {
        // (1 Dec: a second WhatsApp message from the same chat joined the
        // first one's entry and the app got that entry's id again; Chromium
        // tracks its notifications by id, and WhatsApp crashed)
        let (tx, rx) = smithay_client_toolkit::reexports::calloop::channel::channel();
        let ids = Arc::new(Mutex::new(Ids { next: 1, ..Default::default() }));
        let s = Server { tx, ids: ids.clone() };
        let first = s.notify("WhatsApp", 0, "", "Ann", "Hi", vec![], HashMap::new(), -1);
        let second = s.notify("WhatsApp", 0, "", "Ann", "Lunch?", vec![], HashMap::new(), -1);
        assert_ne!(first, second, "a new notification, a new id");
        // (one entry on screen: the second one updates the first)
        assert_eq!(ids.lock().unwrap().entry(second), first);
        assert_eq!(ids.lock().unwrap().live.len(), 1);
        // the app replacing or closing by the id it was given reaches the entry
        let third = s.notify("WhatsApp", second, "", "Ann", "See you", vec![], HashMap::new(), -1);
        assert_eq!(third, first, "replaces_id: that entry's own id, as asked");
        s.close_notification(second);
        let mut closes = 0;
        while let Ok(m) = rx.try_recv() {
            if let Msg::Data(d) = m {
                if let Some(Event::CloseRequest(e)) = d.downcast_ref::<Event>() {
                    assert_eq!(*e, first);
                    closes += 1;
                }
            }
        }
        assert_eq!(closes, 1);
        // the entry closed: every id the app holds for it is told so
        assert_eq!(ids.lock().unwrap().forget(first), vec![second]);
        assert!(ids.lock().unwrap().aliases.is_empty());
        // another chat: its own entry, its own id
        let other = s.notify("WhatsApp", 0, "", "Bob", "Yo", vec![], HashMap::new(), -1);
        assert!(other != first && other != second);
    }
    use zbus::zvariant::{Structure, StructureBuilder};

    #[test]
    fn what_an_app_sends_is_capped_by_characters() {
        assert_eq!(cap("héllo", 2), "hé");
        assert_eq!(cap("hi", 200), "hi");
        assert_eq!(cap(&"é".repeat(5000), MAX_BODY).chars().count(), MAX_BODY);
    }

    fn ov(v: Value<'static>) -> OwnedValue {
        OwnedValue::try_from(v).unwrap()
    }

    #[test]
    fn hints() {
        let mut h: HashMap<String, OwnedValue> = HashMap::new();
        h.insert("urgency".into(), ov(Value::U8(2)));
        h.insert("category".into(), ov(Value::from("im.received")));
        h.insert("desktop-entry".into(), ov(Value::from("org.example.Chat")));
        h.insert("image-path".into(), ov(Value::from("file:///tmp/a.png")));
        h.insert("resident".into(), ov(Value::Bool(true)));
        h.insert("transient".into(), ov(Value::I32(1)));
        h.insert("value".into(), ov(Value::I32(40)));
        h.insert("x-kde-reply-placeholder-text".into(), ov(Value::from("Reply to Ann")));
        let x = hints_from(&h);
        assert_eq!(x.urgency, Some(2));
        assert_eq!(x.category, "im.received");
        assert_eq!(x.desktop_entry, "org.example.Chat");
        assert_eq!(x.image_path, "/tmp/a.png");
        assert!(x.resident && x.transient && !x.suppress_sound);
        assert_eq!(x.value, Some(40));
        assert_eq!(x.reply_placeholder, "Reply to Ann");
        // an int urgency (some apps), the old spelling of image-path, nothing
        let mut h: HashMap<String, OwnedValue> = HashMap::new();
        h.insert("urgency".into(), ov(Value::U32(7)));
        h.insert("image_path".into(), ov(Value::from("/p.png")));
        let x = hints_from(&h);
        assert_eq!((x.urgency, x.image_path.as_str()), (Some(2), "/p.png"));
        assert_eq!(hints_from(&HashMap::new()), Hints::default());
    }

    fn picture(w: i32, h: i32, stride: i32, alpha: bool, ch: i32, data: Vec<u8>) -> HashMap<String, OwnedValue> {
        let s: Structure = StructureBuilder::new().add_field(w).add_field(h).add_field(stride).add_field(alpha).add_field(8i32).add_field(ch).add_field(data).build().unwrap();
        let mut m = HashMap::new();
        m.insert("image-data".to_string(), ov(Value::Structure(s)));
        m
    }

    #[test]
    fn pixels() {
        // 2x1 RGB with a padded row (stride 8)
        let (w, h, px) = image_data(&picture(2, 1, 8, false, 3, vec![1, 2, 3, 4, 5, 6, 0, 0])).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(px, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        let (_, _, px) = image_data(&picture(1, 2, 4, true, 4, vec![9, 8, 7, 6, 5, 4, 3, 2])).unwrap();
        assert_eq!(px, vec![9, 8, 7, 6, 5, 4, 3, 2]);
        // too short, or nonsense: nothing
        assert!(image_data(&picture(4, 4, 16, true, 4, vec![0; 10])).is_none());
        assert!(rgba(1, 1, 4, true, 3, 4, &[0; 4]).is_none());
        assert!(rgba(0, 1, 4, true, 8, 4, &[0; 4]).is_none());
    }

    #[test]
    fn a_bad_stride_is_no_picture_never_a_panic() {
        // (audit #10: a negative stride once cast to a huge one, wrapped the
        // length check and panicked with the ids locked)
        assert!(rgba(4, 2, -4, true, 8, 4, &[0; 32]).is_none());
        assert!(image_data(&picture(4, 2, -4, true, 4, vec![0; 32])).is_none());
        assert!(rgba(4, 2, 0, true, 8, 4, &[0; 32]).is_none());
        assert!(rgba(4, 4096, i32::MAX, true, 8, 4, &[0; 64]).is_none());
        // (a sound one still reads)
        assert_eq!(rgba(1, 2, 4, true, 8, 4, &[1, 2, 3, 4, 5, 6, 7, 8]), Some(vec![1, 2, 3, 4, 5, 6, 7, 8]));
    }
}
