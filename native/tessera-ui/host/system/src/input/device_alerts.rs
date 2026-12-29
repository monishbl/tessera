//! Device connections, shown as live alerts in the dynamic island, replacing
//! shell/services/Devices.qml:
//!   bluetooth  devices connecting or disconnecting, with their battery
//!   usb        USB devices and drives plugged in or removed (drives: Open;
//!              30 Dec: phones: Open files, and SD cards in a built-in reader)
//!   displays   monitors connected or disconnected
//!   audio      sound moving to another output (wired headphones, HDMI…)
//! Nothing is posted for the first seconds after start (Island's `armed`,
//! 4 s), so devices already present don't announce themselves. Alerts go to
//! host-shell's Island as `island.post` [event, ms]; sounds as `sound.play`.
//!
//! Reads: tessera-core's bluez reading (polled once a second: the QML reacted
//! to its signals 700 ms after a change), bus "quickshare" {running} and
//! "fastpair" {busy, levels: {address: [{label,value}]}} (host-sharing), bus
//! "files" {manager}. Its own `udevadm monitor`, Hyprland's events and a
//! `pactl subscribe` (the QML's shared PulseEvents; net's PulseEvents may
//! share it later). Call "devicealerts.openDrive" [dev] is the drive alert's
//! Open button, "devicealerts.openPhone" [udev path] a phone's Open files
//! (its card is the USB phone watcher's too, host-sharing's phone.rs: one key,
//! "phone", so one entry; state "phonefiles" tells it which phones open).
//!
//! Differences: without pactl the Pipewire default-sink fallback isn't ported.

use super::common::*;
use super::common_island as island;
use super::phone_files;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use tessera_core::host::{Host, Service};
use tessera_core::services::bluez::{Bluetooth, Device};

const BLUE: &str = "#0A84FF";
const ORANGE: &str = "#FF9F0A";
const GREEN: &str = "#30D158";
const PURPLE: &str = "#BF5AF2";
const DANGER: &str = "#FF453A";
const DIM: &str = "#8cffffff"; // Qt.rgba(1, 1, 1, 0.55)

pub fn bt_icon(icon: &str) -> &'static str {
    let i = icon.to_lowercase();
    if i.contains("headset") || i.contains("headphone") {
        "headphones"
    } else if i.contains("audio") || i.contains("speaker") {
        "speaker-hifi"
    } else if i.contains("mouse") {
        "mouse"
    } else if i.contains("keyboard") {
        "keyboard"
    } else if i.contains("gaming") || i.contains("joystick") {
        "game-controller"
    } else if i.contains("phone") {
        "device-mobile"
    } else if i.contains("watch") {
        "watch"
    } else if i.contains("computer") {
        "desktop"
    } else {
        "bluetooth"
    }
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// `\bneedle` (and `needle\b` when `end`) anywhere in hay
fn word(hay: &str, needle: &str, end: bool) -> bool {
    hay.match_indices(needle).any(|(i, _)| {
        let before = hay[..i].chars().last();
        let after = hay[i + needle.len()..].chars().next();
        !is_word(before) && (!end || !is_word(after))
    })
}

/// `\bqc ?\d`
fn qc_digit(n: &str) -> bool {
    n.match_indices("qc").any(|(i, _)| {
        if is_word(n[..i].chars().last()) {
            return false;
        }
        let r = &n[i + 2..];
        let r = r.strip_prefix(' ').unwrap_or(r);
        r.chars().next().is_some_and(|c| c.is_ascii_digit())
    })
}

/// `\bear ?\(`
fn ear_paren(n: &str) -> bool {
    n.match_indices("ear").any(|(i, _)| {
        if is_word(n[..i].chars().last()) {
            return false;
        }
        let r = &n[i + 3..];
        r.strip_prefix(' ').unwrap_or(r).starts_with('(')
    })
}

