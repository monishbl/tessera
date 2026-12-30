//! The system tray: apps' StatusNotifierItems on the session bus
//! (services::tray::Tray), as Quickshell's SystemTray gives the QML bar.
//!
//! The watcher (org.kde.StatusNotifierWatcher) is whoever owns that name:
//! the QML shell's Quickshell when it runs, otherwise this process serves
//! one itself. Either way this is a host: it registers with the watcher,
//! reads RegisteredStatusNotifierItems, follows its Registered/Unregistered
//! signals and every item's New* signals, and sends a fresh list after
//! each burst. Icons: IconName looked up in the icon theme (and the item's
//! IconThemePath), else IconPixmap (ARGB32, network order) as RGBA.
//! Menus are com.canonical.dbusmenu: `menu(key)` reads one (on a thread,
//! the answer comes back as a TrayMenu message, `failed` when the app didn't
//! give one), `menu_event` clicks an entry. While one is open, `follow` has
//! its app's LayoutUpdated / ItemsPropertiesUpdated read the level shown
//! again (a network list refreshing, "Connecting…"; #366).

use super::mpris::{timed_out, ASK_AGAIN};
use crate::Msg;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use zbus::blocking::{proxy::Builder, Connection, MessageIterator, Proxy};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedValue, Value};
use zbus::MatchRule;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";

