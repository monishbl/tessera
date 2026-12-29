//! modules/controlcenter/RustBridge.qml (with the module table of
//! ModuleDefs.qml it drives): Control Center drawn in Rust. While it is open
//! this tells the surface what only the shell knows (`RustUi.tell(
//! "controlcenter", …)`: each control's state, the player, you, and the open
//! page's rows as plain blocks) and does what a click there asks
//! (`cc.state`, `cc.act`, `cc.page`, `cc.editing`, `cc.layout`, `cc.media`, `cc.block`,
//! `cc.pick`). The sliders, the microphone, the Sound and Microphone pages
//! and the battery are the surface's own.
//!
//! Where the QML read a service singleton, this reads the bus (the other
//! groups publish their state under the QML service's name; field names
//! are the QML properties') and where it called a function, it asks
//! "<service lowercase>.<function>" with the QML arguments as an array.
//! The complete list is in notes/accounts.md. Wi-Fi and Bluetooth come from
//! the readings the core already has (status::Wifi, bluez) plus bus "network"
//! (NetworkFeed's rows) and bluetoothctl for the device actions.
//!
//! The open page and Edit controls stay in step with Panels: this service
//! owns `ccPage` and `ccEditing` (state "ccPage", "ccEditing").

use super::common::*;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use tessera_core::host::{Host, Service};
use tessera_core::services::{bluez::Bluetooth, mpris::Players, status::Wifi};

enum M {
    Poll,
    /// a Bluetooth action ended: the device, and why it failed
    Done(String, Result<(), String>),
    Art(String, String),
    Position(f64),
}

/// What a menu item or a click does
#[derive(Clone, Debug)]
enum Do {
    Ask(&'static str, Value),
    Cmd(Vec<String>),
    Asking(String),
    Config(&'static str, Value),
    Bt(String, &'static str),
    Settings(&'static str, &'static str),
    /// the Wi-Fi join form (WifiJoinForm) for a network, "" a hidden one
    WifiForm(String),
    /// the share card (WifiShareCard) for a network
    WifiShare(String),
    Nop,
}

/// The join form's choices per field, in the order shown: (value, label).
/// The surface answers with the segment's number (24 Dec: its label was
/// looked for here, so no choice did anything)
fn form_options(field: &str) -> &'static [(&'static str, &'static str)] {
    match field {
        "security" => &[("open", "None"), ("psk", "WPA/WPA2"), ("enterprise", "Enterprise")],
        "eap" => &[("peap", "PEAP"), ("ttls", "TTLS"), ("tls", "TLS"), ("pwd", "PWD")],
        "phase2" => &[("mschapv2", "MSCHAPv2"), ("pap", "PAP"), ("gtc", "GTC")],
        "ca" => &[("system", "System CAs"), ("none", "Don't check"), ("file", "CA file")],
        _ => &[],
    }
}

/// The value a click on `field`'s segment ("seg:<number>") picks
fn form_choice(field: &str, what: &str) -> Option<&'static str> {
    let i: usize = what.strip_prefix("seg:")?.parse().ok()?;
    form_options(field).get(i).map(|o| o.0)
}

/// What the Wi-Fi page shows: its list, the join form, or the share card
#[derive(Clone, Debug, Default, PartialEq)]
enum WifiView {
    #[default]
    List,
    /// (network name, hidden)
    Form(String, bool),
    Share(String),
}

#[derive(Clone, Debug)]
struct Item {
    text: String,
    checked: bool,
    sep: bool,
    danger: bool,
    act: Do,
}

impl Item {
    fn new(text: &str, act: Do) -> Self {
        Self { text: text.into(), checked: false, sep: false, danger: false, act }
    }
    fn sep() -> Self {
        Self { text: String::new(), checked: false, sep: true, danger: false, act: Do::Nop }
    }
    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

fn menu_json(items: &[Item]) -> Value {
    Value::Array(items.iter().map(|i| json!({"text": i.text, "checked": i.checked, "sep": i.sep, "danger": i.danger})).collect())
}

/// One control: ModuleDefs.all[id]
struct Def {
    label: String,
    icon: String,
    on: bool,
    status: String,
    available: bool,
    reason: String,
    needs: &'static str,
    menu: Vec<Item>,
}

/// The one sharing level and its words: host-sharing's state when it's
/// there, else config.json's `sharing.quickShare` (the one key)
fn sharing_level(sh: &Value, cfg: &Value) -> (String, String) {
    let level = match sh["level"].as_str() {
        Some(l @ ("off" | "10min" | "everyone")) => l.to_string(),
        _ => match cfg["sharing"]["quickShare"].as_str().or(cfg["sharing"]["receiving"].as_str()) {
            Some(l @ ("10min" | "everyone")) => l.to_string(),
            _ => "off".to_string(),
        },
    };
    let status = match sh["levelText"].as_str().filter(|t| !t.is_empty() && sh["level"].as_str() == Some(level.as_str())) {
        Some(t) => t.to_string(),
        None => match level.as_str() {
            "off" => "No one".into(),
            "10min" => "10 min left".into(),
            _ => "Everyone".into(),
        },
    };
    (level, status)
}

/// How long after a start (seconds) an answer counts as sure although
/// something hasn't been read
const SURE_AFTER_S: u64 = 20;

fn sure(read: &[bool], seconds: u64) -> bool {
    seconds >= SURE_AFTER_S || read.iter().all(|r| *r)
}

fn def(label: &str, icon: &str, on: bool, status: &str) -> Def {
    Def { label: label.into(), icon: icon.into(), on, status: status.into(), available: true, reason: String::new(), needs: "", menu: vec![] }
}

/// Every module id, in ModuleDefs.all's order
const IDS: &[&str] = &[
    "wifi", "bluetooth", "focus", "nightLight", "darkMode", "sharing", "mirroring", "captions", "keepAwake", "stageManager", "mic", "lowPower", "batterySaver", "coolDown",
    "gameMode", "antiFlashbang", "record", "easyEffects", "warp", "keyboard", "screenshot", "colorPicker", "musicRecognition", "clipboard", "calculator",
    "timer", "tileWindows", "appLibrary", "rotation", "display", "sound", "micLevel", "nowPlaying", "battery", "resources", "weather",
];

/// This crate's bus: what its own services put, by their own names (exact:
/// 23 Nov audit #6, "audio", "resources"… in lower case read nothing)
fn g(name: &str) -> Value {
    crate::bus::get(name)
}
/// The shell's state: what host-shell and host-desktop keep (Host::set_state),
/// never put on this crate's bus (audit #5: backends, focus, captions, the
/// recorder, needs, health, weather all read Null from g)
fn st(h: &Host, name: &str) -> Value {
    h.state(name).clone()
}
use crate::net::{audio::NAME as AUDIO, audio_streams::NAME as AUDIO_STREAMS, brightness::NAME as BRIGHTNESS, resources::NAME as RESOURCES,
                 wifi_join::NAME as WIFI_JOIN, wifi_share::NAME as WIFI_SHARE};
/// host-sharing's state ("sharing", "quickshare", "localsend"): it's kept in
/// the shell's state (Host::set_state), which this crate's bus never had.
/// 17 Nov: the tile read Null, so it said "Everyone" (an empty level) and
/// was never drawn on
fn hs(h: &Host, name: &str) -> Value {
    let v = g(name);
    if v.is_null() {
        h.state(name).clone()
    } else {
        v
    }
}
fn bs(v: &Value, k: &str) -> bool {
    v[k].as_bool().unwrap_or(false)
}
fn ss<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// A Wi-Fi network as the page needs it (bus "network".networks, NetworkFeed's rows)
#[derive(Clone, Debug, Default)]
struct Net {
    name: String,
    connected: bool,
    known: bool,
    secured: bool,
    enterprise: bool,
    signal: f64,
    connecting: bool,
    failed: String,
    busy: bool,
}

/// The networks: NetworkFeed's list (bus "WifiList", what Settings ->
/// Wi-Fi shows; `network.list` renews it). 20 Nov: this read a bus
/// "network" nothing ever wrote, so the page always said "Looking for
/// networks…" and listed none, not even the one in use.
fn nets() -> Vec<Net> {
    nets_of(&g("WifiList"))
}

/// `nets`, with the network a password is being typed for (`asking`) kept
/// when a scan misses it: its row, and what was typed, went with it
fn with_asked(mut nets: Vec<Net>, asking: &str, asked: &Option<Net>) -> Vec<Net> {
    if let Some(a) = asked.as_ref().filter(|a| !asking.is_empty() && a.name == asking) {
        if !nets.iter().any(|n| n.name == asking) {
            nets.push(a.clone());
        }
    }
    nets
}

/// The item clicked: the menu may have changed since it was drawn, so by its
/// text, wherever that is now; none with it, nothing (an index alone ran
/// whatever stood there: Forget for Disconnect)
fn picked<'a>(items: &'a [Item], i: usize, text: &str) -> Option<&'a Item> {
    items.get(i).filter(|it| !it.sep && it.text == text).or_else(|| items.iter().find(|it| !it.sep && it.text == text))
}