/// A drawing of the device (assets/devices) for its island card, from the
/// kind Bluetooth reports and its name: earbuds and over-ear headphones
/// report the same kind, so the name tells them apart
pub fn picture_kind(icon: &str, name: &str, audio: &str) -> &'static str {
    let i = icon.to_lowercase();
    let n = name.to_lowercase();
    let has = |s: &str| n.contains(s);
    if has("soundbar") || has("sound bar") {
        "soundbar"
    } else if has("buds") || has("pods") || has("earbud") || has("earphone") || word(&n, "tws", true) || word(&n, "wf-", false) || ear_paren(&n) || has("liberty") || word(&n, "freeclip", false) {
        "earbuds"
    } else if has("headphone") || word(&n, "wh-", false) || word(&n, "max", true) || qc_digit(&n) {
        "headphones"
    } else if i.contains("headset") || i.contains("headphone") {
        if audio.is_empty() { "headphones" } else if audio == "earbuds" { "earbuds" } else { "headphones" }
    } else if i.contains("audio") || i.contains("speaker") || has("speaker") {
        "speaker"
    } else if i.contains("mouse") || has("mouse") || word(&n, "mx anywhere", false) || word(&n, "mx master", false) {
        "mouse"
    } else if i.contains("keyboard") || has("keyboard") {
        "keyboard"
    } else if i.contains("gaming") || i.contains("joystick") || has("controller") || has("gamepad") || has("dualsense") || has("dualshock") || has("xbox") {
        "controller"
    } else if i.contains("watch") || has("watch") {
        "watch"
    } else if i.contains("phone") {
        "phone"
    } else if i.contains("computer") {
        "laptop"
    } else {
        "bluetooth"
    }
}

pub fn picture_for(icon: &str, name: &str) -> String {
    crate::util::root().join("shell/assets/devices").join(format!("{}.svg", picture_kind(icon, name, ""))).to_string_lossy().into_owned()
}

pub fn usb_icon(p: &HashMap<String, String>) -> &'static str {
    let ifs = p.get("ID_USB_INTERFACES").map(String::as_str).unwrap_or("");
    let name = format!("{} {}", p.get("ID_MODEL_FROM_DATABASE").map(String::as_str).unwrap_or(""), p.get("ID_MODEL").map(String::as_str).unwrap_or("")).to_lowercase();
    if ifs.contains(":0e") {
        "webcam"
    } else if ifs.contains(":0301") {
        "keyboard"
    } else if ifs.contains(":0302") {
        "mouse"
    } else if ifs.contains(":01") {
        "headphones"
    } else if ifs.contains(":07") {
        "printer"
    } else if ifs.contains(":ff42") || ifs.contains(":0601") || name.contains("phone") || name.contains("android") {
        "device-mobile"
    } else if ifs.contains(":08") {
        "hard-drive"
    } else {
        "usb"
    }
}

pub fn usb_name(p: &HashMap<String, String>) -> String {
    let get = |a: &str, b: &str| {
        let v = p.get(a).filter(|s| !s.is_empty()).or_else(|| p.get(b)).cloned().unwrap_or_default();
        v.replace('_', " ")
    };
    let model = get("ID_MODEL_FROM_DATABASE", "ID_MODEL");
    let vendor = get("ID_VENDOR_FROM_DATABASE", "ID_VENDOR");
    if !model.is_empty() {
        let first = vendor.split(' ').next().unwrap_or("");
        if !vendor.is_empty() && !model.starts_with(first) {
            format!("{first} {model}")
        } else {
            model
        }
    } else if !vendor.is_empty() {
        vendor
    } else {
        "USB device".into()
    }
}

pub fn output_icon(text: &str) -> &'static str {
    let t = text.to_lowercase();
    if ["headphone", "headset", "bluez", "airpods", "buds"].iter().any(|k| t.contains(k)) {
        "headphones"
    } else if t.contains("hdmi") || t.contains("displayport") {
        "television"
    } else {
        "speaker-hifi"
    }
}

/// The disk of a block device name: sdb1 -> sdb, nvme0n1p1 -> nvme0n1 (`replace(/p?\d+$/, "")`)
pub fn disk_of(dev: &str) -> String {
    let t = dev.trim_end_matches(|c: char| c.is_ascii_digit());
    // (30 Dec: a whole mmcblk0 or nvme0n1 ends in a digit of its own: their
    // partitions are "p" and a number after one)
    let name = dev.rsplit('/').next().unwrap_or(dev);
    if name.starts_with("mmcblk") || name.starts_with("nvme") {
        let part = t.len() < dev.len() && t.strip_suffix('p').is_some_and(|x| x.ends_with(|c: char| c.is_ascii_digit()));
        return if part { t[..t.len() - 1].to_string() } else { dev.to_string() };
    }
    t.to_string()
}

/// An SD card's block device (mmcblk0p1, by its sysfs path), not the
/// computer's own eMMC storage: the card's `type`
pub fn is_sd_card(sys: &std::path::Path, devpath: &str) -> bool {
    let Some((card, _)) = devpath.split_once("/block/mmcblk") else { return false };
    std::fs::read_to_string(sys.join(card.trim_start_matches('/')).join("type")).is_ok_and(|t| t.trim() == "SD")
}