#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    None,
    File(PathBuf),
    /// width, height, RGBA (premultiplied as given: SNI pixmaps aren't)
    Pixels(u32, u32, Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrayItem {
    /// "service/path": what the watcher lists it as, and how it's acted on
    pub key: String,
    pub id: String,
    pub title: String,
    pub tooltip: String,
    /// Active | Passive | NeedsAttention
    pub status: String,
    pub icon: Icon,
    /// its dbusmenu's object path ("" none)
    pub menu: String,
    /// only a menu: a click opens it rather than Activate
    pub item_is_menu: bool,
}

impl TrayItem {
    /// What its tooltip says (MenuBar.qml: tooltipTitle || title || id)
    pub fn label(&self) -> &str {
        [self.tooltip.as_str(), self.title.as_str(), self.id.as_str()].into_iter().find(|s| !s.is_empty()).unwrap_or("")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tray {
    pub items: Vec<TrayItem>,
}

/// An entry of a tray menu (dbusmenu's layout, children nested)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuNode {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    /// None: not checkable; Some(on)
    pub checked: Option<bool>,
    pub children: Vec<MenuNode>,
}

/// The answer to `menu(key)`: the root's entries (sent to the part that asked)
pub struct TrayMenu {
    pub key: String,
    pub root: MenuNode,
    /// the app didn't answer (or not with a menu): `root` is empty
    pub failed: bool,
    /// read again because the app changed it while open (not a new level)
    pub live: bool,
}

/// "service/path" or a bare service ("org.kde.StatusNotifierItem-12-1",
/// path /StatusNotifierItem); `sender` stands in when it's only a path
pub fn parse_address(addr: &str, sender: &str) -> (String, String) {
    if addr.starts_with('/') {
        return (sender.to_string(), addr.to_string());
    }
    match addr.find('/') {
        Some(i) => (addr[..i].to_string(), addr[i..].to_string()),
        None => (addr.to_string(), "/StatusNotifierItem".to_string()),
    }
}

/// The largest pixmap a tray item may send (nothing draws one bigger)
pub const MAX_PIXMAP: i32 = 512;

/// The pixmap closest above `want` px (else the largest), ARGB32 in network
/// order turned into RGBA
pub fn best_pixmap(list: &[(i32, i32, Vec<u8>)], want: i32) -> Option<(u32, u32, Vec<u8>)> {
    // (sizes checked in usize, and at most MAX_PIXMAP a side: 65536 × 65536
    // wrapped the i32 product to 0 and passed, and the menu bar then asked
    // for 16 GiB; audit #106)
    let len = |w: i32, h: i32| (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4));
    let ok: Vec<&(i32, i32, Vec<u8>)> = list
        .iter()
        .filter(|(w, h, d)| *w > 0 && *h > 0 && *w <= MAX_PIXMAP && *h <= MAX_PIXMAP && len(*w, *h).is_some_and(|n| d.len() >= n))
        .collect();
    let pick = ok.iter().filter(|(w, _, _)| *w >= want).min_by_key(|(w, _, _)| *w).or_else(|| ok.iter().max_by_key(|(w, _, _)| *w))?;
    let (w, h, d) = (pick.0 as u32, pick.1 as u32, &pick.2);
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for px in d.chunks_exact(4).take(w as usize * h as usize) {
        rgba.extend_from_slice(&[px[1], px[2], px[3], px[0]]);
    }
    Some((w, h, rgba))
}

/// A label without its mnemonic marks ("_File" → "File", "__" → "_")
pub fn strip_mnemonic(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '_' {
            if it.peek() == Some(&'_') {
                out.push('_');
                it.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn unwrap<'a, 'b>(v: &'a Value<'b>) -> &'a Value<'b> {
    match v {
        Value::Value(b) => unwrap(b),
        v => v,
    }
}

/// One node of dbusmenu's layout, (ia{sv}av)
pub fn parse_node(v: &Value) -> Option<MenuNode> {
    let Value::Structure(s) = unwrap(v) else { return None };
    let f = s.fields();
    let id = match f.first().map(unwrap) {
        Some(Value::I32(i)) => *i,
        _ => return None,
    };
    let props: HashMap<String, &Value> = match f.get(1).map(unwrap) {
        Some(Value::Dict(d)) => d
            .iter()
            .filter_map(|(k, v)| match unwrap(k) {
                Value::Str(k) => Some((k.to_string(), unwrap(v))),
                _ => None,
            })
            .collect(),
        _ => HashMap::new(),
    };
    let kids: Vec<&Value> = match f.get(2).map(unwrap) {
        Some(Value::Array(a)) => a.iter().collect(),
        _ => Vec::new(),
    };
    Some(node_of(id, &props, &kids))
}

/// A node from its parts: id, properties (a{sv}) and children (av, each a (ia{sv}av))
fn node_of(id: i32, props: &HashMap<String, &Value>, kids: &[&Value]) -> MenuNode {
    let mut n = MenuNode { id, enabled: true, visible: true, ..Default::default() };
    let s = |k: &str| match props.get(k).copied().map(unwrap) {
        Some(Value::Str(s)) => s.to_string(),
        _ => String::new(),
    };
    let b = |k: &str, d: bool| match props.get(k).copied().map(unwrap) {
        Some(&Value::Bool(b)) => b,
        _ => d,
    };
    n.label = strip_mnemonic(&s("label"));
    n.enabled = b("enabled", true);
    n.visible = b("visible", true);
    n.separator = s("type") == "separator";
    if !s("toggle-type").is_empty() {
        n.checked = Some(matches!(props.get("toggle-state").copied().map(unwrap), Some(Value::I32(1))));
    }
    n.children = kids.iter().filter_map(|k| parse_node(k)).collect();
    n
}

/// GetLayout's reply, (u(ia{sv}av)), read as its own types: the layout is a
/// struct on the wire, not a variant, so it can't be read as one Value
/// (21 Nov: `(u32, OwnedValue)` failed with "Signature mismatch: got
/// (u(ia{sv}av)), expected (uv)" for every app, and every tray menu was empty)
pub fn layout_of(m: &zbus::Message) -> Option<MenuNode> {
    type Layout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));
    let (_rev, (id, props, kids)) = m.body().deserialize::<Layout>().ok()?;
    let props: HashMap<String, &Value> = props.iter().map(|(k, v)| (k.clone(), unwrap(v))).collect();
    let kids: Vec<&Value> = kids.iter().map(|v| unwrap(v)).collect();
    Some(node_of(id, &props, &kids))
}

// ── The watcher (when nobody else serves one) ───────────────────────────────

#[derive(Default, Clone)]
struct WatcherState {
    items: Arc<Mutex<Vec<String>>>,
}

struct Watcher(WatcherState);

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: &str,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
    ) {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        let (svc, path) = parse_address(service, &sender);
        let key = format!("{svc}{path}");
        let added = {
            let mut items = self.0.items.lock().unwrap();
            if items.contains(&key) {
                false
            } else {
                items.push(key.clone());
                true
            }
        };
        if added {
            let _ = Self::status_notifier_item_registered(&emitter, &key).await;
        }
    }
    async fn register_status_notifier_host(&self, _service: &str, #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>) {
        let _ = Self::status_notifier_host_registered(&emitter).await;
    }
    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.0.items.lock().unwrap().clone()
    }
    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
    #[zbus(signal)]
    async fn status_notifier_item_registered(emitter: &zbus::object_server::SignalEmitter<'_>, service: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn status_notifier_item_unregistered(emitter: &zbus::object_server::SignalEmitter<'_>, service: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Serve the watcher if the name is free; its items drop as their owners leave
fn serve_watcher(conn: &Connection) -> zbus::Result<bool> {
    let state = WatcherState::default();
    conn.object_server().at(WATCHER_PATH, Watcher(state.clone()))?;
    let flags = zbus::fdo::RequestNameFlags::DoNotQueue.into();
    match conn.request_name_with_flags(WATCHER, flags) {
        Ok(zbus::fdo::RequestNameReply::PrimaryOwner) | Ok(zbus::fdo::RequestNameReply::AlreadyOwner) => {}
        _ => {
            let _ = conn.object_server().remove::<Watcher, _>(WATCHER_PATH);
            return Ok(false);
        }
    }
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.freedesktop.DBus")?.interface("org.freedesktop.DBus")?.member("NameOwnerChanged")?.build();
    let mut it = MessageIterator::for_match_rule(rule, conn, Some(64))?;
    let conn2 = conn.clone();
    std::thread::spawn(move || {
        while let Some(Ok(m)) = it.next() {
            let Ok((name, _old, new)) = m.body().deserialize::<(String, String, String)>() else { continue };
            if !new.is_empty() {
                continue;
            }
            let gone: Vec<String> = {
                let mut items = state.items.lock().unwrap();
                let gone = items.iter().filter(|k| k.starts_with(&format!("{name}/"))).cloned().collect();
                items.retain(|k| !k.starts_with(&format!("{name}/")));
                gone
            };
            for k in gone {
                let _ = conn2.emit_signal(None::<&str>, WATCHER_PATH, WATCHER, "StatusNotifierItemUnregistered", &(k.as_str(),));
            }
        }
    });
    Ok(true)
}

// ── The host ────────────────────────────────────────────────────────────────

fn conn() -> Option<Connection> {
    // (kept once made; a failure isn't: the bus not up yet at login is
    // tried again, not given up on for the session)
    static C: Mutex<Option<Connection>> = Mutex::new(None);
    let mut c = C.lock().unwrap_or_else(|e| e.into_inner());
    if c.is_none() {
        // (every call to an app answers within 2 s, or is given up: one frozen
        // tray app stopped the whole tray; audit #194)
        *c = zbus::blocking::connection::Builder::session().map(|b| b.method_timeout(std::time::Duration::from_secs(2))).and_then(|b| b.build()).ok();
    }
    c.clone()
}

fn proxy<'a>(c: &Connection, dest: &'a str, path: &'a str, iface: &'a str) -> zbus::Result<Proxy<'a>> {
    Builder::new(c).destination(dest)?.path(path)?.interface(iface)?.cache_properties(CacheProperties::No).build()
}

