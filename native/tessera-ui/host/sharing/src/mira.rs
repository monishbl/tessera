//! Phone Continuity through Mira (tessera_core::mira; Mira's
//! docs/DESKTOP-API.md): the paired phone's link for the shell, and its
//! notifications here. A service of its own beside Sharing ("Mira"), off
//! unless Mira is set up: without ~/.config/mira/admin.token nothing is asked
//! (its thread looks for the file every 30 s, quietly).
//!
//! The link: mirad's event stream (GET /v1/events), each answer proven
//! mirad's (X-Mira-Proof), again after it ends with a back-off (1 s doubling
//! to 30 s; quiet while mirad isn't running). Every `snapshot` replaces all
//! that's known. Published as `phone.mira`: { installed, running, linked,
//! name, link, clipboardToPhone } (Settings → Phone; host-sharing's own
//! `phone` publish keeps it).
//!
//! Notifications (`phone.mirrorNotifications`, on by default; only while a
//! phone is linked, as mirad keeps them only then): each one the phone posts
//! becomes a notification here through the session's notification server,
//! org.freedesktop.Notifications, as any app's: so Focus modes, Do Not
//! Disturb, banners, the island and Notification Center treat it exactly as
//! the rest. The app's name says the phone ("Chat on Test phone"); its icon
//! is the desktop app's of the same name when there is one (then its
//! desktop-entry too, so a Focus mode that lets that app through lets its
//! phone notifications through), else a phone. A call (`call: true`) goes as
//! category "call": the island's ringing card (today/calls.rs), as an app's
//! call does. One entry per phone id: an update replaces it (replaces_id),
//! removed on the phone closes it here, and dismissed here (the server's
//! NotificationClosed with reason 2: a person's dismiss or click, never a
//! banner timing out) asks mirad to dismiss it (only when it's clearable).
//! The phone ids' notification ids are kept in $XDG_RUNTIME_DIR, so a shell
//! started again closes the ones it showed before when the phone drops them.
//!
//! The clipboard both ways is mirad's own (Mira's Admin → Files); this only
//! shows its setting. The lock screen's "Unlock with your phone" asks mirad
//! itself (surfaces/lock), never through here.

use serde_json::{json, Value};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tessera_core::host::{Host, Service};
use tessera_core::mira::{self, Event, PhoneNote};

const NAME: &str = "Mira";

/// A phone notification older than this when the stream (re)starts isn't
/// shown (the phone sends its whole list after each connect: yesterday's
/// messages aren't news). Its updates and removals are still followed
pub const FRESH_MS: i64 = 5 * 60_000;

/// The notification server's reasons (the spec's)
const DISMISSED: u32 = 2;

/// What the service tells its outbox thread to do
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// show it here, or replace the one shown for this phone id
    Show { note: PhoneNote, icon: String, entry: String },
    /// close the one shown for this phone id
    Close(String),
    /// ask mirad to dismiss it (POST /v1/notifications/{id}/dismiss)
    Dismiss(String),
}

/// What's known of one phone notification
#[derive(Clone, Debug, PartialEq)]
struct Known {
    /// its content (an update with the same isn't shown again)
    sig: String,
    /// shown here now
    shown: bool,
    clearable: bool,
    call: bool,
}

fn sig(n: &PhoneNote) -> String {
    format!("{}\u{1f}{}\u{1f}{}\u{1f}{}", n.app, n.title, n.text, n.device_name)
}

/// The phone notifications and what's shown of them: pure, the service's
/// decisions (tested below); the outbox does what it returns
#[derive(Default)]
pub struct Mirror {
    known: HashMap<String, Known>,
    /// dismissed here (with its content then): not shown again unless it changes
    dismissed: HashMap<String, String>,
    pub on: bool,
}