/// The SD cards in now ("/dev/mmcblk0"), so one taken out later is known
pub fn sd_cards(sys: &std::path::Path) -> std::collections::HashSet<String> {
    let dir = std::fs::read_dir(sys.join("block")).into_iter().flatten().flatten();
    dir.map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(n, p)| n.starts_with("mmcblk") && std::fs::read_to_string(p.join("device/type")).is_ok_and(|t| t.trim() == "SD"))
        .map(|(n, _)| format!("/dev/{n}"))
        .collect()
}

enum M {
    Armed,
    Udev(HashMap<String, String>),
    UsbWait(u64),
    PulseLine(String),
    SinkPoll(u64),
    Sink(String, Value),
    PulseUp,
}

#[derive(Default)]
pub struct DeviceAlerts {
    armed: bool,
    bt_state: HashMap<String, bool>,
    last_bt_audio: u64,
    awaiting_battery: HashMap<String, u64>,
    low_warned: HashMap<String, i64>,
    usb_names: HashMap<String, String>,
    pending_usb: Option<Value>,
    /// (its card is made when it's shown: phone.rs may know the phone by then)
    pending_phone: Option<(phone_files::Phone, String)>,
    drive_seen: bool,
    /// the block DEVPATHs of USB drives seen (their USB device's path is the start of theirs)
    drive_paths: std::collections::HashSet<String>,
    drive_seen_at: HashMap<String, u64>,
    /// SD cards in a built-in reader ("/dev/mmcblk0"): udev has no USB bus for them
    cards: std::collections::HashSet<String>,
    /// phones on a cable, by their DEVPATH
    phones: HashMap<String, phone_files::Phone>,
    usb_wait_gen: u64,
    output_key: String,
    sink_gen: u64,
    started: bool,
}

/// Files.qml's `manager`: Settings > Desktop's file manager when it's
/// installed, else the first one installed, else xdg-open
pub fn file_manager(cfg: &Value) -> String {
    let on_path = tessera_core::util::on_path;
    let want = cfg["desktop"]["fileManager"].as_str().unwrap_or("");
    if !want.is_empty() && on_path(want) {
        return want.into();
    }
    ["nautilus", "dolphin", "thunar", "nemo", "caja", "pcmanfm-qt", "pcmanfm"].iter().find(|m| on_path(m)).map_or_else(|| "xdg-open".into(), |m| m.to_string())
}

impl DeviceAlerts {
    fn live(&self, h: &Host) -> bool {
        island::enabled(h) && self.armed
    }

    fn post_bt(&self, h: &mut Host, d: &Device, icon: &str) {
        let name = if d.name.is_empty() { d.address.clone() } else { d.name.clone() };
        let mut e = json!({
            "kind": "device", "key": format!("bt:{}", d.address), "icon": icon, "picture": picture_for(&d.icon, &name),
            "title": name, "subtitle": if d.connected { "Connected" } else { "Disconnected" }, "color": if d.connected { BLUE } else { DIM }
        });
        if d.connected {
            if let Some(b) = d.battery {
                e["battery"] = json!(b as f64 / 100.0);
            }
            let levels = crate::bus::get("fastpair")["levels"][&d.address].clone();
            if levels.as_array().is_some_and(|l| !l.is_empty()) {
                e["batteries"] = levels;
            }
        }
        island::post(h, e, 3500);
    }

    fn scan_bluetooth(&mut self, h: &mut Host) {
        let Some(bt) = h.st.shell.get::<Bluetooth>().cloned() else { return };
        let mut next = HashMap::new();
        for d in &bt.devices {
            next.insert(d.address.clone(), d.connected);
            let was = self.bt_state.get(&d.address).copied().unwrap_or(false);
            // (the first scan only learns what's there)
            if d.connected == was || !self.live(h) || !island::wants(h, "bluetooth") {
                continue;
            }
            let icon = bt_icon(&d.icon);
            // While Quick Share is on, phones connect and disconnect over
            // Bluetooth for every transfer: its own prompt says what's happening
            if crate::bus::get("quickshare")["running"] == true && (icon == "device-mobile" || icon == "bluetooth") {
                continue;
            }
            // (earbuds drop and come back while Fast Pair connects them)
            if !d.connected && crate::bus::get("fastpair")["busy"] == true {
                continue;
            }
            if d.connected && (icon == "headphones" || icon == "speaker-hifi") {
                self.last_bt_audio = now_ms();
            }
            self.post_bt(h, d, icon);
            // Headphones often report their battery seconds after connecting:
            // show it then (once), if it wasn't known yet
            if d.connected && d.battery.is_none() {
                self.awaiting_battery.insert(d.address.clone(), now_ms());
            }
        }
        self.bt_state = next;
        for d in &bt.devices {
            self.battery_arrived(h, d);
            self.check_low(h, d);
        }
    }