/// Icon lookups as the tray last made them, by (icon name, the item's
/// IconThemePath), for the icon theme they were made in: an item that
/// signals (a tooltip, a status) looks its icon up again only when its
/// name or folder changed (audit #52). Emptied when the theme changes
#[derive(Default)]
struct IconMemo {
    stamp: String,
    found: HashMap<(String, String), Option<PathBuf>>,
}

impl IconMemo {
    /// Once per burst: a new icon theme (or a rebuilt index) forgets all
    fn check(&mut self, stamp: String) {
        if stamp != self.stamp {
            if !self.stamp.is_empty() || !self.found.is_empty() {
                crate::icon_theme::forget();
            }
            self.found.clear();
            self.stamp = stamp;
        }
    }

    fn find(&mut self, name: &str, theme: &str, look: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
        let key = (name.to_string(), theme.to_string());
        if let Some(hit) = self.found.get(&key) {
            return hit.clone();
        }
        let found = look();
        // (a miss before the shell's index is built isn't kept, as icon_theme's)
        if found.is_some() || crate::services::icons::shared().is_some() {
            self.found.insert(key, found.clone());
        }
        found
    }
}

/// An item as its app gives it; an error only when the app is frozen: given
/// up at its first call (each of the nine waited its 2 s, so one frozen app
/// held every icon back 18 s at login; 24 Dec)
fn read_item(c: &Connection, key: &str, memo: &mut IconMemo) -> zbus::Result<Option<TrayItem>> {
    let (svc, path) = parse_address(key, "");
    let Ok(p) = proxy(c, &svc, &path, ITEM) else { return Ok(None) };
    let s = |k: &str| p.get_property::<String>(k).unwrap_or_default();
    let id = match p.get_property::<String>("Id") {
        Err(e) if timed_out(&e) => return Err(e),
        id => id.unwrap_or_default(),
    };
    let status = s("Status");
    let attention = status == "NeedsAttention";
    let name = if attention && !s("AttentionIconName").is_empty() { s("AttentionIconName") } else { s("IconName") };
    let theme = s("IconThemePath");
    let extra = (!theme.is_empty()).then(|| PathBuf::from(&theme));
    let mut icon = memo.find(&name, &theme, || crate::icon_theme::find(&name, extra.as_deref())).map(Icon::File).unwrap_or(Icon::None);
    if icon == Icon::None {
        let pix: Vec<(i32, i32, Vec<u8>)> = p.get_property(if attention { "AttentionIconPixmap" } else { "IconPixmap" }).or_else(|_| p.get_property("IconPixmap")).unwrap_or_default();
        if let Some((w, h, rgba)) = best_pixmap(&pix, 32) {
            icon = Icon::Pixels(w, h, rgba);
        }
    }
    if icon == Icon::None {
        icon = memo.find("application-x-executable", "", || crate::icon_theme::find("application-x-executable", None)).map(Icon::File).unwrap_or(Icon::None);
    }
    // ToolTip: (icon name, icon pixmaps, title, text)
    let tooltip = p
        .get_property::<OwnedValue>("ToolTip")
        .ok()
        .and_then(|v| match unwrap(&v) {
            Value::Structure(st) => st.fields().get(2).map(|t| match unwrap(t) {
                Value::Str(s) => s.to_string(),
                _ => String::new(),
            }),
            _ => None,
        })
        .unwrap_or_default();
    let menu = p.get_property::<zbus::zvariant::OwnedObjectPath>("Menu").map(|o| o.to_string()).unwrap_or_default();
    Ok(Some(TrayItem {
        key: key.to_string(),
        id,
        title: s("Title"),
        tooltip,
        status,
        icon,
        menu: if menu == "/" { String::new() } else { menu },
        item_is_menu: p.get_property("ItemIsMenu").unwrap_or(false),
    }))
}