impl Mirror {
    /// Ids shown in an earlier run (the outbox's kept list): kept until a
    /// snapshot says whether they're still on the phone
    pub fn adopt(&mut self, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            self.known.entry(id).or_insert(Known { sig: String::new(), shown: true, clearable: false, call: false });
        }
    }

    fn show(&mut self, n: &PhoneNote, fresh: bool) -> Vec<Act> {
        let s = sig(n);
        if self.dismissed.get(&n.id) == Some(&s) {
            return vec![];
        }
        self.dismissed.remove(&n.id);
        let k = self.known.get(&n.id).cloned();
        match k {
            // (adopted from the last run: the same one, still shown)
            Some(k) if k.shown && k.sig.is_empty() => {
                self.known.insert(n.id.clone(), Known { sig: s, shown: true, clearable: n.clearable, call: n.call });
                vec![]
            }
            Some(k) if k.sig == s => {
                self.known.insert(n.id.clone(), Known { clearable: n.clearable, ..k });
                vec![]
            }
            // A call changed on the phone (answered there, or now ongoing):
            // the ringing here stops, it never rings again
            Some(k) if k.call || n.call => {
                self.known.insert(n.id.clone(), Known { sig: s, shown: false, clearable: n.clearable, call: true });
                if k.shown {
                    vec![Act::Close(n.id.clone())]
                } else {
                    vec![]
                }
            }
            Some(k) => {
                let show = self.on && (k.shown || fresh);
                self.known.insert(n.id.clone(), Known { sig: s, shown: show, clearable: n.clearable, call: false });
                if show {
                    vec![Act::Show { note: n.clone(), icon: String::new(), entry: String::new() }]
                } else {
                    vec![]
                }
            }
            None => {
                let show = self.on && fresh;
                self.known.insert(n.id.clone(), Known { sig: s, shown: show, clearable: n.clearable, call: n.call });
                if show {
                    vec![Act::Show { note: n.clone(), icon: String::new(), entry: String::new() }]
                } else {
                    vec![]
                }
            }
        }
    }

    /// The phone posted one (or changed it)
    pub fn posted(&mut self, n: &PhoneNote, now_ms: i64) -> Vec<Act> {
        // (posted now: fresh, whatever the phone's clock says)
        let _ = now_ms;
        self.show(n, true)
    }

    /// Everything as it is now: the ones gone go, new ones show if they're recent
    pub fn snapshot(&mut self, notes: &[PhoneNote], now_ms: i64) -> Vec<Act> {
        let ids: HashSet<&str> = notes.iter().map(|n| n.id.as_str()).collect();
        let mut out = Vec::new();
        let gone: Vec<String> = self.known.keys().filter(|k| !ids.contains(k.as_str())).cloned().collect();
        for id in gone {
            out.extend(self.removed(&id));
        }
        self.dismissed.retain(|k, _| ids.contains(k.as_str()));
        for n in notes {
            // (the phone's clock: a little ahead counts as now)
            let fresh = (now_ms - n.time).abs() < FRESH_MS;
            out.extend(self.show(n, fresh));
        }
        out
    }

    /// Gone on the phone (or its link ended): closed here
    pub fn removed(&mut self, id: &str) -> Vec<Act> {
        self.dismissed.remove(id);
        match self.known.remove(id) {
            Some(k) if k.shown => vec![Act::Close(id.to_string())],
            _ => vec![],
        }
    }

    /// The notification server closed ours (`reason`, the spec's): a
    /// person's dismiss asks mirad to dismiss it too, when the phone allows it
    pub fn closed_here(&mut self, id: &str, reason: u32) -> Vec<Act> {
        let Some(k) = self.known.get_mut(id) else { return vec![] };
        if !k.shown {
            return vec![];
        }
        k.shown = false;
        if reason != DISMISSED {
            return vec![];
        }
        self.dismissed.insert(id.to_string(), k.sig.clone());
        if k.clearable {
            vec![Act::Dismiss(id.to_string())]
        } else {
            vec![]
        }
    }

    /// The setting turned off: everything shown goes (nothing is asked of the phone)
    pub fn set_on(&mut self, on: bool) -> Vec<Act> {
        if on == self.on {
            return vec![];
        }
        self.on = on;
        if on {
            return vec![];
        }
        let mut out = Vec::new();
        for (id, k) in self.known.iter_mut() {
            if k.shown {
                k.shown = false;
                out.push(Act::Close(id.clone()));
            }
        }
        out
    }
}