    fn battery_arrived(&mut self, h: &mut Host, d: &Device) {
        let Some(t) = self.awaiting_battery.get(&d.address).copied() else { return };
        if !d.connected || d.battery.is_none() {
            return;
        }
        self.awaiting_battery.remove(&d.address);
        if now_ms().saturating_sub(t) < 20000 && self.live(h) && island::wants(h, "bluetooth") {
            self.post_bt(h, d, bt_icon(&d.icon));
        }
    }

    /// Running low: earbuds, a mouse or a controller at 20%, and again at 10%,
    /// on the device's own card (once each, until it's charged past 25%)
    fn check_low(&mut self, h: &mut Host, d: &Device) {
        let Some(b) = d.battery else { return };
        if !d.connected {
            return;
        }
        let pct = b as i64;
        let was = self.low_warned.get(&d.address).copied().unwrap_or(100);
        if pct > 25 {
            if was != 100 {
                self.low_warned.remove(&d.address);
            }
            return;
        }
        let step = if pct <= 10 { 10 } else if pct <= 20 { 20 } else { 100 };
        if step >= was {
            return;
        }
        // (not yet armed, at login: nothing is marked, so the first scan after shows it)
        if !self.armed {
            return;
        }
        self.low_warned.insert(d.address.clone(), step);
        let name = if d.name.is_empty() { d.address.clone() } else { d.name.clone() };
        if !(self.live(h) && island::wants(h, "bluetooth")) {
            // (the island off, or its Bluetooth alerts: a notification says it)
            let body = format!("Low battery · {pct}% left{}", if step == 10 { " · charge it soon" } else { "" });
            tessera_core::util::notify_live("Bluetooth", "battery-caution", if step == 10 { "critical" } else { "normal" }, &tessera_core::util::Live::key(&format!("bt:{}", d.address), if step == 10 { 2 } else { 1 }), &name, &body);
            return;
        }
        {
            island::post(
                h,
                json!({
                    "kind": "device", "key": format!("bt:{}", d.address), "icon": bt_icon(&d.icon), "picture": picture_for(&d.icon, &name),
                    "title": name, "subtitle": format!("Low battery · {pct}% left{}", if step == 10 { " · charge it soon" } else { "" }),
                    // (its live entry: 20% then 10% is one, more urgent at 10%)
                    "color": DANGER, "severity": if step == 10 { 2 } else { 1 }, "battery": b as f64 / 100.0
                }),
                8000,
            );
        }
    }

    /// Which phones can be opened now: phone.rs' card offers it too
    fn tell_phones(&self, h: &mut Host) {
        let o = phone_files::opener_here(h.cfg());
        let list: Vec<Value> = self.phones.values().filter(|p| p.files && !o.manager.is_empty() && o.ready(p.kind)).map(|p| json!({"serial": p.serial, "path": p.path})).collect();
        h.set_state("phonefiles", json!(list));
    }

    /// A phone's card: what to do on it to see its files, and Open files.
    /// None: the USB debugging prompt is up, and that comes first
    fn phone_card(&self, h: &Host, p: &phone_files::Phone, name: &str) -> Option<Value> {
        let seen = h.state("phone");
        if seen["waiting"].is_object() {
            return None;
        }
        let (text, offer) = phone_files::card(p, &phone_files::opener_here(h.cfg()));
        let mut e = json!({"kind": "custom", "key": "phone", "icon": "device-mobile", "title": name, "subtitle": text, "color": ORANGE});
        let mut acts = Vec::new();
        match offer {
            Some(true) => acts.push(("Open files", json!({"call": "devicealerts.openPhone", "args": [p.path]}))),
            Some(false) => acts.push(("Set up", json!({"call": "panels.openSettings", "args": ["phone"]}))),
            None => {}
        }
        // (phone.rs' own card may have come first: what it offered stays)
        let dev = &seen["phone"];
        if !p.serial.is_empty() && dev["serial"] == p.serial.as_str() && seen["hasScrcpy"] == true {
            acts.push(("Show screen", json!({"call": "share.phoneMirror", "args": [p.serial]})));
        }
        for ((t, a), (kt, ka)) in acts.into_iter().zip([("action", "onAction"), ("action2", "onAction2")]) {
            e[kt] = json!(t);
            e[ka] = a;
        }
        Some(e)
    }