/// What a signal asks to read again
#[derive(Clone, Copy, PartialEq)]
enum Why {
    /// the watcher's list changed: the list, and items not read yet
    Keys,
    /// one item changed (its New* signals): that sender's items
    Item,
    /// the watcher came or went: everything
    All,
}

/// What a burst of signals asks for: everything, or the items of these senders
#[derive(Default)]
struct Stale {
    all: bool,
    from: std::collections::HashSet<String>,
}

impl Stale {
    fn note(&mut self, d: (Why, Option<String>)) {
        match d {
            (Why::All, _) | (Why::Item, None) => self.all = true,
            (Why::Item, Some(s)) => {
                self.from.insert(s);
            }
            (Why::Keys, _) => {}
        }
    }
}

/// The items to read again: new ones, all of them when asked, else those
/// whose owner sent a signal. A signal from a sender no item is known by
/// reads them all (as every signal did: about ten calls and an icon lookup
/// per item, for every item, each time any one app changed its tooltip,
/// audit #52)
fn to_read<'k>(keys: &'k [String], items: &HashMap<String, Option<TrayItem>>, owners: &HashMap<String, String>, stale: &Stale) -> Vec<&'k String> {
    let unknown = stale.from.iter().any(|s| !owners.values().any(|o| o == s));
    keys.iter().filter(|k| stale.all || unknown || !items.contains_key(*k) || owners.get(*k).is_some_and(|o| stale.from.contains(o))).collect()
}

/// The unique name an item's service has now (signals carry that, not
/// the well-known name an item may be registered under)
fn owner_of(c: &Connection, key: &str) -> String {
    let (svc, _) = parse_address(key, "");
    if svc.starts_with(':') {
        return svc;
    }
    c.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "GetNameOwner", &(svc.as_str(),))
        .ok()
        .and_then(|m| m.body().deserialize::<String>().ok())
        .unwrap_or(svc)
}

fn watch_rule(c: &Connection, rule: MatchRule<'static>, why: Why, dirty: mpsc::Sender<(Why, Option<String>)>) -> zbus::Result<()> {
    let mut it = MessageIterator::for_match_rule(rule, c, Some(64))?;
    std::thread::spawn(move || {
        while let Some(m) = it.next() {
            // (the header, which borrows `m`, in a local of its own)
            let sender = if why == Why::Item {
                m.ok().and_then(|m| {
                    let h = m.header();
                    h.sender().map(|s| s.to_string())
                })
            } else {
                None
            };
            if dirty.send((why, sender)).is_err() {
                return;
            }
        }
    });
    Ok(())
}