/// The app's name on a notification: "Chat on Test phone"
pub fn app_label(n: &PhoneNote) -> String {
    let app = if n.app.trim().is_empty() { n.package.rsplit('.').next().unwrap_or("Phone").to_string() } else { n.app.trim().to_string() };
    if n.device_name.trim().is_empty() {
        app
    } else {
        format!("{app} on {}", n.device_name.trim())
    }
}

/// Phone text as a notification body: the spec's body is markup, and this
/// is plain text from another app on the phone
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The desktop app a phone app matches, by its name or its package's last
/// part ("org.example.chat" -> "chat"): (icon, desktop id)
fn desktop_app(apps: Option<&tessera_core::services::apps::Apps>, n: &PhoneNote) -> Option<(String, String)> {
    let apps = apps?;
    let last = n.package.rsplit('.').next().unwrap_or("");
    [n.app.as_str(), last]
        .iter()
        .filter(|k| k.len() >= 3)
        .find_map(|k| apps.entries.iter().find(|e| !e.no_display && (e.name.eq_ignore_ascii_case(k) || e.id.rsplit('.').next().is_some_and(|l| l.eq_ignore_ascii_case(k)))))
        .filter(|e| !e.icon.is_empty())
        .map(|e| (e.icon.clone(), e.id.clone()))
}

// ── The threads ─────────────────────────────────────────────────────────────

enum Msg {
    Running(bool),
    Installed(bool),
    Ev(Event),
    /// the server closed one of ours: (phone id, reason)
    Closed(String, u32),
}

/// The notification ids of the phone ids shown, shared by the outbox and the
/// closed-signal watch (and kept in the runtime folder)
#[derive(Default)]
struct Ids {
    by_phone: HashMap<String, u32>,
    by_ours: HashMap<u32, String>,
}

fn ids_file() -> std::path::PathBuf {
    let run = std::env::var("XDG_RUNTIME_DIR").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::getuid() }));
    std::path::PathBuf::from(run).join("tessera-mira-notes.json")
}

impl Ids {
    fn load() -> Self {
        let mut ids = Ids::default();
        if let Ok(v) = std::fs::read_to_string(ids_file()).map(|t| serde_json::from_str::<HashMap<String, u32>>(&t).unwrap_or_default()) {
            for (k, n) in v {
                if mira::note_id_ok(&k) && n > 0 {
                    ids.by_ours.insert(n, k.clone());
                    ids.by_phone.insert(k, n);
                }
            }
        }
        ids
    }
    fn save(&self) {
        let _ = tessera_core::util::write_atomic(&ids_file(), serde_json::to_string(&self.by_phone).unwrap_or_default().as_bytes());
    }
}

fn session() -> Option<zbus::blocking::Connection> {
    zbus::blocking::Connection::session().ok()
}