    fn on_udev(&mut self, h: &mut Host, p: &HashMap<String, String>) {
        let g = |k: &str| p.get(k).map(String::as_str).unwrap_or("");
        if g("SUBSYSTEM") == "usb" && g("DEVTYPE") == "usb_device" {
            if g("ID_USB_INTERFACES").starts_with(":09") {
                return; // hubs
            }
            if g("ACTION") == "add" {
                let name = usb_name(p);
                self.usb_names.insert(g("DEVPATH").to_string(), name.clone());
                let phone = phone_files::phone(p);
                if let Some(ph) = &phone {
                    self.phones.insert(ph.path.clone(), ph.clone());
                    self.tell_phones(h);
                }
                let live = self.live(h);
                if live {
                    h.ask("sound.play", json!(["usb"]));
                }
                if live && island::wants(h, "usb") {
                    self.drive_seen = false;
                    self.pending_phone = phone.map(|p| (p, name.clone()));
                    self.pending_usb = Some(json!({"kind": "usb", "key": format!("usb:{name}"), "icon": usb_icon(p), "title": name, "subtitle": "Connected", "color": ORANGE}));
                    self.usb_wait_gen += 1;
                    after(h.sender("DeviceAlerts"), 1200, M::UsbWait(self.usb_wait_gen));
                }
            } else if g("ACTION") == "remove" {
                // (one plugged in before the shell started has no stored name:
                // the remove event's own model and vendor give it)
                let named = !g("ID_MODEL").is_empty() || !g("ID_MODEL_FROM_DATABASE").is_empty();
                let name = self.usb_names.remove(g("DEVPATH")).or_else(|| named.then(|| usb_name(p)));
                // (a drive's own USB removal: its 'Drive removed' says it already)
                let under = format!("{}/", g("DEVPATH"));
                let was_drive = self.drive_paths.iter().any(|b| b.starts_with(&under));
                self.drive_paths.retain(|b| !b.starts_with(&under));
                let phone = self.phones.remove(g("DEVPATH")).is_some();
                if phone {
                    self.tell_phones(h);
                }
                if name.is_some() && self.live(h) {
                    h.ask("sound.play", json!(["usbOff"]));
                }
                if let Some(name) = name {
                    if phone && self.live(h) && island::wants(h, "usb") {
                        // (choosing File transfer takes the phone away and
                        // brings it back: shown only if it stays away)
                        self.pending_phone = None;
                        self.pending_usb = Some(json!({"kind": "custom", "key": "phone", "failure": true, "icon": "device-mobile", "title": name, "subtitle": "Disconnected", "color": DIM}));
                        self.usb_wait_gen += 1;
                        after(h.sender("DeviceAlerts"), 1200, M::UsbWait(self.usb_wait_gen));
                    } else if self.live(h) && island::wants(h, "usb") && !was_drive {
                        island::post(h, json!({"kind": "usb", "key": format!("usb:{name}"), "failure": true, "icon": "usb", "title": name, "subtitle": "Disconnected", "color": DIM}), 2500);
                    }
                }
                self.drive_seen = false;
            }
        } else if g("SUBSYSTEM") == "block" && (g("ID_BUS") == "usb" || self.sd_card(p)) && (g("DEVTYPE") == "partition" || (g("DEVTYPE") == "disk" && !g("ID_FS_TYPE").is_empty())) {
            // (which USB device this drive is part of: its block path starts with that one's)
            if !g("DEVPATH").is_empty() {
                self.drive_paths.insert(g("DEVPATH").to_string());
            }
            if !self.live(h) || !island::wants(h, "usb") {
                return;
            }
            self.drive_seen = true;
            self.usb_wait_gen += 1;
            self.pending_usb = None;
            self.pending_phone = None;
            let card = g("ID_BUS") != "usb";
            let label = if !g("ID_FS_LABEL").is_empty() { g("ID_FS_LABEL").replace("\\x20", " ") } else if card { "SD card".into() } else { usb_name(p) };
            let dev = g("DEVNAME").to_string();
            // One alert per drive, not per partition (sdb1, sdb2… or nvme0n1p1…)
            let seen_key = format!("{}:{}", g("ACTION"), disk_of(&dev));
            if now_ms().saturating_sub(self.drive_seen_at.get(&seen_key).copied().unwrap_or(0)) < 8000 {
                return;
            }
            self.drive_seen_at.insert(seen_key, now_ms());
            if g("ACTION") == "add" {
                // up for 10 minutes (or until dismissed)
                island::post(h, json!({"kind": "usb", "key": format!("drive:{}", disk_of(&dev)), "icon": "hard-drive", "title": label, "subtitle": if card { "SD card inserted" } else { "Drive connected" }, "color": ORANGE, "action": "Open", "onAction": {"call": "devicealerts.openDrive", "args": [dev]}}), 600000);
            } else if g("ACTION") == "remove" {
                island::post(h, json!({"kind": "usb", "key": format!("drive:{}", disk_of(&dev)), "failure": true, "icon": "hard-drive", "title": label, "subtitle": if card { "SD card removed" } else { "Drive removed" }, "color": DIM}), 2500);
            }
        }
    }