pub fn spawn(tx: Sender<Msg>) {
    std::thread::spawn(move || loop {
        let run = || -> zbus::Result<()> {
            // (not Failure, which says the UI is gone: this run is tried again)
            let c = conn().ok_or(zbus::Error::Address("no session bus".into()))?;
            let ours = serve_watcher(&c).unwrap_or(false);
            let host = format!("org.kde.StatusNotifierHost-{}-tessera", std::process::id());
            let _ = c.request_name(host.as_str());
            let w = proxy(&c, WATCHER, WATCHER_PATH, WATCHER)?;
            let _: zbus::Result<()> = w.call("RegisterStatusNotifierHost", &(host.as_str(),));
            let (dirty, wake) = mpsc::channel::<(Why, Option<String>)>();
            let sig = |member: &'static str| MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(WATCHER).and_then(|b| b.member(member)).map(|b| b.build());
            watch_rule(&c, sig("StatusNotifierItemRegistered")?, Why::Keys, dirty.clone())?;
            watch_rule(&c, sig("StatusNotifierItemUnregistered")?, Why::Keys, dirty.clone())?;
            watch_rule(&c, MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(ITEM)?.build(), Why::Item, dirty.clone())?;
            // (the QML shell's watcher can go and come back: then serve or re-register)
            watch_rule(&c, MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.freedesktop.DBus")?.member("NameOwnerChanged")?.arg(0, WATCHER)?.build(), Why::All, dirty)?;
            let mut last: Option<Tray> = None;
            let mut owner_was = ours;
            // (each item as last read, and its owner's unique name)
            let mut items: HashMap<String, Option<TrayItem>> = HashMap::new();
            let mut owners: HashMap<String, String> = HashMap::new();
            let mut stale = Stale { all: true, ..Default::default() };
            let mut memo = IconMemo::default();
            // (the items whose app didn't answer, asked again in a while)
            let mut late: std::collections::HashSet<String> = Default::default();
            let mut late_at = std::time::Instant::now();
            loop {
                let w = proxy(&c, WATCHER, WATCHER_PATH, WATCHER)?;
                let keys: Vec<String> = w.get_property("RegisteredStatusNotifierItems").unwrap_or_default();
                if keys.is_empty() && !owner_was {
                    // the watcher left (or isn't there): serve it now
                    owner_was = serve_watcher(&c).unwrap_or(false);
                    let _: zbus::Result<()> = w.call("RegisterStatusNotifierHost", &(host.as_str(),));
                }
                items.retain(|k, _| keys.contains(k));
                owners.retain(|k, _| keys.contains(k));
                late.retain(|k| keys.contains(k));
                let mut again: Vec<String> = to_read(&keys, &items, &owners, &stale).into_iter().cloned().collect();
                if late_at.elapsed() >= ASK_AGAIN {
                    again.extend(late.iter().filter(|k| !again.contains(k)).cloned().collect::<Vec<_>>());
                }
                if !again.is_empty() {
                    memo.check(crate::icon_theme::theme_stamp());
                }
                for k in again {
                    owners.insert(k.clone(), owner_of(&c, &k));
                    match read_item(&c, &k, &mut memo) {
                        Ok(i) => {
                            late.remove(&k);
                            items.insert(k, i);
                        }
                        // (frozen: as last read, or not shown yet)
                        Err(_) => {
                            items.entry(k.clone()).or_insert(None);
                            late.insert(k);
                            late_at = std::time::Instant::now();
                        }
                    }
                }
                let tray = Tray { items: keys.iter().filter_map(|k| items.get(k).cloned().flatten()).collect() };
                if last.as_ref() != Some(&tray) {
                    tx.send(Msg::Data(Box::new(tray.clone()))).map_err(|_| zbus::Error::Failure("ui gone".into()))?;
                    last = Some(tray);
                }
                stale = Stale::default();
                let woke = if late.is_empty() {
                    wake.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                } else {
                    wake.recv_timeout(ASK_AGAIN.saturating_sub(late_at.elapsed()))
                };
                match woke {
                    Ok(d) => stale.note(d),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                }
                while let Ok(d) = wake.recv_timeout(Duration::from_millis(60)) {
                    stale.note(d);
                }
            }
        };
        if let Err(zbus::Error::Failure(_)) = run() {
            return;
        }
        std::thread::sleep(Duration::from_secs(3));
    });
}

/// Left click: Activate (an item that's only a menu answers with its menu instead)
pub fn activate(key: &str, x: i32, y: i32) {
    call_at(key, "Activate", x, y);
}

/// An item with no dbusmenu of its own draws its menu itself, here
pub fn context_menu(key: &str, x: i32, y: i32) {
    call_at(key, "ContextMenu", x, y);
}

/// The item's (x, y) method: Activate, ContextMenu or SecondaryActivate
fn call_at(key: &str, method: &'static str, x: i32, y: i32) {
    let key = key.to_string();
    std::thread::spawn(move || {
        let Some(c) = conn() else { return };
        let (svc, path) = parse_address(&key, "");
        if let Ok(p) = proxy(&c, &svc, &path, ITEM) {
            let _: zbus::Result<()> = p.call(method, &(x, y));
        };
    });
}

/// One level of a menu (0 the root), AboutToShow first when `show`
fn read_level(c: &Connection, key: &str, menu_path: &str, id: i32, show: bool) -> Option<MenuNode> {
    let (svc, _) = parse_address(key, "");
    let p = proxy(c, &svc, menu_path, MENU).ok()?;
    if show {
        let _: zbus::Result<bool> = p.call("AboutToShow", &(id,));
    }
    let m = p.call_method("GetLayout", &(id, -1i32, Vec::<String>::new())).ok()?;
    layout_of(&m)
}

/// The answer for a level read (or not)
fn answer(key: String, root: Option<MenuNode>, live: bool) -> TrayMenu {
    TrayMenu { key, failed: root.is_none(), root: root.unwrap_or_default(), live }
}

/// Read an item's menu; the answer comes back to `reply` (Msg::Part) as a TrayMenu
/// (`failed` when the app didn't give one: no empty panel left waiting)
pub fn menu(key: &str, menu_path: &str, reply: impl Fn(Box<dyn std::any::Any + Send>) + Send + 'static) {
    submenu(key, menu_path, 0, reply)
}

/// A submenu is about to show (some apps fill it only then); its fresh layout comes back like `menu`'s
pub fn submenu(key: &str, menu_path: &str, id: i32, reply: impl Fn(Box<dyn std::any::Any + Send>) + Send + 'static) {
    let (key, menu_path) = (key.to_string(), menu_path.to_string());
    std::thread::spawn(move || {
        let root = conn().and_then(|c| read_level(&c, &key, &menu_path, id, true));
        reply(Box::new(answer(key, root, false)));
    });
}

// ── The open menu, followed (#366) ───────────────────────────────────────────

type Reply = Box<dyn Fn(Box<dyn std::any::Any + Send>) + Send>;

/// The tray menu that's open: its item, menu path, the level shown, its
/// app's unique name once looked up, and where its fresh layout goes
struct Open {
    key: String,
    path: String,
    level: i32,
    owner: Option<String>,
    reply: Reply,
}

fn open_menu() -> &'static Mutex<Option<Open>> {
    static O: Mutex<Option<Open>> = Mutex::new(None);
    &O
}