fn nets_of(list: &Value) -> Vec<Net> {
    let connecting = ss(list, "connecting").to_string();
    let failed = ss(list, "failed").to_string();
    list["networks"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| {
                    let name = ss(x, "name").to_string();
                    let busy = !name.is_empty() && name == connecting;
                    Net {
                        connected: bs(x, "connected"),
                        known: bs(x, "known"),
                        secured: !bs(x, "open"),
                        enterprise: bs(x, "enterprise"),
                        signal: x["signal"].as_f64().unwrap_or(0.0),
                        connecting: busy,
                        failed: if !name.is_empty() && name == failed { "Couldn't connect".into() } else { String::new() },
                        busy,
                        name,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The Wi-Fi password rule of the row's "commit": 8 to 63 characters, or a WEP key's length
pub fn psk_ok(text: &str) -> bool {
    let n = text.chars().count();
    wpa_ok(text) || [5, 10, 13, 26].contains(&n)
}

/// A WPA password: 8 to 63 characters, or the 64 hex digits of a raw key
pub fn wpa_ok(text: &str) -> bool {
    let n = text.chars().count();
    (8..=63).contains(&n) || (n == 64 && text.chars().all(|c| c.is_ascii_hexdigit()))
}

/// btIcon(d)
pub fn bt_icon(icon: &str) -> &'static str {
    if icon.contains("headset") || icon.contains("headphone") {
        "headphones"
    } else if icon.contains("phone") {
        "device-mobile"
    } else if icon.contains("keyboard") {
        "keyboard"
    } else if icon.contains("mouse") {
        "mouse"
    } else if icon.contains("audio") {
        "speaker-hifi"
    } else {
        "bluetooth"
    }
}

/// Every tile's page ends the same way: a row to its settings (Settings'
/// page, its part, the row's words). A tile's right-click or long press opens
/// its page, all of them alike (the page's header, its switch, its rows,
/// this link): Sharing's used to open a small menu of its own instead.
pub fn settings_link(page: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match page {
        "wifi" => ("network", "", "Wi-Fi settings…"),
        "bluetooth" => ("network", "Bluetooth", "Bluetooth settings…"),
        "focus" => ("focus", "", "Focus settings…"),
        "caffeine" => ("power", "", "Battery & Power settings…"),
        "sharing" => ("phone", "Sharing", "Sharing settings…"),
        "mirroring" | "cast" => ("displays", "", "Display settings…"),
        "resources" => ("health", "", "Health settings…"),
        _ => return None,
    })
}

fn note(text: &str, tone: &str, center: bool) -> Value {
    json!({"t": "note", "text": text, "tone": tone, "center": center})
}
fn head(text: &str, more: bool) -> Value {
    json!({"t": "head", "text": text, "h": if more { 1 } else { 0 }})
}
fn row(mut o: Value) -> Value {
    o["t"] = json!("row");
    o
}

pub struct ControlCenter {
    tx: Option<Tx>,
    page: String,
    editing: bool,
    asking: String,
    /// that network as it was when asked for (`with_asked`)
    asked: Option<Net>,
    hint: String,
    focus_duration: i64,
    sent_state: String,
    sent_page: String,
    was_open: bool,
    /// the shared second it's at (Service::every_second), and whether the
    /// surface has the first sure answer after the start (`sure`)
    seconds: u64,
    told_sure: bool,
    sharing_look: bool,
    mirroring_look: bool,
    bt_busy: HashSet<String>,
    /// why each device's last action failed (shown on its row)
    bt_failed: tessera_core::services::bluez::Failures,
    art: HashMap<String, String>,
    position: f64,
    last_pos: i64,
    /// the player and track the position was read for (read again on a change)
    pos_key: String,
    last_seen_page: String,
    /// when Bluetooth discovery was last started for its page (it looks
    /// while the list shows, as BluetoothList's Binding)
    bt_scan_at: i64,
    /// the shell's state recheck while a "Bluetooth doesn't work" notice shows
    bt_recheck_at: i64,
    /// the pointer is over the open page's list (the surface says: cc.hover)
    page_hover: bool,
    /// Wi-Fi's and Bluetooth's lists as last shown, and when they were last
    /// sorted: they re-sort every 4 s only while the pointer is away and no
    /// prompt is open, as WifiList's and BluetoothList's snapshots; gone
    /// rows leave at once, new ones go at the end
    shown_order: std::cell::RefCell<HashMap<String, (Vec<String>, i64)>>,
    /// the Wi-Fi page's view, and the join form's values
    wifi_view: WifiView,
    form: HashMap<String, String>,
    form_problem: String,
    form_filled: bool,
    /// the network the form last asked to join (its state on the bus "wifijoin")
    form_ssid_sent: String,
    share_reveal: bool,
    share_copied: i64,
    share_retry: bool,
    /// the Resources page asked for samples (resources.use "graph")
    res_used: bool,
    /// the Wi-Fi page's list last asked for (ms)
    wifi_listed: i64,
}

impl Default for ControlCenter {
    fn default() -> Self {
        Self {
            tx: None,
            wifi_listed: 0,
            page: String::new(),
            editing: false,
            asking: String::new(),
            asked: None,
            hint: String::new(),
            focus_duration: 0,
            sent_state: String::new(),
            sent_page: String::new(),
            was_open: false,
            seconds: 0,
            told_sure: false,
            sharing_look: false,
            mirroring_look: false,
            bt_busy: HashSet::new(),
            bt_failed: Default::default(),
            art: HashMap::new(),
            position: 0.0,
            last_pos: 0,
            pos_key: String::new(),
            last_seen_page: String::new(),
            bt_scan_at: 0,
            bt_recheck_at: 0,
            page_hover: false,
            shown_order: Default::default(),
            wifi_view: WifiView::List,
            form: HashMap::new(),
            form_problem: String::new(),
            form_filled: false,
            form_ssid_sent: String::new(),
            share_reveal: false,
            share_copied: 0,
            share_retry: false,
            res_used: false,
        }
    }
}

impl ControlCenter {
    fn tx(&self) -> Tx {
        self.tx.clone().expect("started")
    }
    fn is_open(h: &Host) -> bool {
        h.state("open").as_str() == Some("controlCenter")
    }

    // ── What the controls say (ModuleDefs.all) ───────────────────────────
    fn defs(&self, h: &Host) -> Vec<(&'static str, Def)> {
        let look = &h.st.shell.look;
        let cfg = h.cfg();
        let sys = g("system");
        let be = st(h, "backends");
        let audio = g(AUDIO);
        let pw = g("Power");
        let focus = st(h, "focus");
        let sharing = hs(h, "sharing");
        let mirr = hs(h, "mirroring");
        let net = g("network");
        let wifi = h.st.shell.get::<Wifi>().cloned().unwrap_or_default();
        let bt = h.st.shell.get::<Bluetooth>().cloned().unwrap_or_default();
        let wifi_enabled = net["wifiEnabled"].as_bool().unwrap_or(wifi.enabled);
        let mut out: Vec<(&'static str, Def)> = vec![];
        for id in IDS {
            let d = match *id {
                "wifi" => {
                    let ssid = if net["ssid"].is_string() { ss(&net, "ssid").to_string() } else { wifi.ssid.clone() };
                    let mut d = def("Wi-Fi", if wifi_enabled { "wifi-high" } else { "wifi-slash" }, wifi_enabled, if !wifi_enabled { "Off" } else if ssid.is_empty() { "Not connected" } else { ssid.as_str() });
                    // (without NetworkManager there's nothing for it to switch: Backends)
                    d.available = !bs(&be, "wifiUnmanaged");
                    d.reason = ss(&be, "wifiShort").into();
                    d
                }
                "bluetooth" => {
                    let on = bt.powered;
                    let short = ss(&be, "btShort");
                    let first = bt.devices.iter().find(|x| x.connected).map(|x| x.name.clone());
                    def("Bluetooth", "bluetooth", on, if !short.is_empty() { short } else if !on { "Off" } else if let Some(n) = &first { n.as_str() } else { "On" })
                }
                "focus" => {
                    let on = focus["on"].as_bool().or(h.state("focus.on").as_bool()).unwrap_or(false);
                    let label = if on { focus["mode"]["name"].as_str().unwrap_or("Focus").to_string() } else { "Focus".into() };
                    let icon = focus["mode"]["icon"].as_str().or(h.state("focus.icon").as_str()).unwrap_or("moon").to_string();
                    let until = focus["until"].as_f64().unwrap_or(0.0);
                    def(&label, &icon, on, if on && until > 0.0 { ss(&focus, "statusText") } else { "" })
                }
                "nightLight" => {
                    let on = bs(&sys, "nightLight");
                    let mut d = def("Night Light", "moon-stars", on, &if on { format!("{}K", sys["nightLightTemp"].as_i64().unwrap_or(0)) } else { "Off".into() });
                    d.needs = "hyprsunset";
                    d
                }
                "darkMode" => def(if look.dark { "Dark mode" } else { "Light mode" }, "circle-half", look.dark, if cfg["appearance"]["mode"] == "auto" { "Auto" } else { "" }),
                // Visible to: phones (Quick Share) and LocalSend together, one
                // level; on whenever it isn't No one; "10 min" counts down
                "sharing" => {
                    let (level, status) = sharing_level(&sharing, cfg);
                    // (right-click opens its page, as every tile does: the
                    // same levels, Send files…, Nearby and its settings)
                    def("Sharing", "share-network", level != "off", &status)
                }
                "mirroring" => {
                    let active = bs(&mirr, "active");
                    let label = if active { ss(&mirr, "targetName").to_string() } else { "Screen mirroring".into() };
                    let mut d = def(&label, "screencast", active, if active { if ss(&mirr, "state") == "streaming" { "Mirroring" } else { "Connecting…" } } else { "" });
                    d.available = mirr["available"].as_bool().unwrap_or(true);
                    d.reason = "Needs GNOME Network Displays".into();
                    d
                }
                "captions" => {
                    // (on/off is the setting; host-desktop's "captions" state has only readiness)
                    let en = cfg["captions"]["enabled"].as_bool().unwrap_or(false);
                    def("Live captions", "closed-captioning", en, if en { "On" } else { "" })
                }
                "keepAwake" => def("Caffeine", "coffee", bs(&sys, "keepAwake"), ss(&sys, "keepAwakeStatus")),
                "stageManager" => def("Stages", "squares-four", cfg["stageManager"]["enabled"].as_bool().unwrap_or(false), ""),
                "mic" => {
                    let muted = bs(&audio, "micMuted");
                    def("Microphone", if muted { "microphone-slash" } else { "microphone" }, !muted, if muted { "Muted" } else { "On" })
                }
                "lowPower" => {
                    let mut d = def("Low Power", "leaf", ss(&pw, "profile") == "power-saver", "");
                    d.available = be["ppd"].as_bool().unwrap_or(true);
                    d.reason = ss(&be, "powerShort").into();
                    d
                }
                "batterySaver" => {
                    let sv = &pw["saver"];
                    let on = bs(sv, "on");
                    let on_battery = bs(&pw, "onBattery");
                    let mut d = def("Battery saver", "battery-low", on, if on { "Until you plug in" } else if on_battery { "" } else { "On battery only" });
                    d.available = bs(&pw, "hasBattery");
                    d.reason = "This computer has no battery".into();
                    d
                }
                "rotation" => {
                    let r = st(h, "rotation");
                    let on = bs(&r, "locked");
                    let mut d = def("Rotation lock", "device-rotate", on, if on { "Stays as it is" } else { "Turns by itself" });
                    d.available = bs(&r, "ready") && bs(&r, "on");
                    d.reason = if bs(&r, "sensor") { "Settings, Displays: Turn the screen by itself" } else { "This computer can't tell which way it's held" }.into();
                    d
                }
                "coolDown" => {
                    let c = g("cooldown");
                    def("Cool-down", "snowflake", bs(&c, "active"), ss(&c, "why"))
                }
                "gameMode" => def("Game Mode", "game-controller", bs(&sys, "gameMode"), ""),
                "antiFlashbang" => def("Anti-Flash", "sun-dim", bs(&sys, "antiFlashbang"), ""),
                "record" => {
                    let rec = bs(&st(h, "screentools"), "recording") || bs(&st(h, "recorder"), "recording");
                    let mut d = def("Record", "record", rec, if rec { "Recording" } else { "" });
                    d.available = st(h, "recorder")["available"].as_bool().unwrap_or(true);
                    d
                }
                "easyEffects" => {
                    let mut d = def("EasyEffects", "faders", bs(&sys, "easyEffects"), "");
                    d.needs = "easyeffects";
                    d
                }
                "warp" => {
                    let mut d = def("WARP", "cloud", bs(&sys, "warp"), "");
                    d.needs = "warp-cli";
                    d
                }
                // (a switch: the keyboard stays up beside Control Center, #763)
                "keyboard" => def("Keyboard", "keyboard", bs(&st(h, "osk"), "open"), ""),
                "screenshot" => def("Screenshot", "camera", false, ""),
                "colorPicker" => def("Colour picker", "eyedropper", false, ""),
                "musicRecognition" => {
                    let mut d = def("Identify song", "music-notes", false, "");
                    d.needs = "songrec";
                    d
                }
                "clipboard" => def("Clipboard", "clipboard-text", false, ""),
                "calculator" => def("Calculator", "calculator", false, ""),
                "timer" => def("Timer", "timer", false, ""),
                "tileWindows" => def("Tile left & right", "square-split-horizontal", false, ""),
                "appLibrary" => def("App Drawer", "squares-four", false, ""),
                "display" => {
                    let mut d = def("Display", "sun", false, "");
                    d.available = g(BRIGHTNESS)["available"].as_bool().unwrap_or(true);
                    d.reason = "No adjustable display brightness".into();
                    d
                }
                "sound" => def("Sound", ss(&audio, "icon"), false, ""),
                "micLevel" => {
                    let muted = bs(&audio, "micMuted");
                    let mut d = def("Microphone level", if muted { "microphone-slash" } else { "microphone" }, false, "");
                    let inputs = &g(AUDIO_STREAMS)["inputs"];
                    d.available = inputs.as_array().map_or_else(|| inputs.as_i64().unwrap_or(1) > 0, |a| !a.is_empty());
                    d.reason = "No microphone found".into();
                    d
                }
                "nowPlaying" => def("Now Playing", "music-notes", false, ""),
                "battery" => {
                    let mut d = def("Battery", "battery-high", false, "");
                    d.available = h.st.shell.get::<tessera_core::services::status::Battery>().is_some_and(|b| b.present);
                    d.reason = "No battery".into();
                    d
                }
                "resources" => def("CPU & memory", "cpu", false, ""),
                _ => {
                    let w = h.st.shell.get::<tessera_core::services::weather::Weather>();
                    def("Weather", w.map_or("", |w| w.icon), false, "")
                }
            };
            out.push((id, d));
        }
        out
    }

    fn usable(d: &Def) -> bool {
        d.available && (d.needs.is_empty() || has_tool(d.needs))
    }
    fn why_not(d: &Def) -> String {
        if Self::usable(d) {
            String::new()
        } else if !d.available {
            if d.reason.is_empty() { "Not available on this computer".into() } else { d.reason.clone() }
        } else {
            format!("Needs {}", d.needs)
        }
    }

    fn local_art(url: &str) -> String {
        url.strip_prefix("file://").map(|p| p.split('?').next().unwrap_or(p).to_string()).unwrap_or_default()
    }

    /// Everything that decides which controls can be used has been read (just
    /// after a start it hasn't, and a control counts as usable until then);
    /// something that never answers isn't waited for past `SURE_AFTER_S`
    fn sure(&self, h: &Host) -> bool {
        let read = [bs(&st(h, "backends"), "ready"), !hs(h, "mirroring").is_null(), !st(h, "recorder").is_null(), !g("Power").is_null(), h.st.shell.get::<tessera_core::services::status::Battery>().is_some()];
        sure(&read, self.seconds)
    }

    fn state(&mut self, h: &Host) -> Value {
        let mut mods = serde_json::Map::new();
        for (id, d) in self.defs(h) {
            let mut m = json!({"label": d.label, "icon": d.icon, "on": d.on, "status": d.status, "usable": Self::usable(&d), "why": Self::why_not(&d)});
            if id == "resources" {
                let r = g(RESOURCES);
                m["title"] = json!(format!("CPU {}%", (r["cpu"].as_f64().unwrap_or(0.0) * 100.0).round()));
                m["sub"] = json!(format!("Memory {}%", (r["memory"].as_f64().unwrap_or(0.0) * 100.0).round()));
            } else if id == "weather" {
                let w = h.st.shell.get::<tessera_core::services::weather::Weather>();
                m["title"] = json!(match w {
                    Some(w) if w.ready => format!("{}{}", w.temp, st(h, "weather")["unit"].as_str().unwrap_or("°")),
                    _ => "—".into(),
                });
                m["sub"] = json!(w.map_or(String::new(), |w| if !w.condition.is_empty() { w.condition.clone() } else { w.place.clone() }));
            }
            if !d.menu.is_empty() {
                m["menu"] = menu_json(&d.menu);
            }
            mods.insert(id.to_string(), m);
        }
        let players = h.st.shell.get::<Players>().cloned().unwrap_or_default();
        let p = players.chosen();
        let art_url = p.map(|p| p.track.art_url.clone()).unwrap_or_default();
        let mut art = Self::local_art(&art_url);
        if art.is_empty() && art_url.starts_with("http") {
            match self.art.get(&art_url) {
                Some(f) => art = f.clone(),
                None => {
                    self.art.insert(art_url.clone(), String::new());
                    let (tx, u) = (self.tx(), art_url.clone());
                    std::thread::spawn(move || {
                        if let Some(f) = tessera_core::services::mpris::art_file(&u) {
                            tx.send(M::Art(u, f.to_string_lossy().into_owned()));
                        }
                    });
                }
            }
        }
        let cast = hs(h, "cast");
        let account = g("account");
        let profiles: Value = if self.page == "sound" {
            let ap = g("AudioProfiles");
            map_alts(&ap)
        } else {
            json!([])
        };
        json!({
            "sure": self.sure(h),
            "modules": mods,
            "media": {
                "has": p.is_some(), "identity": p.map_or("", |p| p.identity.as_str()), "title": p.map_or("", |p| p.track.title.as_str()),
                "artist": p.map_or("", |p| p.track.artist.as_str()), "playing": p.is_some_and(|p| p.playing), "art": art,
                "prev": p.is_some_and(|p| p.can_prev), "next": p.is_some_and(|p| p.can_next), "toggle": p.is_some_and(|p| p.can_play),
                "seek": p.is_some_and(|p| p.track.length > 0), "position": self.position,
                "length": p.map_or(0.0, |p| p.track.length as f64 / 1e6),
            },
            "cast": cast["devices"].as_array().is_some_and(|d| !d.is_empty()) || bs(&cast, "active"),
            "casting": bs(&cast, "active"),
            "avatar": Self::local_art(ss(&account, "pictureUrl")),
            "user": ss(&account, "name"),
            // (Sound's outputs that switch the card over first)
            "profiles": profiles,
        })
    }

    // ── The open page, as blocks ─────────────────────────────────────────
    fn build(&mut self, h: &Host, name: &str) -> Option<Value> {
        if name.is_empty() || name == "sound" || name == "mic" {
            return None;
        }
        let mut page = match name {
            "wifi" => self.wifi_page(h),
            "bluetooth" => self.bt_page(h),
            "focus" => self.focus_page(h),
            "caffeine" => self.caffeine_page(),
            "sharing" => self.sharing_page(h),
            "mirroring" => self.mirroring_page(h),
            "cast" => self.cast_page(h),
            "resources" => self.resources_page(),
            _ => json!({"name": name, "title": name, "blocks": []}),
        };
        // the same last row on every page (not Wi-Fi's password form or its QR code)
        let sub_view = name == "wifi" && !matches!(self.wifi_view, WifiView::List);
        if let (Some((_, _, label)), false, Some(blocks)) = (settings_link(name), sub_view, page["blocks"].as_array_mut()) {
            blocks.push(json!({"t": "gap", "h": 6}));
            blocks.push(row(json!({"id": "settings", "icon": "gear-six", "title": label})));
        }
        Some(page)
    }

    fn wifi_menu(n: &Net) -> Vec<Item> {
        let mut items = vec![];
        if n.connected {
            items.push(Item::new("Disconnect", Do::Ask("network.disconnect", json!([n.name]))));
        } else if n.known || !n.secured {
            items.push(Item::new("Connect", Do::Ask("network.connect", json!([n.name]))));
        }
        if !n.connected && n.secured {
            items.push(Item::new(if n.enterprise { "Connect with sign-in…" } else { "Connect with password…" }, if n.enterprise { Do::WifiForm(n.name.clone()) } else { Do::Asking(n.name.clone()) }));
        }
        items.push(Item::sep());
        if (n.connected || n.known) && !n.enterprise {
            items.push(Item::new("Share network…", Do::WifiShare(n.name.clone())));
        }
        items.push(Item::new("Copy name", Do::Cmd(strs(&["wl-copy", "--", &n.name]))));
        if n.known {
            items.push(Item::new("Forget network", Do::Ask("network.forget", json!([n.name]))).danger());
        }
        items.push(Item::sep());
        items.push(Item::new("Network details…", Do::Settings("network", "")));
        items
    }

    fn wifi_page(&mut self, h: &Host) -> Value {
        match self.wifi_view.clone() {
            WifiView::Form(ssid, hidden) => {
                // (joined: back to the list)
                let j = g(WIFI_JOIN);
                if !self.form_ssid_sent.is_empty() && ss(&j, "ssid") == self.form_ssid_sent && ss(&j, "stage") == "connected" {
                    self.wifi_view = WifiView::List;
                    self.form.clear();
                    self.form_ssid_sent.clear();
                } else {
                    return self.form_page(&ssid, hidden);
                }
            }
            WifiView::Share(ssid) => return self.share_page(&ssid),
            WifiView::List => {}
        }
        self.wifi_list_page(h)
    }

    fn wifi_list_page(&self, h: &Host) -> Value {
        let be = st(h, "backends");
        let net = g("network");
        let wifi = h.st.shell.get::<Wifi>().cloned().unwrap_or_default();
        let on = net["wifiEnabled"].as_bool().unwrap_or(wifi.enabled);
        let present = net["wifiPresent"].as_bool().unwrap_or(wifi.present);
        let unmanaged = bs(&be, "wifiUnmanaged");
        let mut networks = with_asked(nets(), &self.asking, &self.asked);
        networks.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.known.cmp(&a.known)).then(b.signal.partial_cmp(&a.signal).unwrap_or(std::cmp::Ordering::Equal)));
        let mut networks = self.hold_order("wifi", networks, |n| n.name.clone());
        networks.truncate(30);
        let mut blocks = vec![];
        if unmanaged {
            let can_nm = bs(&be, "canStartNm");
            let app = ss(&be, "wifiApp");
            blocks.push(json!({"t": "notice", "icon": "wifi-slash", "title": ss(&be, "wifiTitle"), "status": ss(&be, "wifiReason"),
                "act": if can_nm { "Start NetworkManager".to_string() } else if !app.is_empty() { format!("Open {}", ss(&be, "wifiAppName")) } else { String::new() },
                "busy": ss(&st(h, "health"), "fixing") == "networkmanager", "id": "fix"}));
        } else {
            if !on || networks.is_empty() {
                blocks.push(note(if !present { "No Wi-Fi adapter" } else if !on { "Wi-Fi is off" } else { "Looking for networks…" }, "secondary", true));
            }
            for n in if on { networks.clone() } else { vec![] } {
                let items = Self::wifi_menu(&n);
                let status = if n.connected {
                    "Connected"
                } else if n.connecting {
                    "Connecting…"
                } else if !n.failed.is_empty() {
                    "Couldn't connect"
                } else if n.known {
                    "Known network"
                } else {
                    ""
                };
                blocks.push(row(json!({
                    "id": format!("n:{}", n.name),
                    "icon": if n.signal > 0.66 { "wifi-high" } else if n.signal > 0.33 { "wifi-medium" } else { "wifi-low" },
                    "hl": n.connected, "title": n.name, "status": status, "trail": if n.secured { "lock-simple" } else { "" },
                    "act": if n.connected && !n.enterprise { "qr-code" } else { "" }, "busy": n.busy, "menu": menu_json(&items),
                })));
                if self.asking == n.name {
                    blocks.push(json!({"t": "pass", "id": format!("n:{}", n.name), "status": self.hint}));
                } else if !n.failed.is_empty() {
                    blocks.push(note(&n.failed, "danger", false));
                }
            }
            // (no adapter, Ethernet only or a USB stick pulled out: nothing to join with)
            if on && present {
                blocks.push(row(json!({"id": "join", "icon": "plus", "title": "Join other network…"})));
            }
        }
        json!({"name": "wifi", "title": "Wi-Fi", "switch": !unmanaged, "switchOn": on, "refresh": !unmanaged, "blocks": blocks})
    }

    fn bt_menu(d: &tessera_core::services::bluez::Device, busy: bool) -> Vec<Item> {
        let a = d.address.clone();
        let mut items = vec![];
        if d.connected {
            items.push(Item::new("Disconnect", Do::Bt(a.clone(), "disconnect")));
        } else if d.paired {
            items.push(Item::new("Connect", Do::Bt(a.clone(), "connect")));
        }
        if busy && !d.paired {
            items.push(Item::new("Stop pairing", Do::Bt(a.clone(), "cancel-pairing")));
        } else if !d.paired {
            items.push(Item::new("Pair", Do::Bt(a.clone(), "pair")));
        }
        if d.paired {
            // (BlueZ's Trusted isn't in the core reading: offered both ways)
            items.push(Item::new("Connect automatically", Do::Bt(a.clone(), "trust")));
            items.push(Item::new("Don't connect automatically", Do::Bt(a.clone(), "untrust")));
        }
        items.push(Item::sep());
        items.push(Item::new("Copy address", Do::Cmd(strs(&["wl-copy", "--", &a]))));
        if d.paired {
            items.push(Item::new("Forget device", Do::Bt(a, "remove")).danger());
        }
        items.push(Item::sep());
        items.push(Item::new("Bluetooth settings…", Do::Settings("network", "Bluetooth")));
        items
    }

    fn bt_devices(h: &Host) -> Vec<tessera_core::services::bluez::Device> {
        let bt = h.st.shell.get::<Bluetooth>().cloned().unwrap_or_default();
        let mut devices: Vec<_> = bt.devices.into_iter().filter(|d| d.paired || !d.name.is_empty()).collect();
        devices.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.paired.cmp(&a.paired)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let mut seen = HashSet::new();
        devices.retain(|d| d.paired || d.name.is_empty() || seen.insert(d.name.clone()));
        devices.truncate(40);
        devices
    }

    /// `items` (sorted) in the order last shown, unless it's time to re-sort
    fn hold_order<T>(&self, page: &str, items: Vec<T>, key: impl Fn(&T) -> String) -> Vec<T> {
        let mut all = self.shown_order.borrow_mut();
        let (order, at) = all.entry(page.to_string()).or_insert((Vec::new(), 0));
        let now = now_ms();
        let still = self.page_hover || !self.asking.is_empty() || now - *at < 4000;
        if !still || order.is_empty() {
            *order = items.iter().map(&key).collect();
            *at = now;
            return items;
        }
        let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
        let keys: Vec<String> = slots.iter().map(|t| key(t.as_ref().unwrap())).collect();
        let mut out = Vec::new();
        for k in order.iter() {
            if let Some(i) = keys.iter().position(|x| x == k) {
                if let Some(t) = slots[i].take() {
                    out.push(t);
                }
            }
        }
        out.extend(slots.into_iter().flatten());
        *order = out.iter().map(&key).collect();
        out
    }

    fn bt_page(&self, h: &Host) -> Value {
        let be = st(h, "backends");
        let bt = h.st.shell.get::<Bluetooth>().cloned().unwrap_or_default();
        let btstate = ss(&be, "btState");
        let devices = self.hold_order("bluetooth", Self::bt_devices(h), |d| d.address.clone());
        let pics = g("devices")["pictures"].clone();
        let mut blocks = vec![];
        if !btstate.is_empty() && btstate != "ok" {
            blocks.push(json!({"t": "notice", "id": "fix", "icon": "bluetooth-slash", "title": ss(&be, "btTitle"), "status": ss(&be, "btReason"), "act": ss(&be, "btFixLabel"), "busy": bs(&be, "btFixing")}));
        } else {
            if !bt.powered || devices.is_empty() {
                blocks.push(note(if !bt.present { "No Bluetooth adapter. If this computer has one, check that it isn't switched off in its settings or with a key." } else if !bt.powered { "Bluetooth is off" } else { "Looking for devices…" }, "secondary", true));
            }
            for d in if bt.powered { devices.clone() } else { vec![] } {
                let busy = self.bt_busy.contains(&d.address);
                let items = Self::bt_menu(&d, busy);
                let status = if d.connected {
                    match d.battery {
                        Some(p) => format!("Connected · {p}%"),
                        None => "Connected".into(),
                    }
                } else if busy && !d.paired {
                    "Pairing…".into()
                } else if busy {
                    "Connecting…".into()
                } else if let Some(why) = self.bt_failed.of(&d) {
                    why.to_string()
                } else if d.paired {
                    "Not connected".into()
                } else {
                    String::new()
                };
                blocks.push(row(json!({"id": format!("d:{}", d.address), "icon": bt_icon(&d.icon), "pic": pics[&d.address].as_str().unwrap_or(""), "hl": d.connected,
                    "title": if d.name.is_empty() { d.address.clone() } else { d.name.clone() }, "status": status, "busy": busy, "menu": menu_json(&items)})));
            }
        }
        json!({"name": "bluetooth", "title": "Bluetooth", "switch": btstate == "ok" || btstate.is_empty() && bt.present, "switchOn": bt.powered,
               "refresh": btstate == "ok" || btstate.is_empty() && bt.present, "blocks": blocks})
    }

    fn focus_page(&self, h: &Host) -> Value {
        let focus = st(h, "focus");
        let active = ss(&focus, "active").to_string();
        let mut blocks = vec![];
        for m in focus["modes"].as_array().cloned().unwrap_or_default() {
            let is_active = ss(&m, "id") == active && !active.is_empty();
            let sched = &m["schedule"];
            let status = if is_active {
                ss(&focus, "statusText").to_string()
            } else if bs(sched, "enabled") {
                let c24 = tessera_core::locale::clock24(&h.cfg());
                format!("Scheduled {}–{}", fmt_hm(ss(sched, "from"), c24), fmt_hm(ss(sched, "to"), c24))
            } else {
                String::new()
            };
            blocks.push(row(json!({"id": format!("f:{}", ss(&m, "id")), "icon": ss(&m, "icon"), "title": ss(&m, "name"), "hl": is_active, "status": status, "trail": if is_active { "check" } else { "" }})));
        }
        blocks.push(json!({"t": "gap", "h": 12}));
        blocks.push(json!({"t": "head", "text": "Turn on"}));
        blocks.push(json!({"t": "seg", "id": "len", "options": ["Until off", "For 1 hour", "Until evening"], "cur": if self.focus_duration == 3_600_000 { 1 } else if self.focus_duration == -1 { 2 } else { 0 }}));
        let _ = h;
        json!({"name": "focus", "title": "Focus", "blocks": blocks})
    }

    fn caffeine_page(&self) -> Value {
        let sys = g("system");
        let mut blocks = vec![];
        for (minutes, title) in [(60, "For 1 hour"), (120, "For 2 hours"), (0, "Until turned off")] {
            let active = bs(&sys, "keepAwake") && sys["keepAwakeMinutes"].as_i64().unwrap_or(0) == minutes;
            blocks.push(row(json!({"id": format!("c:{minutes}"), "icon": if minutes > 0 { "timer" } else { "coffee" }, "title": title, "hl": active,
                // (the end time under a timed choice; "Until turned off" would only repeat its title)
                "status": if active && minutes > 0 { ss(&sys, "keepAwakeStatus") } else { "" }, "trail": if active { "check" } else { "" }})));
        }
        blocks.push(json!({"t": "gap", "h": 6}));
        blocks.push(note("The screen won't dim, lock or sleep while you're away. Closing the lid still sleeps.", "tertiary", false));
        json!({"name": "caffeine", "title": "Caffeine", "switch": true, "switchOn": bs(&sys, "keepAwake"), "switchLabel": "Keep the screen awake", "blocks": blocks})
    }

    fn sharing_page(&self, h: &Host) -> Value {
        const LEVELS: [&str; 3] = ["off", "10min", "everyone"];
        let sh = hs(h, "sharing");
        let cfg = h.cfg();
        let seg = |id: &str, cur: &str| json!({"t": "seg", "id": id, "options": ["No one", "10 minutes", "Everyone"], "cur": LEVELS.iter().position(|l| *l == cur).unwrap_or(0)});
        let qs = hs(h, "quickshare");
        let ls = hs(h, "localsend");
        // one level for Android phones (Quick Share) and LocalSend together
        let (level, status) = sharing_level(&sh, cfg);
        let mut blocks = vec![head("Visible to", true), seg("all", &level)];
        let needs = bs(&qs, "bluetoothNeeded");
        let bt_on = qs["bluetoothOn"].as_bool().unwrap_or(true);
        blocks.push(note(
            &if needs && !bt_on {
                "Turn on Bluetooth so Android phones can find this computer.".to_string()
            } else if level == "10min" {
                format!("{status}: Android phones (Quick Share) and devices with LocalSend")
            } else {
                "Android phones (Quick Share) and devices with LocalSend".to_string()
            },
            if needs && !bt_on { "danger" } else { "tertiary" },
            false,
        ));
        blocks.push(head("Your name", true));
        let user = std::env::var("USER").unwrap_or_else(|_| "Tessera".into());
        blocks.push(json!({"t": "field", "id": "name", "title": cfg["sharing"]["name"].as_str().unwrap_or(""), "status": format!("{user}'s computer")}));
        blocks.push(json!({"t": "gap", "h": 6}));
        blocks.push(row(json!({"id": "send", "icon": "paper-plane-tilt", "title": "Send files…", "status": "To a phone or computer nearby", "dis": !(ls["available"].as_bool().unwrap_or(true) && !h.state("picker.busy").as_bool().unwrap_or(false))})));
        blocks.push(head("Nearby", true));
        let devices = sh["devices"].as_array().cloned().unwrap_or_default();
        for d in &devices {
            let p = &d["progress"];
            let sending = p.is_object();
            let status = if sending {
                if bs(p, "waiting") {
                    "Waiting for them to accept…".to_string()
                } else {
                    let total = p["total"].as_f64().unwrap_or(0.0);
                    format!("{}% sent", (100.0 * if total > 0.0 { p["done"].as_f64().unwrap_or(0.0) / total } else { 0.0 }).round())
                }
            } else if ss(d, "prefer") == "quickshare" {
                "Quick Share".into()
            } else {
                "LocalSend".into()
            };
            let icon = match ss(d, "type") {
                "mobile" => "device-mobile",
                "laptop" => "laptop",
                _ => "desktop",
            };
            blocks.push(row(json!({"id": format!("s:{}", ss(d, "name")), "icon": icon, "title": ss(d, "name"), "status": status, "trail": "paper-plane-tilt"})));
        }
        if devices.is_empty() {
            blocks.push(note("No devices nearby. Make sure they're on the same Wi-Fi with LocalSend open, or Quick Share visible to everyone.", "tertiary", false));
        }
        let errors: Vec<&str> = [ss(&ls, "error"), ss(&qs, "error")].into_iter().filter(|e| !e.is_empty()).collect();
        if !errors.is_empty() {
            blocks.push(note(&errors.join(" "), "danger", false));
        }
        json!({"name": "sharing", "title": "Sharing", "switch": true, "switchOn": level != "off", "switchLabel": "Visible to nearby devices", "blocks": blocks})
    }

    fn mirroring_page(&self, h: &Host) -> Value {
        let m = hs(h, "mirroring");
        let needs = st(h, "needs");
        let displays = m["displays"].as_array().cloned().unwrap_or_default();
        let mut blocks = vec![];
        for d in &displays {
            let here = !ss(&m, "target").is_empty() && ss(&m, "target") == ss(d, "uuid");
            let streaming = ss(&m, "state") == "streaming";
            // (Mirroring.protocolName)
            let proto = d["protocolName"].as_str().unwrap_or(match ss(d, "protocol") {
                "chromecast" => "Chromecast",
                "miracast" => "Miracast (network)",
                "mice" => "Miracast",
                p => p,
            });
            blocks.push(row(json!({"id": format!("m:{}", ss(d, "uuid")), "icon": if ss(d, "protocol") == "chromecast" { "television-simple" } else { "screencast" },
                "hl": here && streaming, "title": ss(d, "name"), "status": if here { if streaming { "Mirroring" } else { "Connecting…" } } else { proto },
                "busy": here && ss(&m, "state") == "connecting", "trail": if here { "stop" } else { "" }})));
        }
        let no_nm = bs(&needs, "checked") && !bs(&needs, "networkManager");
        let err = ss(&m, "error");
        let p2p = m["p2p"].as_bool().unwrap_or(true);
        if displays.is_empty() || !err.is_empty() || !p2p || no_nm {
            let text = if !m["available"].as_bool().unwrap_or(true) {
                "Screen mirroring needs GNOME Network Displays. Install it in Settings → Displays."
            } else if !err.is_empty() {
                err
            } else if no_nm {
                "Miracast TVs need NetworkManager (for Wi-Fi Direct), which isn't running here. Chromecasts and Miracast over the network still work."
            } else if displays.is_empty() {
                "Looking for TVs… Turn on the TV's screen mirroring (Miracast, Screen Mirroring or Cast), nearby."
            } else {
                "This computer's Wi-Fi can't do Wi-Fi Direct: Miracast TVs need it. Chromecasts and network Miracast still work."
            };
            blocks.push(note(text, if !err.is_empty() { "danger" } else { "tertiary" }, false));
        }
        json!({"name": "mirroring", "title": "Screen mirroring", "blocks": blocks})
    }

    fn cast_page(&self, h: &Host) -> Value {
        let c = hs(h, "cast");
        let needs = st(h, "needs");
        let health = st(h, "health");
        let p = h.st.shell.get::<Players>().and_then(|ps| ps.chosen().cloned());
        let active = bs(&c, "active");
        let can_cast = bs(&c, "canCastPlaying");
        let mut blocks = vec![];
        let text = if active {
            format!("Playing on {}: {}", ss(&c["device"], "name"), ss(&c, "title"))
        } else if let Some(p) = &p {
            if can_cast {
                format!("Cast “{}” to:", if p.track.title.is_empty() { &p.identity } else { &p.track.title })
            } else {
                format!("“{}” doesn't say what it's playing, so it can't be cast. Cast a video or song from Files instead.", if p.identity.is_empty() { "This app" } else { &p.identity })
            }
        } else {
            "Play something first, then choose where it goes.".into()
        };
        blocks.push(note(&text, "secondary", false));
        let devices = c["devices"].as_array().cloned().unwrap_or_default();
        for d in &devices {
            let here = active && c["device"]["id"] == d["id"];
            let st = ss(&c, "state");
            // (Cast.iconFor: a speaker by its model, else a TV)
            let icon = if !ss(d, "icon").is_empty() {
                ss(d, "icon").to_string()
            } else {
                let m = format!("{} {}", ss(d, "model"), ss(d, "name")).to_lowercase();
                (if ["nest", "home", "speaker", "audio"].iter().any(|w| m.contains(w)) { "speaker-hifi" } else { "television-simple" }).to_string()
            };
            blocks.push(row(json!({"id": format!("t:{}", ss(d, "id")), "icon": icon, "hl": here, "title": ss(d, "name"),
                "status": if here { if st == "playing" { "Playing" } else if st == "paused" { "Paused" } else { "Connecting…" } } else { ss(d, "model") },
                "trail": if here { "stop" } else { "" }, "busy": here && (st == "connecting" || st == "loading"), "dis": !(here || (can_cast && p.is_some()))})));
        }
        let checked = bs(&needs, "checked");
        let avahi = bs(&needs, "avahi");
        if checked && !avahi {
            let busy = bs(&needs, "installing") || ss(&health, "fixing") == "avahi";
            blocks.push(row(json!({"id": "avahi", "icon": "wifi-high", "title": if busy { "Turning on…" } else { "Turn on network discovery" }, "status": "TVs are found with avahi, which isn't running", "busy": busy})));
        }
        if devices.is_empty() && (!checked || avahi) {
            blocks.push(note(if has_tool("avahi-browse") { "No Chromecast or Google TV on this network. Check that it's on and on the same Wi-Fi." } else { "Finding TVs needs avahi (avahi-browse)." }, "tertiary", false));
        }
        json!({"name": "cast", "title": "Cast", "blocks": blocks})
    }

    fn resources_page(&self) -> Value {
        let r = g(RESOURCES);
        let pct = |k: &str| format!("{}%", (r[k].as_f64().unwrap_or(0.0) * 100.0).round());
        // (ResourcesPage: one ResourceRow per reading, with its last minute)
        let mut blocks: Vec<Value> = r["stats"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|st| {
                        let detail = ss(st, "detail");
                        json!({"t": "graph", "id": format!("r:{}", ss(st, "key")), "icon": ss(st, "icon"), "title": ss(st, "label"),
                               "status": if detail.is_empty() { ss(st, "text").to_string() } else { format!("{} · {detail}", ss(st, "text")) },
                               "values": st["history"].clone(), "max": st["max"].as_f64().unwrap_or(1.0)})
                    })
                    .collect()
            })
            .unwrap_or_default();
        if blocks.is_empty() {
            blocks.push(row(json!({"id": "cpu", "icon": "cpu", "title": "Processor", "status": pct("cpu")})));
            blocks.push(row(json!({"id": "mem", "icon": "memory", "title": "Memory", "status": pct("memory")})));
        }
        blocks.extend([
            json!({"t": "gap", "h": 2}),
            note(&format!("The last minute, once a second. Network counts every interface but loopback, containers and VPN tunnels.{}", if r["gpuAvailable"].as_bool().unwrap_or(false) { "" } else { " Your GPU driver doesn't report its load." }), "tertiary", false),
        ]);
        json!({"name": "resources", "title": "CPU & memory", "blocks": blocks})
    }

    // ── Doing ────────────────────────────────────────────────────────────
    fn exec(&mut self, h: &mut Host, d: Do) {
        match d {
            Do::Ask(c, a) => h.ask(c, a),
            Do::Cmd(c) => spawn_cmd(c),
            Do::Asking(n) => {
                self.asked = nets().into_iter().find(|x| x.name == n);
                self.asking = n;
            }
            Do::Config(k, v) => crate::util::config_set(k, v),
            Do::Settings(page, target) => h.ask("panels.openSettings", json!([page, target])),
            Do::Bt(addr, verb) => {
                self.bt_busy.insert(addr.clone());
                self.bt_failed.clear(&addr);
                let tx = self.tx();
                let a2 = addr.clone();
                std::thread::spawn(move || {
                    // (BlueZ's answer read, so a failure says why on the row)
                    let r = tessera_core::services::bluez::act(verb, &a2);
                    tx.send(M::Done(a2, r));
                });
            }
            Do::WifiForm(n) => self.open_form(h, &n, n.is_empty()),
            Do::WifiShare(n) => self.open_share(h, &n),
            Do::Nop => {}
        }
    }

    // ── Wi-Fi: the join form and the share card, inside its page ─────────

    fn open_form(&mut self, h: &mut Host, ssid: &str, hidden: bool) {
        self.asking.clear();
        self.form = HashMap::from([
            ("security".to_string(), if hidden { "psk" } else { "enterprise" }.to_string()),
            ("eap".into(), "peap".into()),
            ("phase2".into(), "mschapv2".into()),
            ("ca".into(), "system".into()),
        ]);
        self.form_problem.clear();
        self.form_filled = hidden;
        self.wifi_view = WifiView::Form(ssid.to_string(), hidden);
        // (a saved network's settings again, never its secrets)
        h.ask("wifijoin.dismiss", json!([]));
        if !hidden {
            h.ask("wifijoin.saved", json!([ssid]));
        }
    }

    fn open_share(&mut self, h: &mut Host, ssid: &str) {
        self.asking.clear();
        self.share_reveal = false;
        self.share_copied = 0;
        self.wifi_view = WifiView::Share(ssid.to_string());
        h.ask("wifishare.share", json!([ssid]));
    }

    fn close_wifi_view(&mut self, h: &mut Host) {
        if let WifiView::Share(_) = self.wifi_view {
            h.ask("wifishare.close", json!([]));
        }
        self.wifi_view = WifiView::List;
        self.form.clear();
    }

    fn fv(&self, k: &str) -> String {
        self.form.get(k).cloned().unwrap_or_default()
    }

    /// WifiJoinForm.submit
    fn submit_form(&mut self, h: &mut Host) {
        let WifiView::Form(ssid, hidden) = self.wifi_view.clone() else { return };
        let name = if hidden { self.fv("name").trim().to_string() } else { ssid };
        let (sec, eap) = (self.fv("security"), self.fv("eap"));
        let tls = eap == "tls";
        let psk = self.fv("psk");
        self.form_problem = if name.is_empty() {
            "Type the network name."
        } else if sec == "psk" && !wpa_ok(&psk) {
            "Wi-Fi passwords are 8 to 63 characters (or a 64-digit key)."
        } else if sec == "enterprise" && self.fv("identity").trim().is_empty() {
            "Type your username (often your email address)."
        } else if sec == "enterprise" && !tls && self.fv("password").is_empty() {
            "Type your password."
        } else if sec == "enterprise" && tls && (self.fv("clientCert").is_empty() || self.fv("privateKey").is_empty()) {
            "Choose your certificate and private key files."
        } else if sec == "enterprise" && self.fv("ca") == "file" && self.fv("caFile").is_empty() {
            "Choose the CA certificate file, or use the system's certificates."
        } else {
            ""
        }
        .to_string();
        if !self.form_problem.is_empty() {
            return;
        }
        let ca = if self.fv("ca") == "file" { self.fv("caFile") } else { self.fv("ca") };
        h.ask("wifijoin.join", json!([{
            "ssid": name, "hidden": hidden, "security": sec, "eap": eap, "phase2": self.fv("phase2"),
            "identity": self.fv("identity"), "anonymous": self.fv("anonymous"), "domain": self.fv("domain"),
            "ca": ca, "clientCert": self.fv("clientCert"), "privateKey": self.fv("privateKey"),
            "password": if tls { String::new() } else { self.fv("password") }, "keyPassword": self.fv("keyPassword"), "psk": psk,
        }]));
        // (the typed secrets aren't kept once they're sent)
        for k in ["password", "keyPassword", "psk"] {
            self.form.remove(k);
        }
        self.form_ssid_sent = name;
    }

    fn form_page(&mut self, ssid: &str, hidden: bool) -> Value {
        let j = g(WIFI_JOIN);
        // (a saved enterprise network: its settings, once)
        let saved = &j["saved"];
        if !self.form_filled && saved["exists"] == true && saved["name"].as_str().is_none_or(|n| n == ssid) {
            self.form_filled = true;
            if ss(saved, "keyMgmt") == "wpa-eap" {
                let e = ss(saved, "eap");
                if ["peap", "ttls", "tls", "pwd"].contains(&e) {
                    self.form.insert("eap".into(), e.into());
                }
                for (k, from) in [("phase2", "phase2"), ("identity", "identity"), ("anonymous", "anonymous"), ("domain", "domain"), ("caFile", "caFile"), ("clientCert", "clientCert"), ("privateKey", "privateKey")] {
                    if !ss(saved, from).is_empty() {
                        self.form.insert(k.into(), ss(saved, from).into());
                    }
                }
                let ca = if !ss(saved, "caFile").is_empty() { "file" } else if ss(saved, "systemCa") == "yes" { "system" } else { "none" };
                self.form.insert("ca".into(), ca.into());
            }
        }
        let mine = !self.form_ssid_sent.is_empty() && ss(&j, "ssid") == self.form_ssid_sent;
        let joining = mine && bs(&j, "busy");
        let field = |id: &str, value: String, placeholder: &str, secret: bool| json!({"t": "field", "id": format!("f:{id}"), "title": value, "status": placeholder, "flag": secret});
        let seg = |id: &str, opts: &[(&str, &str)], cur: &str| json!({"t": "seg", "id": format!("f:{id}"), "options": opts.iter().map(|o| o.1).collect::<Vec<_>>(), "cur": opts.iter().position(|o| o.0 == cur).unwrap_or(0)});
        let mut blocks = vec![
            head(if hidden { "Join other network" } else { ssid }, false),
            note(if hidden { "For a network that doesn't show its name." } else { "This network needs a username and password, or a certificate." }, "tertiary", false),
        ];
        let sec = self.fv("security");
        if hidden {
            blocks.push(field("name", self.fv("name"), "Network name", false));
            blocks.push(seg("security", form_options("security"), &sec));
        }
        if sec == "psk" {
            blocks.push(field("psk", self.fv("psk"), "Password", true));
        }
        if sec == "enterprise" {
            let eap = self.fv("eap");
            blocks.push(seg("eap", form_options("eap"), &eap));
            if eap == "peap" || eap == "ttls" {
                blocks.push(seg("phase2", form_options("phase2"), &self.fv("phase2")));
            }
            blocks.push(field("identity", self.fv("identity"), "Username", false));
            if eap == "tls" {
                blocks.push(field("clientCert", self.fv("clientCert"), "Certificate file (path)", false));
                blocks.push(field("privateKey", self.fv("privateKey"), "Private key file (path)", false));
                blocks.push(field("keyPassword", self.fv("keyPassword"), "Private key password", true));
            } else {
                blocks.push(field("password", self.fv("password"), "Password", true));
            }
            blocks.push(seg("ca", form_options("ca"), &self.fv("ca")));
            if self.fv("ca") == "file" {
                blocks.push(field("caFile", self.fv("caFile"), "CA certificate file (path)", false));
            }
            blocks.push(field("domain", self.fv("domain"), "Domain (optional)", false));
            blocks.push(field("anonymous", self.fv("anonymous"), "Anonymous identity (optional)", false));
        }
        let failure = if mine && ss(&j, "stage") == "error" { ss(&j, "error").to_string() } else { String::new() };
        if !self.form_problem.is_empty() {
            blocks.push(note(&self.form_problem, "danger", false));
        } else if !failure.is_empty() {
            blocks.push(note(&failure, "danger", false));
        }
        let join = if joining { if ss(&j, "stage") == "saving" { "Saving…" } else { "Joining…" } } else { "Join" };
        blocks.push(json!({"t": "buttons", "id": "f:buttons", "options": ["Cancel", join], "cur": 1, "busy": joining}));
        json!({"name": "wifi", "title": "Wi-Fi", "switch": false, "refresh": false, "blocks": blocks})
    }

    fn share_page(&self, ssid: &str) -> Value {
        let w = g(WIFI_SHARE);
        let stage = ss(&w, "stage");
        let mut blocks = vec![head(&format!("Share “{ssid}”"), false)];
        if stage == "error" {
            blocks.push(note(ss(&w, "error"), "danger", false));
            if ss(&w, "error").contains("qrencode") {
                blocks.push(json!({"t": "buttons", "id": "s:install", "options": ["Install qrencode"], "cur": 0}));
            }
        } else {
            blocks.push(json!({"t": "picture", "id": "s:qr", "pic": if stage == "ready" { ss(&w, "qr") } else { "" }, "title": format!("QR code to join {ssid}")}));
            blocks.push(note("Point another phone's camera at the code to join.", "tertiary", true));
        }
        let pw = ss(&w, "password");
        if !pw.is_empty() {
            let copied = now_ms() - self.share_copied < 1500;
            blocks.push(row(json!({"id": "s:password", "icon": "key", "title": "Password", "status": if self.share_reveal { pw.to_string() } else { "•".repeat(pw.chars().count().min(12)) },
                "trail": if self.share_reveal { "eye-slash" } else { "eye" }})));
            blocks.push(json!({"t": "buttons", "id": "s:buttons", "options": ["Done", if copied { "Copied" } else { "Copy password" }], "cur": 1}));
        } else {
            blocks.push(json!({"t": "buttons", "id": "s:buttons", "options": ["Done"], "cur": 0}));
        }
        json!({"name": "wifi", "title": "Wi-Fi", "switch": false, "refresh": false, "blocks": blocks})
    }

    /// A click in the form or the card
    fn wifi_view_block(&mut self, h: &mut Host, id: &str, what: &str, text: &str) -> bool {
        match self.wifi_view.clone() {
            WifiView::List => false,
            WifiView::Form(..) => {
                let Some(k) = id.strip_prefix("f:") else { return true };
                if k == "buttons" {
                    if text == "Cancel" {
                        h.ask("wifijoin.dismiss", json!([]));
                        self.close_wifi_view(h);
                    } else {
                        self.submit_form(h);
                    }
                } else if what.starts_with("seg:") {
                    if let Some(v) = form_choice(k, what) {
                        self.form.insert(k.into(), v.into());
                    }
                } else if what == "commit" || what == "enter" {
                    self.form.insert(k.into(), text.into());
                    self.form_problem.clear();
                    // (Enter in a field joins, as the form's onAccepted)
                    if what == "enter" {
                        self.submit_form(h);
                    }
                }
                true
            }
            WifiView::Share(ssid) => {
                match (id, text) {
                    ("s:password", _) => self.share_reveal = !self.share_reveal,
                    ("s:buttons", "Done") => self.close_wifi_view(h),
                    ("s:buttons", "Copy password") => {
                        let pw = ss(&g(WIFI_SHARE), "password").to_string();
                        h.ask("wifishare.copy", json!([pw]));
                        self.share_copied = now_ms();
                    }
                    ("s:install", _) => {
                        h.ask("needs.install", json!([["qrencode"]]));
                        // (shared again once it's there: WifiShareCard's re-share)
                        self.share_retry = true;
                        let _ = ssid;
                    }
                    _ => {}
                }
                true
            }
        }
    }

    fn set_page(&mut self, h: &mut Host, p: &str) {
        if self.page != p {
            self.page = p.to_string();
            h.set_state("ccPage", json!(p));
            if Self::is_open(h) {
                h.tell("controlcenter", json!({"ccPage": p}));
            }
            self.page_changed(h);
        }
    }

    fn page_changed(&mut self, h: &mut Host) {
        self.asking.clear();
        self.hint.clear();
        if self.page != "wifi" && self.wifi_view != WifiView::List {
            self.close_wifi_view(h);
        }
        // (the graphs sample once a second while their page shows)
        let res = self.page == "resources";
        if res != self.res_used {
            self.res_used = res;
            h.ask("resources.use", json!([{"kind": "graph", "on": res}]));
        }
        if self.page == "sound" {
            h.ask("audioprofiles.refresh", json!([]));
        }
        // (the Wi-Fi list: a scan, as WifiPage does on showing; tick renews it)
        if self.page == "wifi" {
            h.ask("network.rescan", json!([]));
            self.wifi_listed = now_ms();
        }
        let want = self.page == "sharing";
        if want != self.sharing_look {
            self.sharing_look = want;
            h.ask("sharing.look", json!([want]));
        }
        let mir = self.page == "mirroring";
        if mir != self.mirroring_look {
            self.mirroring_look = mir;
            h.ask("mirroring.look", json!([mir]));
        }
        // (scanning only while their page shows)
        if self.page == "wifi" {
            h.ask("network.rescan", json!([]));
        }
        self.sent_page.clear();
    }

    /// ModuleDefs.all[id].act()
    fn module_act(&mut self, h: &mut Host, id: &str) {
        let defs = self.defs(h);
        let Some((_, d)) = defs.iter().find(|(i, _)| *i == id) else { return };
        let on = d.on;
        let sys = g("system");
        let ask = |h: &mut Host, c: &'static str, a: Value| h.ask(c, a);
        match id {
            "wifi" => ask(h, "network.wifi", json!([!on])),
            "bluetooth" => {
                if ss(&st(h, "backends"), "btFix") == "unblock" {
                    ask(h, "backends.fixBluetooth", json!([]));
                } else {
                    // (the answer read: blocked, it says why)
                    tessera_core::services::radio::toggle(tessera_core::services::radio::Radio::Bluetooth, !on);
                }
            }
            "focus" => {
                if on {
                    ask(h, "focus.deactivate", json!([]))
                } else {
                    ask(h, "focus.activate", json!(["dnd", 0, false]))
                }
            }
            "nightLight" => ask(h, "system.set", json!(["nightLight", !on])),
            "darkMode" => ask(h, "system.toggleDarkMode", json!([])),
            "sharing" => ask(h, "sharing.setLevel", json!([if on { "off" } else { "10min" }])),
            "mirroring" => {
                if on {
                    ask(h, "mirroring.stop", json!([]))
                } else {
                    self.set_page(h, "mirroring")
                }
            }
            "captions" => {
                let c = st(h, "captions");
                if bs(&c, "ready") || h.cfg()["captions"]["enabled"].as_bool().unwrap_or(false) {
                    ask(h, "captions.toggle", json!([]))
                } else {
                    ask(h, "panels.openSettings", json!(["accessibility", ""]))
                }
            }
            "keepAwake" => ask(h, "system.setKeepAwake", json!([!bs(&sys, "keepAwake"), 0])),
            "stageManager" => crate::util::config_set("stageManager.enabled", json!(!on)),
            "mic" => ask(h, "audio.toggleMic", json!([true])),
            "lowPower" => ask(h, "power.setMode", json!([if on { "balanced" } else { "power-saver" }])),
            "batterySaver" => ask(h, "power.saverToggle", json!([])),
            "rotation" => ask(h, "rotation.lock", json!([!on])),
            "coolDown" => ask(h, "cooldown.toggle", json!([])),
            "gameMode" => ask(h, "system.set", json!(["gameMode", !on])),
            "antiFlashbang" => ask(h, "system.set", json!(["antiFlashbang", !on])),
            "record" => ask(h, "recorder.openToolbar", json!([])), // the recording toolbar (again: stop)
            "easyEffects" => ask(h, "system.setEasyEffects", json!([!on])),
            "warp" => ask(h, "system.setWarp", json!([!on])),
            "keyboard" => ask(h, "panels.toggle", json!(["keyboard"])),
            "screenshot" => ask(h, "screen.select", json!(["screenshot"])),
            "colorPicker" => ask(h, "screen.select", json!(["color"])),
            "musicRecognition" => {
                ask(h, "panels.close", json!([]));
                ask(h, "system.identifySong", json!([]));
            }
            "clipboard" => ask(h, "panels.show", json!(["clipboard"])),
            "calculator" => {
                ask(h, "panels.close", json!([]));
                spawn_cmd(strs(&["sh", "-c", "gnome-calculator || qalculate-gtk || kcalc || galculator"]));
            }
            "timer" => {
                ask(h, "panels.set", json!(["ncTab", 2]));
                ask(h, "panels.show", json!(["notificationCenter"]));
            }
            "tileWindows" => {
                ask(h, "panels.close", json!([]));
                ask(h, "tiling.arrange", json!(["leftRight"]));
            }
            "appLibrary" => ask(h, "panels.show", json!(["launchpad"])),
            _ => {}
        }
    }

    fn block(&mut self, h: &mut Host, page: &str, id: &str, what: &str, text: &str) {
        // (every page's last row: settings_link)
        if id == "settings" {
            if let Some((p, part, _)) = settings_link(page) {
                h.ask("panels.openSettings", json!([p, part]));
                return;
            }
        }
        match (page, what) {
            ("wifi", "switch") => {
                let net = g("network");
                let on = net["wifiEnabled"].as_bool().unwrap_or_else(|| h.st.shell.get::<Wifi>().is_some_and(|w| w.enabled));
                h.ask("network.wifi", json!([!on]));
            }
            ("wifi", "refresh") => h.ask("network.rescan", json!([])),
            ("bluetooth", "switch") => {
                let on = h.st.shell.get::<Bluetooth>().is_some_and(|b| b.powered);
                tessera_core::services::radio::toggle(tessera_core::services::radio::Radio::Bluetooth, !on);
            }
            // (none while a device pairs or connects: bluez::busy)
            ("bluetooth", "refresh") => {
                tessera_core::services::bluez::scan("controlcenter", 8);
            }
            ("caffeine", "switch") => h.ask("system.setKeepAwake", json!([!bs(&g("system"), "keepAwake"), 0])),
            ("sharing", "switch") => {
                let on = sharing_level(&hs(h, "sharing"), h.cfg()).0 != "off";
                h.ask("sharing.setLevel", json!([if on { "off" } else { "10min" }]))
            }
            ("wifi", _) => self.wifi_block(h, id, what, text),
            ("bluetooth", _) => {
                if id == "fix" {
                    h.ask("backends.fixBluetooth", json!([]));
                    return;
                }
                let addr = id.strip_prefix("d:").unwrap_or("");
                // (a device already pairing or connecting: a second click starts nothing)
                if self.bt_busy.contains(addr) {
                    return;
                }
                if let Some(d) = Self::bt_devices(h).into_iter().find(|d| d.address == addr) {
                    let verb = if d.connected { "disconnect" } else if d.paired { "connect" } else { "pair" };
                    self.exec(h, Do::Bt(d.address, verb));
                }
            }
            ("focus", _) => {
                if id == "len" {
                    if let Some(i) = what.strip_prefix("seg:").and_then(|s| s.parse::<usize>().ok()) {
                        self.focus_duration = [0, 3_600_000, -1].get(i).copied().unwrap_or(0);
                    }
                } else if let Some(m) = id.strip_prefix("f:") {
                    let focus = st(h, "focus");
                    if ss(&focus, "active") == m {
                        h.ask("focus.deactivate", json!([]));
                    } else {
                        h.ask("focus.activate", json!([m, self.focus_duration, false]));
                    }
                }
            }
            ("caffeine", _) => {
                if let Some(min) = id.strip_prefix("c:").and_then(|m| m.parse::<i64>().ok()) {
                    let sys = g("system");
                    let active = bs(&sys, "keepAwake") && sys["keepAwakeMinutes"].as_i64().unwrap_or(0) == min;
                    h.ask("system.setKeepAwake", json!([!active, if active { 0 } else { min }]));
                }
            }
            ("sharing", _) => self.sharing_block(h, id, what, text),
            ("mirroring", _) => {
                let sh = hs(h, "mirroring");
                if let Some(u) = id.strip_prefix("m:") {
                    if ss(&sh, "target") == u {
                        h.ask("mirroring.stop", json!([]));
                    } else if let Some(d) = sh["displays"].as_array().and_then(|a| a.iter().find(|d| ss(d, "uuid") == u)) {
                        h.ask("mirroring.start", json!([d]));
                    }
                }
            }
            ("cast", _) => {
                let c = hs(h, "cast");
                if id == "avahi" {
                    h.ask("needs.turnOnAvahi", json!([]));
                } else if let Some(tid) = id.strip_prefix("t:") {
                    if bs(&c, "active") && ss(&c["device"], "id") == tid {
                        h.ask("cast.stop", json!([]));
                    } else if let Some(d) = c["devices"].as_array().and_then(|a| a.iter().find(|d| ss(d, "id") == tid)) {
                        h.ask("cast.castPlaying", json!([d]));
                    }
                }
            }
            _ => {}
        }
    }

    fn wifi_block(&mut self, h: &mut Host, id: &str, what: &str, text: &str) {
        if id == "fix" {
            let be = st(h, "backends");
            h.ask(if bs(&be, "canStartNm") { "backends.startNm" } else { "backends.openWifiApp" }, json!([]));
            return;
        }
        if self.wifi_view_block(h, id, what, text) {
            return;
        }
        if id == "join" {
            self.open_form(h, "", true);
            return;
        }
        let Some(name) = id.strip_prefix("n:") else { return };
        let Some(n) = with_asked(nets(), &self.asking, &self.asked).into_iter().find(|n| n.name == name) else { return };
        match what {
            "cancel" => {
                self.asking.clear();
                self.hint.clear();
            }
            // (the row's QR button: the share card; "Other options…": the form)
            "action" => self.open_share(h, &n.name),
            "other" => self.open_form(h, &n.name, false),
            "commit" => {
                if !psk_ok(text) {
                    self.hint = if text.is_empty() { "Type the password first." } else { "Wi-Fi passwords are 8 to 63 characters (or a 64-digit key)." }.into();
                    return;
                }
                h.ask("network.join", json!([n.name, text]));
                self.asking.clear();
            }
            _ => {
                if n.connected {
                    h.ask("network.disconnect", json!([n.name]));
                } else if n.known || !n.secured {
                    h.ask("network.connect", json!([n.name]));
                } else if n.enterprise {
                    self.open_form(h, &n.name, false);
                } else {
                    self.asked = Some(n.clone());
                    self.asking = if self.asking == n.name { String::new() } else { n.name };
                    // (WifiList: a new prompt starts without the last one's hint)
                    self.hint.clear();
                }
            }
        }
    }

    fn sharing_block(&mut self, h: &mut Host, id: &str, what: &str, text: &str) {
        const LEVELS: [&str; 3] = ["off", "10min", "everyone"];
        let seg = what.strip_prefix("seg:").and_then(|s| s.parse::<usize>().ok()).and_then(|i| LEVELS.get(i).copied());
        match (id, seg) {
            ("all", Some(l)) => h.ask("sharing.setLevel", json!([l])),
            // (one level since 17 Nov: the old per-protocol rows set it too)
            ("localsend" | "quickshare", Some(l)) => h.ask("sharing.setLevel", json!([l])),
            ("name", _) if what == "commit" || what == "enter" => crate::util::config_set("sharing.name", json!(text.trim())),
            ("send", _) => h.ask("panels.pickShare", json!([])),
            _ => {
                if let Some(n) = id.strip_prefix("s:") {
                    let sh = hs(h, "sharing");
                    if let Some(d) = sh["devices"].as_array().and_then(|a| a.iter().find(|d| ss(d, "name") == n)) {
                        if !d["progress"].is_object() {
                            h.ask("sharing.pickFor", json!([d]));
                        }
                    }
                }
            }
        }
    }

    /// cc.pick: a row's menu item, or a module's (a == ["", id, i, text])
    fn pick(&mut self, h: &mut Host, page: &str, id: &str, i: usize, text: &str) {
        if page.is_empty() {
            let defs = self.defs(h);
            if let Some((_, d)) = defs.into_iter().find(|(m, _)| *m == id) {
                if let Some(it) = picked(&d.menu, i, text).cloned() {
                    self.exec(h, it.act);
                }
            }
            return;
        }
        let items: Vec<Item> = match page {
            "wifi" => id.strip_prefix("n:").and_then(|n| with_asked(nets(), &self.asking, &self.asked).into_iter().find(|x| x.name == n)).map(|n| Self::wifi_menu(&n)).unwrap_or_default(),
            "bluetooth" => id.strip_prefix("d:").and_then(|a| Self::bt_devices(h).into_iter().find(|d| d.address == a)).map(|d| {
                let busy = self.bt_busy.contains(&d.address);
                Self::bt_menu(&d, busy)
            }).unwrap_or_default(),
            _ => vec![],
        };
        if let Some(it) = picked(&items, i, text).cloned() {
            self.exec(h, it.act);
        }
    }

    fn open_edge(&mut self, h: &mut Host, open: bool) {
        self.sent_state.clear();
        // (the position is read afresh as it opens)
        self.pos_key.clear();
        self.sent_page.clear();
        if open {
            h.tell("controlcenter", json!({"ccPage": self.page, "editing": self.editing}));
            self.page_changed(h);
        } else if self.was_open {
            // closed: Sharing and Mirroring stop looking (their pages'
            // onVisibleChanged), a Wi-Fi prompt goes (WifiList's hide)
            if self.sharing_look {
                self.sharing_look = false;
                h.ask("sharing.look", json!([false]));
            }
            if self.mirroring_look {
                self.mirroring_look = false;
                h.ask("mirroring.look", json!([false]));
            }
            self.asking.clear();
            self.hint.clear();
            if self.wifi_view != WifiView::List {
                self.close_wifi_view(h);
            }
            if self.res_used {
                self.res_used = false;
                h.ask("resources.use", json!([{"kind": "graph", "on": false}]));
            }
            // closed: back to the grid next time (Panels.close clears
            // ccPage), now that the bar opens a page here too
            if !self.page.is_empty() {
                self.page.clear();
                h.set_state("ccPage", json!(""));
            }
            // closed: leave editing
            if self.editing {
                self.editing = false;
                h.set_state("ccEditing", json!(false));
            }
        }
    }

    fn tell_state(&mut self, h: &mut Host) {
        let st = self.state(h);
        self.told_sure |= st["sure"] == true;
        let s = st.to_string();
        if s != self.sent_state {
            self.sent_state = s;
            h.tell("controlcenter", json!({"state": st}));
        }
    }

    fn tick(&mut self, h: &mut Host) {
        let open = Self::is_open(h);
        if open != self.was_open {
            self.open_edge(h, open);
            self.was_open = open;
        }
        if !open {
            // (once, before it's ever opened: which controls it has; 24 Dec)
            if !self.told_sure && self.sure(h) {
                self.tell_state(h);
            }
            return;
        }
        // the playing track's position, once a second
        // (QSMedia: read again on opening and when the player or track
        // changes, playing or not; then once a second while it plays)
        if let Some(p) = h.st.shell.get::<Players>().and_then(|p| p.chosen().cloned()) {
            let key = format!("{}|{}|{}", p.bus, p.track.title, p.track.length);
            let changed = key != self.pos_key;
            if changed || (p.playing && now_ms() - self.last_pos >= 1000) {
                // (another song: not at the last one's place until it's read;
                // just opened, there's no key: the last place stands)
                let song = |k: &str| k.rsplit_once('|').map(|k| k.0.to_string());
                if !self.pos_key.is_empty() && song(&key) != song(&self.pos_key) {
                    self.position = 0.0;
                }
                self.pos_key = key;
                self.last_pos = now_ms();
                let (tx, bus) = (self.tx(), p.bus.clone());
                std::thread::spawn(move || {
                    // (over D-Bus: busctl isn't on every system)
                    if let Some(us) = tessera_core::services::mpris::number(&bus, "Position") {
                        tx.send(M::Position(us / 1e6));
                    }
                });
            }
        }
        if self.page == "wifi" && now_ms() - self.wifi_listed >= 4000 {
            self.wifi_listed = now_ms();
            h.ask("network.list", json!([]));
        }
        if self.page == "bluetooth" {
            let be = st(h, "backends");
            let state = ss(&be, "btState").to_string();
            let powered = h.st.shell.get::<Bluetooth>().is_some_and(|b| b.powered);
            // (discovery on while the list shows: bluetoothctl's scan, renewed;
            // paused while a device pairs or connects, as discovery disturbs
            // it, and renewed at the next second after: bluez::busy)
            let may = tessera_core::services::bluez::may_scan(powered, tessera_core::services::bluez::busy());
            if (state.is_empty() || state == "ok") && may && now_ms() - self.bt_scan_at >= 8000 && tessera_core::services::bluez::scan("controlcenter", 9) {
                self.bt_scan_at = now_ms();
            }
            // (BluetoothList: the notice checks again every 3 s until it's fixed)
            if !state.is_empty() && state != "ok" && now_ms() - self.bt_recheck_at >= 3000 {
                self.bt_recheck_at = now_ms();
                h.ask("backends.recheck", json!([]));
            }
        }
        self.tell_state(h);
        // (WifiShareCard: shared again once qrencode is installed)
        if let WifiView::Share(ssid) = self.wifi_view.clone() {
            if self.share_retry && ss(&g(WIFI_SHARE), "stage") == "error" && has_tool("qrencode") {
                self.share_retry = false;
                h.ask("wifishare.share", json!([ssid]));
            }
        }
        if let Some(pm) = self.build(h, &self.page.clone()) {
            let s = pm.to_string();
            if s != self.sent_page {
                self.sent_page = s;
                h.tell("controlcenter", json!({"page": pm}));
            }
        }
    }
}