/// The outbox: notifications shown and closed through the server, and
/// dismisses sent to mirad, one at a time, in order
fn outbox(rx: mpsc::Receiver<Act>, ids: Arc<Mutex<Ids>>) {
    let mut conn: Option<zbus::blocking::Connection> = None;
    for act in rx {
        match act {
            Act::Show { note, icon, entry } => {
                if conn.is_none() {
                    conn = session();
                }
                let Some(c) = conn.as_ref() else { continue };
                let replaces = ids.lock().ok().and_then(|i| i.by_phone.get(&note.id).copied()).unwrap_or(0);
                let mut hints: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
                hints.insert("urgency", zbus::zvariant::Value::U8(1));
                if note.call {
                    // (the island's ringing card, as an app's call: model::is_call)
                    hints.insert("category", zbus::zvariant::Value::from("call"));
                } else {
                    hints.insert("category", zbus::zvariant::Value::from("im.received"));
                    if !entry.is_empty() {
                        hints.insert("desktop-entry", zbus::zvariant::Value::from(entry.as_str()));
                    }
                }
                let app = app_label(&note);
                let icon = if icon.is_empty() { "phone".to_string() } else { icon };
                let r = c.call_method(
                    Some("org.freedesktop.Notifications"),
                    "/org/freedesktop/Notifications",
                    Some("org.freedesktop.Notifications"),
                    "Notify",
                    &(app.as_str(), replaces, icon.as_str(), note.title.as_str(), escape(&note.text).as_str(), Vec::<&str>::new(), hints, -1i32),
                );
                match r.and_then(|m| m.body().deserialize::<u32>()) {
                    Ok(n) => {
                        if let Ok(mut i) = ids.lock() {
                            if let Some(old) = i.by_phone.insert(note.id.clone(), n) {
                                i.by_ours.remove(&old);
                            }
                            i.by_ours.insert(n, note.id.clone());
                            i.save();
                        }
                    }
                    Err(e) => {
                        eprintln!("tessera-ui: mira: a phone notification wasn't shown ({e})");
                        conn = None;
                    }
                }
            }
            Act::Close(id) => {
                let n = ids.lock().ok().and_then(|mut i| {
                    let n = i.by_phone.remove(&id);
                    if let Some(n) = n {
                        i.by_ours.remove(&n);
                        i.save();
                    }
                    n
                });
                let Some(n) = n else { continue };
                if conn.is_none() {
                    conn = session();
                }
                if let Some(c) = conn.as_ref() {
                    if c.call_method(Some("org.freedesktop.Notifications"), "/org/freedesktop/Notifications", Some("org.freedesktop.Notifications"), "CloseNotification", &(n,)).is_err() {
                        conn = None;
                    }
                }
            }
            Act::Dismiss(id) => {
                if !mira::note_id_ok(&id) {
                    continue;
                }
                let Ok(token) = mira::read_token() else { continue };
                match mira::request("POST", &format!("/v1/notifications/{id}/dismiss"), &token, None, Duration::from_secs(3)) {
                    // (404: already gone; 409: not clearable, an ongoing call)
                    Ok((200 | 404 | 409, _)) => {}
                    Ok((s, _)) => eprintln!("tessera-ui: mira: dismiss on the phone: HTTP {s}"),
                    Err(e) => eprintln!("tessera-ui: mira: dismiss on the phone: {e}"),
                }
            }
        }
    }
}

/// The server's NotificationClosed for ours: (phone id, reason) to the service
fn closed_watch(ids: Arc<Mutex<Ids>>, send: impl Fn(Box<dyn Any + Send>) + Send + 'static, stop: Arc<AtomicBool>) {
    let run = || -> zbus::Result<()> {
        let conn = zbus::blocking::Connection::session()?;
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.freedesktop.Notifications")?.interface("org.freedesktop.Notifications")?.member("NotificationClosed")?.path("/org/freedesktop/Notifications")?.build();
        let it = zbus::blocking::MessageIterator::for_match_rule(rule, &conn, Some(64))?;
        for m in it {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let Ok(m) = m else { continue };
            let Ok((n, reason)) = m.body().deserialize::<(u32, u32)>() else { continue };
            let id = ids.lock().ok().and_then(|mut i| {
                let id = i.by_ours.remove(&n);
                if let Some(id) = &id {
                    i.by_phone.remove(id);
                    i.save();
                }
                id
            });
            if let Some(id) = id {
                send(Box::new(Msg::Closed(id, reason)));
            }
        }
        Ok(())
    };
    while !stop.load(Ordering::Relaxed) {
        if let Err(e) = run() {
            eprintln!("tessera-ui: mira: no notification signals ({e}); again shortly");
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// The back-off after the stream ended or couldn't start: 1 s doubling to 30 s
pub fn backoff(fails: u32) -> Duration {
    Duration::from_secs(1u64 << fails.min(5)).min(Duration::from_secs(30))
}

fn sleep_unless(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250).min(end.saturating_duration_since(Instant::now())));
    }
}