/// Whether a dbusmenu signal from `sender` on `path` is the open menu's
/// app's (its unique name: signals carry that, not the item's well-known one)
fn is_open_menus(sender: &str, path: &str, open_path: &str, owner: &str) -> bool {
    path == open_path && sender == owner
}

/// Follow this item's open menu: each change its app signals reads the
/// level shown (`level`, 0 the root) again, back to `reply` as a live
/// TrayMenu. Until `unfollow` (or another menu is followed)
pub fn follow(key: &str, menu_path: &str, level: i32, reply: impl Fn(Box<dyn std::any::Any + Send>) + Send + 'static) {
    start_follower();
    let mut o = open_menu().lock().unwrap_or_else(|e| e.into_inner());
    // (the same menu at another level keeps its looked-up owner)
    let owner = o.as_ref().filter(|x| x.key == key && x.path == menu_path).and_then(|x| x.owner.clone());
    *o = Some(Open { key: key.to_string(), path: menu_path.to_string(), level, owner, reply: Box::new(reply) });
}

/// The open menu closed
pub fn unfollow() {
    *open_menu().lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// One thread for the whole session: every dbusmenu change on the bus, the
/// open menu's app's read again (a burst within 80 ms once)
fn start_follower() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| loop {
            let run = || -> zbus::Result<()> {
                let c = conn().ok_or(zbus::Error::Address("no session bus".into()))?;
                let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(MENU)?.build();
                let mut it = MessageIterator::for_match_rule(rule, &c, Some(64))?;
                let (tx, rx) = mpsc::channel::<(String, String)>();
                std::thread::spawn(move || {
                    while let Some(m) = it.next() {
                        let Ok(m) = m else { continue };
                        let h = m.header();
                        let member = h.member().map(|x| x.to_string()).unwrap_or_default();
                        if member != "LayoutUpdated" && member != "ItemsPropertiesUpdated" {
                            continue;
                        }
                        let (Some(s), Some(p)) = (h.sender().map(|x| x.to_string()), h.path().map(|x| x.to_string())) else { continue };
                        if tx.send((s, p)).is_err() {
                            return;
                        }
                    }
                });
                loop {
                    let Ok(first) = rx.recv() else { return Ok(()) };
                    let mut hits = vec![first];
                    while let Ok(x) = rx.recv_timeout(Duration::from_millis(80)) {
                        hits.push(x);
                    }
                    let Some((key, path, level, owner)) = open_menu().lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|o| (o.key.clone(), o.path.clone(), o.level, o.owner.clone())) else { continue };
                    if !hits.iter().any(|(_, p)| *p == path) {
                        continue;
                    }
                    let owner = match owner {
                        Some(o) => o,
                        None => {
                            let o = owner_of(&c, &key);
                            if let Some(x) = open_menu().lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|x| x.key == key) {
                                x.owner = Some(o.clone());
                            }
                            o
                        }
                    };
                    if !hits.iter().any(|(s, p)| is_open_menus(s, p, &path, &owner)) {
                        continue;
                    }
                    let Some(root) = read_level(&c, &key, &path, level, false) else { continue };
                    // (still that menu, at that level: else it's an old answer)
                    let o = open_menu().lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(x) = o.as_ref().filter(|x| x.key == key && x.path == path && x.level == level) {
                        (x.reply)(Box::new(answer(key, Some(root), true)));
                    }
                }
            };
            let _ = run();
            std::thread::sleep(Duration::from_secs(3));
        });
    });
}

/// A menu entry was clicked. `ends`: it's the app's own Quit (its name):
/// an app that doesn't is ended as the dock's Quit ends one (services::quit)
pub fn menu_event(key: &str, menu_path: &str, id: i32, ends: Option<String>) {
    let (key, menu_path) = (key.to_string(), menu_path.to_string());
    std::thread::spawn(move || {
        let Some(c) = conn() else { return };
        let (svc, _) = parse_address(&key, "");
        // (whose it is, asked before it goes)
        let pid = ends.as_ref().and_then(|_| pid_of(&c, &svc));
        if let Ok(p) = proxy(&c, &svc, &menu_path, MENU) {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
            let _: zbus::Result<()> = p.call("Event", &(id, "clicked", Value::from(0i32), t));
        };
        if let (Some(name), Some(pid)) = (ends, pid) {
            super::quit::told(&name, &super::quit::behind(pid));
        }
    });
}