fn map_alts(ap: &Value) -> Value {
    let sw = ss(ap, "switching").to_string();
    Value::Array(
        ap["alternatives"]
            .as_array()
            .map(|a| a.iter().map(|x| json!({"name": ss(x, "name"), "kind": ss(x, "kind"), "busy": !sw.is_empty() && ss(x, "profile") == sw, "id": crate::net::audio_profiles::alt_id(x)})).collect())
            .unwrap_or_default(),
    )
}

/// Focus.fmt(hhmm): "22:00" as stored, or "10:00 PM" on the 12-hour clock
fn fmt_hm(s: &str, clock24: bool) -> String {
    let parsed = s.split_once(':').and_then(|(a, b)| Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?)));
    match parsed {
        Some((hr, min)) if !clock24 && hr < 24 && min < 60 => format!("{}:{:02} {}", (hr + 11) % 12 + 1, min, if hr >= 12 { "PM" } else { "AM" }),
        _ => s.to_string(),
    }
}

fn spawn_cmd(c: Vec<String>) {
    std::thread::spawn(move || {
        let _ = run_full(&c, None);
    });
}

impl Service for ControlCenter {
    fn name(&self) -> &'static str {
        "ControlCenter"
    }
    fn every_second(&mut self, h: &mut Host, n: u64) {
        // (the host's shared second: was a timer of its own)
        self.seconds = n;
        self.message(h, Box::new(M::Poll));
    }
    fn calls(&self) -> &'static [&'static str] {
        &["cc"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("status");
        h.st.shell.want("bluez");
        h.st.shell.want("mpris");
        h.st.shell.want("weather");
        let tx = Tx::new(h.sender("ControlCenter"));
        self.tx = Some(tx.clone());
        h.set_state("ccPage", json!(""));
        h.set_state("ccEditing", json!(false));
    }
    fn call(&mut self, h: &mut Host, call: &str, a: &Value) {
        let a0 = a.get(0).cloned().unwrap_or(Value::Null);
        let s = |i: usize| a.get(i).and_then(Value::as_str).unwrap_or("").to_string();
        match call {
            // (the surface asks as it's made ready and as it opens; open, the
            // tick below answers)
            "cc.state" => {
                if !Self::is_open(h) {
                    self.tell_state(h);
                }
            }
            "cc.act" => self.module_act(h, &s(0)),
            "cc.page" => self.set_page(h, &s(0)),
            "cc.hover" => self.page_hover = a0 == true,
            "cc.editing" => {
                self.editing = a0 == true;
                h.set_state("ccEditing", json!(self.editing));
            }
            "cc.layout" => {
                if let Some(l) = a0.as_array() {
                    crate::util::config_set("controlCenter.layout", Value::Array(l.iter().map(|x| json!(x.as_str().map(String::from).unwrap_or_else(|| x.to_string()))).collect()));
                }
            }
            "cc.media" => {
                let w = s(0);
                let players = h.st.shell.get::<Players>().cloned().unwrap_or_default();
                if let Some(p) = players.chosen() {
                    match w.as_str() {
                        "previous" => tessera_core::services::mpris::control(&p.bus, "Previous"),
                        "next" => tessera_core::services::mpris::control(&p.bus, "Next"),
                        "toggle" => tessera_core::services::mpris::control(&p.bus, "PlayPause"),
                        x if x.starts_with("seek:") && p.track.length > 0 => {
                            let frac = x[5..].parse::<f64>().unwrap_or(0.0).clamp(0.0, 1.0);
                            let target = (frac * p.track.length as f64) as i64;
                            self.position = target as f64 / 1e6;
                            // (the tick below would read the place before it)
                            self.last_pos = now_ms();
                            // (an absolute place, as QSMedia sets it: the offset
                            // from the position read now (-1), not one up to a
                            // second old; Seek, as before, so no track id)
                            let track = tessera_core::services::mpris::Track { id: String::new(), ..p.track.clone() };
                            tessera_core::services::mpris::seek(&p.bus, &track, target, -1);
                        }
                        _ => {}
                    }
                }
            }
            "cc.block" => {
                // (Sound is drawn there; its card-switching outputs are this shell's)
                if s(0) == "sound" && s(1).starts_with("prof:") {
                    // (by its card and profile: the list may have changed since it was drawn)
                    if let Some(alt) = crate::net::audio_profiles::find(&g("AudioProfiles"), &s(1)[5..]) {
                        h.ask("audioprofiles.pick", json!([alt]));
                    }
                    return;
                }
                if s(0) != self.page || self.build(h, &self.page.clone()).is_none() {
                    return;
                }
                let what = s(2);
                let (page, id, text) = (s(0), s(1), s(3));
                self.block(h, &page, &id, &what, &text);
            }
            "cc.pick" => {
                let i = a.get(2).and_then(Value::as_u64).unwrap_or(u64::MAX) as usize;
                self.pick(h, &s(0), &s(1), i, &s(3));
            }
            _ => {}
        }
        // answer at once, not at the next tick
        if Self::is_open(h) {
            self.tick(h);
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Poll => self.tick(h),
            M::Done(addr, r) => {
                self.bt_busy.remove(&addr);
                self.bt_failed.note(&addr, r, h.st.shell.get::<Bluetooth>());
            }
            M::Art(url, file) => {
                self.art.insert(url, file);
            }
            M::Position(p) => {
                // (far from what's shown: told at once, not at the next second)
                let far = (p - self.position).abs() > 1.5;
                self.position = p;
                if far && Self::is_open(h) {
                    self.tell_state(h);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_network_asked_for_stays_when_a_scan_misses_it() {
        let net = |n: &str| super::Net { name: n.into(), secured: true, ..Default::default() };
        let names = |v: Vec<super::Net>| v.into_iter().map(|n| n.name).collect::<Vec<_>>();
        let asked = Some(net("Cafe"));
        assert_eq!(names(super::with_asked(vec![net("Home")], "Cafe", &asked)), ["Home", "Cafe"]);
        assert_eq!(names(super::with_asked(vec![net("Cafe"), net("Home")], "Cafe", &asked)), ["Cafe", "Home"]);
        // (nothing asked for any more, or another)
        assert_eq!(names(super::with_asked(vec![net("Home")], "", &asked)), ["Home"]);
        assert_eq!(names(super::with_asked(vec![net("Home")], "Work", &asked)), ["Home"]);
    }

    #[test]
    fn a_menu_that_changed_never_runs_another_item() {
        use super::{picked, Do, Item};
        let texts = |i: usize, t: &str| {
            let now = [Item::new("Connect", Do::Nop), Item::sep(), Item::new("Forget device", Do::Nop)];
            picked(&now, i, t).map(|x| x.text.clone())
        };
        assert_eq!(texts(0, "Connect").as_deref(), Some("Connect"));
        // (drawn with one more item above it)
        assert_eq!(texts(3, "Forget device").as_deref(), Some("Forget device"));
        // (what was clicked is gone)
        assert_eq!(texts(2, "Disconnect"), None);
        assert_eq!(texts(1, ""), None);
    }

    #[test]
    fn which_controls_work_is_sure_once_everything_is_read_or_never_answers() {
        assert!(!super::sure(&[true, false], 3));
        assert!(super::sure(&[true, true], 1));
        assert!(super::sure(&[false, false], super::SURE_AFTER_S));
    }

    #[test]
    fn its_own_services_are_read_by_their_names() {
        // (audit #6: "resources" in lower case read Null, so the tile said CPU 0%)
        crate::bus::put(super::RESOURCES, serde_json::json!({"cpu": 0.42, "memory": 0.5}));
        let page = super::ControlCenter::default().resources_page();
        assert_eq!(page["blocks"][0]["status"], "42%");
        crate::bus::put(super::WIFI_SHARE, serde_json::json!({"stage": "ready", "qr": "/tmp/qr.png"}));
        let page = super::ControlCenter::default().share_page("Home");
        assert!(page["blocks"].as_array().unwrap().iter().any(|b| b["pic"] == "/tmp/qr.png"));
    }

    #[test]
    fn every_bus_name_read_here_is_put_by_this_crate() {
        // (audit #5, #6: names read from the bus that only host-shell or
        // host-desktop keep, in the shell's state, or in the wrong case, read
        // Null for ever; those go through st(h, …))
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut all = String::new();
        let mut dirs = vec![src];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    all += &std::fs::read_to_string(&p).unwrap();
                }
            }
        }
        let me = include_str!("cc.rs");
        // (put by nothing at all: the surface fills these from its own services, so Null is the fallback)
        let unpublished = ["network", "devices"];
        let reads = me.match_indices("g(\"").filter(|(i, _)| !me[..*i].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
        for name in reads.filter_map(|(i, _)| me[i + 3..].split('"').next()) {
            if unpublished.contains(&name) {
                continue;
            }
            let put = [format!("put(\"{name}\""), format!("NAME: &str = \"{name}\""), format!("(\"{name}\", \""), format!("\"{name}\",\n")];
            assert!(put.iter().any(|p| all.contains(p.as_str())), "cc.rs reads {name:?} from the bus, and nothing in host-system puts it");
        }
    }

    #[test]
    fn the_join_forms_choices_come_by_number() {
        assert_eq!(super::form_choice("security", "seg:0"), Some("open"));
        assert_eq!(super::form_choice("security", "seg:2"), Some("enterprise"));
        assert_eq!(super::form_choice("eap", "seg:1"), Some("ttls"));
        assert_eq!(super::form_choice("phase2", "seg:2"), Some("gtc"));
        assert_eq!(super::form_choice("ca", "seg:2"), Some("file"));
        assert_eq!(super::form_choice("ca", "seg:3"), None);
        assert_eq!(super::form_choice("domain", "seg:0"), None);
    }

    #[test]
    fn wifi_rows_from_the_feeds_list() {
        let l = serde_json::json!({"networks": [
            {"name": "Home", "signal": 80.0, "connected": true, "known": true, "open": false, "enterprise": false},
            {"name": "Cafe", "signal": 40.0, "connected": false, "known": false, "open": true, "enterprise": false}],
            "connecting": "Cafe", "failed": ""});
        let n = super::nets_of(&l);
        assert_eq!(n.len(), 2);
        assert!(n[0].connected && n[0].known && n[0].secured && !n[0].busy);
        assert!(!n[1].secured && n[1].connecting && n[1].busy && n[1].failed.is_empty());
        assert!(super::nets_of(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn every_tile_page_ends_with_its_settings() {
        for page in ["wifi", "bluetooth", "focus", "caffeine", "sharing", "mirroring", "cast", "resources"] {
            let (p, _, label) = super::settings_link(page).unwrap_or_else(|| panic!("{page} has no settings row"));
            assert!(!p.is_empty() && label.ends_with(" settings…"), "{page}: {label}");
        }
        assert_eq!(super::settings_link("sharing"), Some(("phone", "Sharing", "Sharing settings…")));
    }

    use super::*;
    #[test]
    fn the_sharing_tile_says_and_shows_one_level() {
        // host-sharing's state there: its words (the countdown)
        let st = json!({"level": "10min", "levelText": "7 min left", "on": true});
        assert_eq!(sharing_level(&st, &json!({})), ("10min".into(), "7 min left".into()));
        // not there (the bug of 17 Nov: Null read as "Everyone", drawn off): the config's one key
        let cfg = json!({"sharing": {"quickShare": "everyone", "quickShareHotspot": true}});
        assert_eq!(sharing_level(&Value::Null, &cfg), ("everyone".into(), "Everyone".into()));
        assert_eq!(sharing_level(&Value::Null, &json!({})), ("off".into(), "No one".into()));
        // (an old config with only LocalSend's key)
        assert_eq!(sharing_level(&Value::Null, &json!({"sharing": {"receiving": "10min"}})).0, "10min");
    }
    #[test]
    fn wifi_passwords() {
        assert!(psk_ok("12345678") && psk_ok("abcde") && psk_ok(&"x".repeat(63)));
        assert!(!psk_ok("") && !psk_ok("1234567") && !psk_ok(&"x".repeat(64)));
        // (a raw 64-hex-digit WPA key is fine; WEP lengths only in the row's prompt)
        assert!(psk_ok(&"a1".repeat(32)) && wpa_ok(&"a1".repeat(32)));
        assert!(!wpa_ok("abcde") && wpa_ok(&"x".repeat(63)) && !wpa_ok(&"x".repeat(64)));
        assert_eq!(fmt_hm("22:00", true), "22:00");
        assert_eq!(fmt_hm("22:00", false), "10:00 PM");
        assert_eq!(fmt_hm("00:30", false), "12:30 AM");
        assert_eq!(fmt_hm("07:05", false), "7:05 AM");
        assert_eq!(fmt_hm("soon", false), "soon");
    }
    #[test]
    fn device_icons() {
        assert_eq!(bt_icon("audio-headset"), "headphones");
        assert_eq!(bt_icon("input-mouse"), "mouse");
        assert_eq!(bt_icon("audio-card"), "speaker-hifi");
        assert_eq!(bt_icon(""), "bluetooth");
    }
    #[test]
    fn wifi_menus_follow_the_network() {
        let n = Net { name: "Home".into(), connected: true, known: true, secured: true, ..Default::default() };
        let m = ControlCenter::wifi_menu(&n);
        assert_eq!(m[0].text, "Disconnect");
        assert!(m.iter().any(|i| i.text == "Forget network" && i.danger));
        let o = Net { name: "Cafe".into(), secured: true, ..Default::default() };
        let m = ControlCenter::wifi_menu(&o);
        assert!(m.iter().any(|i| i.text == "Connect with password…"));
        assert!(!m.iter().any(|i| i.text == "Connect"));
    }
}