/// The event stream, again after it ends (quiet while there's no mirad)
fn stream(send: impl Fn(Box<dyn Any + Send>) + Send + 'static, stop: Arc<AtomicBool>) {
    use std::io::Read;
    let mut fails = 0u32;
    let mut told_token = String::new();
    let mut installed = None;
    while !stop.load(Ordering::Relaxed) {
        let have = mira::installed();
        if installed != Some(have) {
            installed = Some(have);
            send(Box::new(Msg::Installed(have)));
        }
        if !have {
            sleep_unless(&stop, Duration::from_secs(30));
            continue;
        }
        let token = match mira::read_token() {
            Ok(t) => t,
            Err(why) => {
                if why != told_token {
                    eprintln!("tessera-ui: mira: token refused: {why}");
                    told_token = why;
                }
                sleep_unless(&stop, Duration::from_secs(30));
                continue;
            }
        };
        let started = Instant::now();
        match mira::open_events(&token) {
            Ok(mut reader) => {
                send(Box::new(Msg::Running(true)));
                let mut sse = mira::Sse::default();
                let mut buf = [0u8; 8192];
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let k = match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(k) => k,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    for (name, data) in sse.feed(&buf[..k]) {
                        if let Some(e) = mira::event_from(&name, &data) {
                            send(Box::new(Msg::Ev(e)));
                        }
                    }
                }
                send(Box::new(Msg::Running(false)));
            }
            // (the token changed: read again next time)
            Err(mira::Refused::Token) => {
                if told_token != "401" {
                    eprintln!("tessera-ui: mira: mirad refused the token");
                    told_token = "401".into();
                }
            }
            // (no mirad, or something else on the port: quiet)
            Err(mira::Refused::NotRunning) => {}
        }
        // (a stream that lasted a while starts the back-off over)
        if started.elapsed() > Duration::from_secs(30) {
            fails = 0;
        }
        sleep_unless(&stop, backoff(fails));
        fails = fails.saturating_add(1);
    }
}

// ── The service ─────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct Mira {
    mirror: Mirror,
    state: mira::State,
    installed: bool,
    running: bool,
    out: Option<mpsc::Sender<Act>>,
    stop: Arc<AtomicBool>,
    last: Value,
}

impl Mira {
    fn wanted(h: &Host) -> bool {
        h.cfg()["phone"]["mirrorNotifications"].as_bool().unwrap_or(true)
    }

    fn run(&mut self, h: &Host, acts: Vec<Act>) {
        let Some(out) = &self.out else { return };
        let apps = h.st.shell.get::<tessera_core::services::apps::Apps>();
        for a in acts {
            let a = match a {
                Act::Show { note, .. } => {
                    // (a call: no desktop app's entry, so Answer never opens one)
                    let (icon, entry) = desktop_app(apps, &note).unwrap_or_default();
                    let entry = if note.call { String::new() } else { entry };
                    Act::Show { note, icon, entry }
                }
                a => a,
            };
            let _ = out.send(a);
        }
    }

    fn event(&mut self, h: &Host, e: Event) {
        let now = tessera_core::util::now_ms();
        let acts = match e {
            Event::Snapshot(st, notes) => {
                self.state = st;
                self.mirror.snapshot(&notes, now)
            }
            Event::Link { up, phone } => {
                if up {
                    self.state.linked = true;
                    // (the best-linked phone: a later link of another phone
                    // doesn't take its place unless there's none)
                    if self.state.phone.as_ref().is_none_or(|p| phone.as_ref().is_some_and(|q| q.id == p.id)) {
                        self.state.phone = phone;
                    }
                } else if self.state.phone.as_ref().is_some_and(|p| phone.as_ref().is_none_or(|q| q.id == p.id)) {
                    self.state.phone = None;
                    self.state.linked = false;
                }
                vec![]
            }
            Event::Posted(n) => self.mirror.posted(&n, now),
            Event::Removed(id, _) => self.mirror.removed(&id),
            Event::Clipboard => vec![],
        };
        self.run(h, acts);
    }