    /// An SD card in the computer's own reader (30 Dec: only USB drives had an
    /// alert). Taken out, its sysfs is gone: known from when it was put in
    fn sd_card(&mut self, p: &HashMap<String, String>) -> bool {
        let g = |k: &str| p.get(k).map(String::as_str).unwrap_or("");
        let disk = disk_of(g("DEVNAME"));
        if !disk.starts_with("/dev/mmcblk") {
            return false;
        }
        if g("ACTION") != "remove" && is_sd_card(std::path::Path::new("/sys"), g("DEVPATH")) {
            self.cards.insert(disk);
            return true;
        }
        g("ACTION") == "remove" && self.cards.contains(&disk)
    }

    fn output_changed(&mut self, h: &mut Host, key: String, title: String, detail: String) {
        if key == self.output_key {
            return;
        }
        let first = self.output_key.is_empty();
        self.output_key = key.clone();
        if first || !self.live(h) || !island::wants(h, "audio") {
            return;
        }
        if key.contains("bluez") && now_ms().saturating_sub(self.last_bt_audio) < 5000 {
            return; // the Bluetooth alert already said it
        }
        island::post(h, json!({"kind": "audio", "icon": output_icon(&format!("{key} {title}")), "title": title, "subtitle": detail, "color": PURPLE}), 3000);
    }
}