/// The process that owns a bus name
fn pid_of(c: &Connection, svc: &str) -> Option<i64> {
    let m = c.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "GetConnectionUnixProcessID", &(svc,)).ok()?;
    m.body().deserialize::<u32>().ok().map(i64::from).filter(|p| *p > 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::{Dict, Signature, StructureBuilder};

    #[test]
    fn only_the_item_that_signalled_is_read_again() {
        let keys: Vec<String> = vec!["org.kde.StatusNotifierItem-12-1".into(), ":1.45/org/ayatana/NotificationItem/nm".into(), ":1.50/StatusNotifierItem".into()];
        let item = |id: &str| Some(TrayItem { key: id.into(), id: id.into(), title: String::new(), tooltip: String::new(), status: String::new(), icon: Icon::None, menu: String::new(), item_is_menu: false });
        let mut items = HashMap::new();
        items.insert(keys[0].clone(), item("a"));
        items.insert(keys[1].clone(), item("b"));
        let mut owners = HashMap::new();
        owners.insert(keys[0].clone(), ":1.12".to_string());
        owners.insert(keys[1].clone(), ":1.45".to_string());
        let mut s = Stale::default();
        // (nothing said: only the one never read)
        assert_eq!(to_read(&keys, &items, &owners, &s), vec![&keys[2]]);
        // (the first app's tooltip changed: it, and the new one)
        s.note((Why::Item, Some(":1.12".into())));
        assert_eq!(to_read(&keys, &items, &owners, &s), vec![&keys[0], &keys[2]]);
        // (the watcher's list: no more than before)
        s.note((Why::Keys, None));
        assert_eq!(to_read(&keys, &items, &owners, &s).len(), 2);
        // (a sender no item is known by, or the watcher again: all)
        let mut u = Stale::default();
        u.note((Why::Item, Some(":1.99".into())));
        assert_eq!(to_read(&keys, &items, &owners, &u).len(), 3);
        let mut a = Stale::default();
        a.note((Why::All, None));
        assert_eq!(to_read(&keys, &items, &owners, &a).len(), 3);
    }

    #[test]
    fn icon_lookups_are_kept_until_the_theme_changes() {
        let mut m = IconMemo::default();
        m.check("A".into());
        let looked = std::cell::Cell::new(0);
        let look = |m: &mut IconMemo, name: &str, dir: &str| {
            m.find(name, dir, || {
                looked.set(looked.get() + 1);
                Some(PathBuf::from(format!("/i/{name}.svg")))
            })
        };
        assert_eq!(look(&mut m, "app", ""), Some(PathBuf::from("/i/app.svg")));
        look(&mut m, "app", "");
        assert_eq!(looked.get(), 1);
        // (another folder is another lookup)
        look(&mut m, "app", "/opt/app/icons");
        assert_eq!(looked.get(), 2);
        // (the same theme again keeps them; a new one forgets them)
        m.check("A".into());
        look(&mut m, "app", "");
        assert_eq!(looked.get(), 2);
        m.check("B".into());
        look(&mut m, "app", "");
        assert_eq!(looked.get(), 3);
    }

    #[test]
    fn addresses_in_both_forms() {
        assert_eq!(parse_address("org.kde.StatusNotifierItem-12-1", ":1.5"), ("org.kde.StatusNotifierItem-12-1".into(), "/StatusNotifierItem".into()));
        assert_eq!(parse_address(":1.45/org/ayatana/NotificationItem/nm", ""), (":1.45".into(), "/org/ayatana/NotificationItem/nm".into()));
        // (only a path: the one who registered it)
        assert_eq!(parse_address("/StatusNotifierItem", ":1.9"), (":1.9".into(), "/StatusNotifierItem".into()));
    }

    #[test]
    fn a_huge_pixmap_is_refused() {
        // (audit #106: 65536 × 65536 passed through overflow)
        assert!(best_pixmap(&[(65536, 65536, vec![])], 22).is_none());
        assert!(best_pixmap(&[(i32::MAX, i32::MAX, vec![0; 16])], 22).is_none());
        assert!(best_pixmap(&[(1024, 1024, vec![0; 1024 * 1024 * 4])], 22).is_none());
        assert!(best_pixmap(&[(2, 2, vec![0; 16])], 22).is_some());
    }

    #[test]
    fn pixmaps_become_rgba_at_the_nearest_size() {
        let px = |w: i32, argb: [u8; 4]| (w, w, argb.repeat((w * w) as usize));
        let list = vec![px(16, [255, 1, 2, 3]), px(48, [128, 10, 20, 30]), px(22, [255, 9, 9, 9])];
        let (w, h, d) = best_pixmap(&list, 20).unwrap();
        assert_eq!((w, h), (22, 22));
        assert_eq!(&d[..4], &[9, 9, 9, 255]);
        let (w, _, d) = best_pixmap(&list, 64).unwrap(); // none that big: the largest
        assert_eq!(w, 48);
        assert_eq!(&d[..4], &[10, 20, 30, 128]);
        // a truncated one is skipped
        assert_eq!(best_pixmap(&[(8, 8, vec![0; 10])], 8), None);
    }

    #[test]
    fn only_the_open_menus_app_is_followed() {
        assert!(is_open_menus(":1.42", "/MenuBar", "/MenuBar", ":1.42"));
        assert!(!is_open_menus(":1.43", "/MenuBar", "/MenuBar", ":1.42"));
        assert!(!is_open_menus(":1.42", "/Other", "/MenuBar", ":1.42"));
        let a = answer("k".into(), None, false);
        assert!(a.failed && a.root.children.is_empty() && !a.live);
        let b = answer("k".into(), Some(MenuNode { id: 3, ..Default::default() }), true);
        assert!(!b.failed && b.live && b.root.id == 3);
    }

    #[test]
    fn mnemonics_go() {
        assert_eq!(strip_mnemonic("_Quit"), "Quit");
        assert_eq!(strip_mnemonic("Save__As"), "Save_As");
        assert_eq!(strip_mnemonic("Plain"), "Plain");
    }

    fn node(id: i32, props: &[(&str, Value<'static>)], children: Vec<Value<'static>>) -> Value<'static> {
        let mut d = Dict::new(&Signature::Str, &Signature::Variant);
        for (k, v) in props {
            d.append(Value::from(k.to_string()), Value::Value(Box::new(v.clone()))).unwrap();
        }
        let kids: Vec<Value<'static>> = children.into_iter().map(|c| Value::Value(Box::new(c))).collect();
        let arr = zbus::zvariant::Array::from(kids);
        Value::Structure(StructureBuilder::new().add_field(id).append_field(Value::Dict(d)).append_field(Value::Array(arr)).build().unwrap())
    }

    #[test]
    fn a_layout_as_apps_send_it() {
        // (GetLayout's reply on the wire, (u(ia{sv}av)), as Electron apps
        // send it: no "visible"/"enabled" on most entries)
        let kids: Vec<Value<'static>> = vec![
            node(53, &[("label", Value::from("Show App"))], vec![]),
            node(55, &[("type", Value::from("separator")), ("enabled", Value::from(false))], vec![]),
            node(57, &[("label", Value::from("Usage: 30%")), ("enabled", Value::from(false))], vec![]),
            node(59, &[("label", Value::from("Quit"))], vec![]),
        ];
        let mut props: HashMap<String, Value<'static>> = HashMap::new();
        props.insert("children-display".into(), Value::from("submenu"));
        let m = zbus::Message::method_call("/com/canonical/dbusmenu", "GetLayout").unwrap().build(&(8u32, (0i32, props, kids))).unwrap();
        // (the very signature a real reply has, as the 21 Nov probe of the Claude app read it)
        assert_eq!(m.body().signature().to_string(), "(u(ia{sv}av))");
        let r = layout_of(&m).expect("the layout reads");
        assert_eq!(r.children.len(), 4);
        assert_eq!(r.children[0].label, "Show App");
        assert!(r.children[0].enabled && r.children[0].visible);
        assert!(r.children[1].separator);
        assert!(!r.children[2].enabled);
        assert_eq!(r.children[3].id, 59);
    }

    #[test]
    fn a_dbusmenu_layout() {
        let sub = node(5, &[("label", Value::from("_Recent"))], vec![node(6, &[("label", Value::from("a.txt"))], vec![])]);
        let root = node(
            0,
            &[],
            vec![
                node(1, &[("label", Value::from("_Show")), ("enabled", Value::from(false))], vec![]),
                node(2, &[("type", Value::from("separator"))], vec![]),
                node(3, &[("label", Value::from("Mute")), ("toggle-type", Value::from("checkmark")), ("toggle-state", Value::from(1i32))], vec![]),
                node(4, &[("label", Value::from("Hidden")), ("visible", Value::from(false))], vec![]),
                sub,
            ],
        );
        let r = parse_node(&root).unwrap();
        assert_eq!(r.children.len(), 5);
        assert_eq!((r.children[0].label.as_str(), r.children[0].enabled), ("Show", false));
        assert!(r.children[1].separator);
        assert_eq!(r.children[2].checked, Some(true));
        assert!(!r.children[3].visible);
        assert_eq!(r.children[4].children[0].label, "a.txt");
        assert_eq!(r.children[0].checked, None);
    }

    #[test]
    fn the_tooltip_falls_back_to_the_title_then_the_id() {
        let mut i = TrayItem { key: "k".into(), id: "nm-applet".into(), title: "".into(), tooltip: "".into(), status: "Active".into(), icon: Icon::None, menu: "".into(), item_is_menu: false };
        assert_eq!(i.label(), "nm-applet");
        i.title = "Network".into();
        assert_eq!(i.label(), "Network");
        i.tooltip = "Wired connected".into();
        assert_eq!(i.label(), "Wired connected");
    }
}