    fn publish(&mut self, h: &mut Host) {
        let p = self.state.phone.clone().unwrap_or_default();
        let linked = self.running && self.state.linked;
        let v = json!({
            "installed": self.installed, "running": self.running, "linked": linked,
            "name": if linked { p.name } else { String::new() }, "link": if linked { p.link } else { String::new() },
            "clipboardToPhone": self.running && self.state.clipboard_to_phone,
        });
        if v != self.last {
            self.last = v.clone();
            h.set_state("phone.mira", v);
        }
    }
}

impl Service for Mira {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("apps");
        self.mirror.on = Self::wanted(h);
        let ids = Arc::new(Mutex::new(Ids::load()));
        if let Ok(i) = ids.lock() {
            self.mirror.adopt(i.by_phone.keys().cloned());
        }
        let (tx, rx) = mpsc::channel();
        self.out = Some(tx);
        let ids2 = ids.clone();
        let _ = std::thread::Builder::new().name("mira-outbox".into()).spawn(move || outbox(rx, ids2));
        let (send, stop) = (h.sender(NAME), self.stop.clone());
        let _ = std::thread::Builder::new().name("mira-closed".into()).spawn(move || closed_watch(ids, send, stop));
        let (send, stop) = (h.sender(NAME), self.stop.clone());
        let _ = std::thread::Builder::new().name("mira-events".into()).spawn(move || stream(send, stop));
        self.publish(h);
    }

    fn config_changed(&mut self, h: &mut Host) {
        let acts = self.mirror.set_on(Self::wanted(h));
        self.run(h, acts);
    }

    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<Msg>() else { return };
        match *m {
            Msg::Installed(on) => self.installed = on,
            Msg::Running(on) => {
                if on != self.running {
                    eprintln!("tessera-ui: mira: {}", if on { "connected to mirad" } else { "mirad's stream ended" });
                }
                self.running = on;
                if !on {
                    self.state = mira::State::default();
                }
            }
            Msg::Ev(e) => self.event(h, e),
            Msg::Closed(id, reason) => {
                let acts = self.mirror.closed_here(&id, reason);
                self.run(h, acts);
            }
        }
        self.publish(h);
    }

    fn quit(&mut self, _h: &mut Host) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, title: &str, at: i64) -> PhoneNote {
        PhoneNote { id: id.into(), device_name: "Test phone".into(), package: "org.example.chat".into(), app: "Chat".into(), title: title.into(), text: "hi".into(), time: at, clearable: true, call: false }
    }
    fn shows(a: &[Act]) -> Vec<String> {
        a.iter().filter_map(|a| if let Act::Show { note, .. } = a { Some(note.id.clone()) } else { None }).collect()
    }
    const NOW: i64 = 1_765_280_000_000;

    #[test]
    fn one_entry_per_phone_id() {
        let mut m = Mirror { on: true, ..Default::default() };
        assert_eq!(shows(&m.posted(&note("a1", "Alex", NOW), NOW)), vec!["a1"]);
        // the same again (a snapshot after a reconnect): nothing new
        assert!(m.posted(&note("a1", "Alex", NOW), NOW).is_empty());
        assert!(m.snapshot(&[note("a1", "Alex", NOW)], NOW).is_empty());
        // changed: replaced
        assert_eq!(shows(&m.posted(&note("a1", "Alex (2)", NOW), NOW)), vec!["a1"]);
        // removed on the phone: closed here
        assert_eq!(m.removed("a1"), vec![Act::Close("a1".into())]);
        assert!(m.removed("a1").is_empty());
    }

    #[test]
    fn a_snapshot_replaces_everything_and_old_ones_stay_quiet() {
        let mut m = Mirror { on: true, ..Default::default() };
        m.posted(&note("a1", "Alex", NOW), NOW);
        m.posted(&note("b2", "Sam", NOW), NOW);
        let acts = m.snapshot(&[note("b2", "Sam", NOW), note("c3", "Old", NOW - 3_600_000), note("d4", "New", NOW - 10_000)], NOW);
        assert!(acts.contains(&Act::Close("a1".into())));
        // (an hour old: not shown; ten seconds: shown)
        assert_eq!(shows(&acts), vec!["d4"]);
        // the old one's removal closes nothing (it never showed)
        assert!(m.removed("c3").is_empty());
    }

    #[test]
    fn dismissed_here_dismisses_on_the_phone_only_when_clearable() {
        let mut m = Mirror { on: true, ..Default::default() };
        m.posted(&note("a1", "Alex", NOW), NOW);
        assert_eq!(m.closed_here("a1", DISMISSED), vec![Act::Dismiss("a1".into())]);
        // (mirad's "removed, dismissed" that follows closes nothing more)
        assert!(m.removed("a1").is_empty());
        let mut fixed = note("b2", "Ongoing", NOW);
        fixed.clearable = false;
        m.posted(&fixed, NOW);
        assert!(m.closed_here("b2", DISMISSED).is_empty());
        // dismissed here, the same content again isn't shown again; new content is
        assert!(m.snapshot(&[fixed.clone()], NOW).is_empty());
        fixed.title = "Ongoing (2)".into();
        assert_eq!(shows(&m.posted(&fixed, NOW)), vec!["b2"]);
        // closed for another reason (our own close, too many): nothing asked of the phone
        m.posted(&note("c3", "Kim", NOW), NOW);
        assert!(m.closed_here("c3", 3).is_empty());
        assert!(m.closed_here("c3", DISMISSED).is_empty());
    }

    #[test]
    fn a_call_rings_once() {
        let mut m = Mirror { on: true, ..Default::default() };
        let mut c = note("ca11", "Alex", NOW);
        c.call = true;
        c.clearable = false;
        assert_eq!(shows(&m.posted(&c, NOW)), vec!["ca11"]);
        // answered on the phone (the same id, now "Ongoing call"): the ringing stops
        c.text = "Ongoing call".into();
        assert_eq!(m.posted(&c, NOW), vec![Act::Close("ca11".into())]);
        c.text = "Ongoing call 0:05".into();
        assert!(m.posted(&c, NOW).is_empty());
        assert!(m.removed("ca11").is_empty());
    }

    #[test]
    fn off_closes_everything_and_shows_nothing() {
        let mut m = Mirror { on: true, ..Default::default() };
        m.posted(&note("a1", "Alex", NOW), NOW);
        assert_eq!(m.set_on(false), vec![Act::Close("a1".into())]);
        assert!(m.posted(&note("b2", "Sam", NOW), NOW).is_empty());
        assert!(m.set_on(true).is_empty());
        assert_eq!(shows(&m.posted(&note("c3", "Kim", NOW), NOW)), vec!["c3"]);
    }

    #[test]
    fn the_last_runs_ids_are_kept_until_a_snapshot() {
        let mut m = Mirror { on: true, ..Default::default() };
        m.adopt(["a1".to_string(), "b2".to_string()]);
        let acts = m.snapshot(&[note("a1", "Alex", NOW - 3_600_000)], NOW);
        // a1 still on the phone: left as it is; b2 gone: closed
        assert_eq!(acts, vec![Act::Close("b2".into())]);
        assert_eq!(shows(&m.posted(&note("a1", "Alex (2)", NOW), NOW)), vec!["a1"]);
    }

    #[test]
    fn phone_text_is_shown_as_text() {
        assert_eq!(escape("<b>hi</b> & bye"), "&lt;b&gt;hi&lt;/b&gt; &amp; bye");
        assert_eq!(app_label(&note("a1", "Alex", NOW)), "Chat on Test phone");
        let mut n = note("a1", "Alex", NOW);
        n.app = String::new();
        n.device_name = String::new();
        assert_eq!(app_label(&n), "chat");
    }

    #[test]
    fn back_off_doubles_to_half_a_minute() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(4), Duration::from_secs(16));
        assert_eq!(backoff(5), Duration::from_secs(30));
        assert_eq!(backoff(99), Duration::from_secs(30));
    }
}