impl Service for DeviceAlerts {
    fn name(&self) -> &'static str {
        "DeviceAlerts"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["devicealerts"]
    }
    fn start(&mut self, h: &mut Host) {
        self.started = true;
        h.st.shell.want("bluez");
        // (what's connected now is learned at once, not alerted: the
        // readings come as data from here on, a 1 s poll before 17 Nov)
        self.scan_bluetooth(h);
        self.cards = sd_cards(std::path::Path::new("/sys"));
        after(h.sender("DeviceAlerts"), 4000, M::Armed);
        spawn_hypr_events(&["monitoraddedv2", "monitorremovedv2"], h.sender("DeviceAlerts"));
        // udev: one block of KEY=value lines per event
        let send = h.sender("DeviceAlerts");
        std::thread::spawn(move || loop {
            let mut cmd = Command::new("udevadm");
            cmd.args(["monitor", "--udev", "--property", "--subsystem-match=usb", "--subsystem-match=block"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            // (ends with the shell, as mouse.rs's: one was left per restart)
            tessera_core::util::dies_with_us(&mut cmd);
            let child = cmd.spawn();
            if let Ok(mut c) = child {
                if let Some(out) = c.stdout.take() {
                    let mut cur: HashMap<String, String> = HashMap::new();
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        if line.trim().is_empty() {
                            if cur.contains_key("ACTION") {
                                send(Box::new(M::Udev(std::mem::take(&mut cur))));
                            }
                            cur.clear();
                            continue;
                        }
                        if let Some((k, v)) = line.split_once('=') {
                            if !k.is_empty() {
                                cur.insert(k.to_string(), v.to_string());
                            }
                        }
                    }
                }
                let _ = c.wait();
            }
            std::thread::sleep(std::time::Duration::from_secs(10));
        });
        // the sound server's events: the shell's one `pactl subscribe`
        // (PulseEvents), only the lines this acts on (each line woke the
        // shell's loop; a line per app connecting to the sound server)
        let send = h.sender("DeviceAlerts");
        send(Box::new(M::PulseUp));
        crate::net::pulse_events::subscribe(Box::new(move |line: &str| {
            if line.contains(" on sink #") || line.contains(" on server #") || line.contains(" on card #") {
                send(Box::new(M::PulseLine(line.to_string())));
            }
        }));
    }
    fn data(&mut self, h: &mut Host, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<Bluetooth>() {
            self.scan_bluetooth(h);
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        if call.ends_with(".openPhone") {
            // (only a phone that's connected, by udev's record of it)
            let Some(p) = self.phones.get(args[0].as_str().unwrap_or("")) else { return };
            let o = phone_files::opener_here(h.cfg());
            if o.manager.is_empty() || !o.ready(p.kind) {
                h.ask("panels.openSettings", json!(["phone"]));
            } else if let Some(url) = phone_files::address(p, o.kio) {
                let cmd = phone_files::open_command(&o, &url);
                crate::util::run_async(&cmd.iter().map(String::as_str).collect::<Vec<_>>());
            }
        } else if call.ends_with(".openDrive") {
            let dev = args[0].as_str().unwrap_or("").to_string();
            if dev.is_empty() {
                return;
            }
            // (Files.manager: Settings' file manager, else the first installed;
            // 17 Nov: read from a bus entry nothing filled, so always xdg-open)
            let fm = file_manager(h.cfg());
            // (not mounted and it can't be, locked or damaged: say so, never open home instead)
            crate::util::run_async(&["sh", "-c", "m=$(findmnt -nro TARGET \"$1\" | head -1); [ -z \"$m\" ] && m=$(udisksctl mount -b \"$1\" 2>/dev/null | sed -n 's/.* at //p'); [ -n \"$m\" ] && exec ${2:-xdg-open} \"$m\"; notify-send -a Tessera -i drive-removable-media \"Couldn't open the drive\" \"It may be encrypted or damaged. Open it in your file manager to unlock or check it.\"", "sh", &dev, &fm]);
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Raw>() {
            Ok(e) => {
                if !self.live(h) || !island::wants(h, "displays") {
                    return;
                }
                let mut it = e.data.splitn(3, ',');
                let _id = it.next();
                let name = it.next().unwrap_or("").to_string();
                let desc = it.next().unwrap_or("").trim().to_string();
                if name.starts_with("HEADLESS") || name.starts_with("TESSERA-") {
                    return;
                }
                let added = e.name == "monitoraddedv2";
                island::post(
                    h,
                    json!({
                        // (one live entry per display: core notify/live.rs; unplugged is a disconnect)
                        "kind": "display", "key": format!("display:{name}"), "failure": !added, "icon": if name.starts_with("eDP") { "desktop" } else { "monitor" },
                        "title": if desc.is_empty() { name.clone() } else { desc },
                        "subtitle": if added { format!("Display connected · {name}") } else { "Display disconnected".to_string() },
                        "color": if added { GREEN } else { DIM }
                    }),
                    3500,
                );
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Armed => {
                self.armed = true;
                // (a device already low at login gets its warning now)
                self.scan_bluetooth(h);
            }
            M::Udev(p) => self.on_udev(h, &p),
            M::UsbWait(g) => {
                if g == self.usb_wait_gen {
                    let phone = self.pending_phone.take();
                    if let Some(e) = self.pending_usb.take() {
                        if let Some((p, name)) = phone {
                            if let Some(e) = self.phone_card(h, &p, &name) {
                                island::post(h, e, 10000);
                            }
                        } else if !self.drive_seen {
                            island::post(h, e, 3000);
                        }
                    }
                }
            }
            M::PulseUp => {
                // once at start, to learn the current output
                self.sink_gen += 1;
                after(h.sender("DeviceAlerts"), 350, M::SinkPoll(self.sink_gen));
            }
            M::PulseLine(line) => {
                if !island::enabled(h) {
                    return;
                }
                // (not "sink-input": every stream starting or stopping would re-read all outputs)
                if line.contains(" on sink #") || line.contains(" on server #") || line.contains(" on card #") {
                    self.sink_gen += 1;
                    after(h.sender("DeviceAlerts"), 350, M::SinkPoll(self.sink_gen));
                }
                // (a display with speakers plugged in or out changes its card)
                if line.contains(" on card #") {
                    h.ask("audioprofiles.refresh", json!([]));
                }
            }
            M::SinkPoll(g) => {
                if g != self.sink_gen || !island::enabled(h) {
                    return;
                }
                let send = h.sender("DeviceAlerts");
                std::thread::spawn(move || {
                    if let Some((_, out)) = crate::util::sh("pactl get-default-sink; pactl -f json list sinks", std::time::Duration::from_secs(5)) {
                        let (def, rest) = out.split_once('\n').unwrap_or((&out, ""));
                        if let Ok(v) = serde_json::from_str::<Value>(rest) {
                            send(Box::new(M::Sink(def.trim().to_string(), v)));
                        }
                    }
                });
            }
            M::Sink(def, sinks) => {
                let Some(sink) = sinks.as_array().and_then(|a| a.iter().find(|s| s["name"] == def.as_str())) else { return };
                let ports = sink["ports"].as_array().cloned().unwrap_or_default();
                let active = sink["active_port"].as_str().unwrap_or("");
                let port = ports.iter().find(|p| p["name"] == active);
                let title = sink["description"].as_str().filter(|d| !d.is_empty()).unwrap_or(&def).to_string();
                let key = format!("{def}|{active}");
                match port {
                    Some(p) if ports.len() > 1 => self.output_changed(h, key, p["description"].as_str().unwrap_or("").to_string(), title),
                    _ => self.output_changed(h, key, title, "Sound output".into()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(l: &[(&str, &str)]) -> HashMap<String, String> {
        l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn icons_and_pictures() {
        assert_eq!(bt_icon("audio-headset"), "headphones");
        assert_eq!(bt_icon("input-mouse"), "mouse");
        assert_eq!(bt_icon("unknown"), "bluetooth");
        assert_eq!(picture_kind("audio-headset", "Galaxy Buds2", ""), "earbuds");
        assert_eq!(picture_kind("audio-headset", "Sony WH-1000XM5", ""), "headphones");
        assert_eq!(picture_kind("audio-card", "JBL Flip", ""), "speaker");
        assert_eq!(picture_kind("", "Living room soundbar", ""), "soundbar");
        assert_eq!(picture_kind("input-gaming", "Pad", ""), "controller");
        assert_eq!(picture_kind("", "Thing", ""), "bluetooth");
        assert_eq!(picture_kind("", "Bose QC45", ""), "headphones");
        assert_eq!(picture_kind("", "Nothing Ear (2)", ""), "earbuds");
        assert_eq!(picture_kind("", "Maxwell", ""), "bluetooth");
    }

    #[test]
    fn usb_names_and_icons() {
        let p = props(&[("ID_MODEL", "Ultra_Fit"), ("ID_VENDOR", "SanDisk_Corp"), ("ID_USB_INTERFACES", ":080650:")]);
        assert_eq!(usb_name(&p), "SanDisk Ultra Fit");
        assert_eq!(usb_icon(&p), "hard-drive");
        assert_eq!(usb_name(&props(&[])), "USB device");
        assert_eq!(usb_icon(&props(&[("ID_USB_INTERFACES", ":ff0000:")])), "usb");
        assert_eq!(usb_icon(&props(&[("ID_USB_INTERFACES", ":0e0100:")])), "webcam");
    }

    #[test]
    fn disks_and_outputs() {
        assert_eq!(disk_of("/dev/sdb1"), "/dev/sdb");
        assert_eq!(disk_of("/dev/nvme0n1p2"), "/dev/nvme0n1");
        assert_eq!(disk_of("/dev/sdb"), "/dev/sdb");
        assert_eq!(disk_of("/dev/mmcblk0"), "/dev/mmcblk0");
        assert_eq!(disk_of("/dev/mmcblk0p1"), "/dev/mmcblk0");
        assert_eq!(disk_of("/dev/nvme0n1"), "/dev/nvme0n1");
        assert_eq!(output_icon("alsa_output.hdmi-stereo HDMI"), "television");
        assert_eq!(output_icon("bluez_output.AA Buds"), "headphones");
        assert_eq!(output_icon("alsa speakers"), "speaker-hifi");
    }

    #[test]
    fn an_sd_card_is_a_drive_and_emmc_isnt() {
        let sys = std::env::temp_dir().join(format!("tessera-sd-{}", std::process::id()));
        for (n, kind) in [(0, "SD"), (1, "MMC")] {
            let card = sys.join(format!("devices/pci0/mmc_host/mmc{n}/mmc{n}:0001"));
            std::fs::create_dir_all(card.join(format!("block/mmcblk{n}"))).unwrap();
            std::fs::write(card.join("type"), format!("{kind}\n")).unwrap();
            std::fs::create_dir_all(sys.join(format!("block/mmcblk{n}"))).unwrap();
            std::os::unix::fs::symlink(&card, sys.join(format!("block/mmcblk{n}/device"))).unwrap();
        }
        assert!(is_sd_card(&sys, "/devices/pci0/mmc_host/mmc0/mmc0:0001/block/mmcblk0/mmcblk0p1"));
        assert!(!is_sd_card(&sys, "/devices/pci0/mmc_host/mmc1/mmc1:0001/block/mmcblk1/mmcblk1p1"));
        assert!(!is_sd_card(&sys, "/devices/pci0/usb1/1-1/block/sda/sda1"));
        assert_eq!(sd_cards(&sys).into_iter().collect::<Vec<_>>(), ["/dev/mmcblk0"]);
        // (taken out: its sysfs is gone, it's known from before)
        let mut d = DeviceAlerts { cards: sd_cards(&sys), ..Default::default() };
        let gone = |dev: &str| props(&[("ACTION", "remove"), ("DEVNAME", dev), ("DEVPATH", "/devices/gone/block/mmcblk0/mmcblk0p1")]);
        assert!(d.sd_card(&gone("/dev/mmcblk0p1")));
        assert!(!d.sd_card(&gone("/dev/mmcblk1p1")));
        let _ = std::fs::remove_dir_all(&sys);
    }
}
