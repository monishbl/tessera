//! Android's Quick Share (Nearby Share), built in (shell/services/
//! QuickShare.qml): Tessera speaks the protocol itself (assets/scripts/
//! quickshare, see its nearby/__init__.py), so phones send to this computer
//! and it sends to them from their own Quick Share sheet, with nothing else
//! installed. You're asked (the share card) before anything is saved, with
//! the PIN the phone shows too, and transfers show as live activities.
//! Visibility (Settings -> Sharing): Off | Everyone for 10 minutes | Everyone.
//! On the same network it goes over that; without one, phones find it over
//! Bluetooth LE and the transfer moves to a Wi-Fi link (fastest first, a
//! link gets a second try before the next; nearby/links.py). Alerts only for
//! a request, a finished transfer and a failure; how the link is going shows
//! quietly in the transfer's live activity. Bluetooth is never turned on from
//! here except by the user's own "Turn on Bluetooth" (`share.bluetoothOn`).
//! The helper only runs while visible, while the share sheet looks for
//! devices, or while a transfer is going.

use crate::localsend::{js, Active};
use crate::proc::{json_line, spawn, Backoff, Kept};
use crate::{act, base, Job, Sharing, GREEN, ORANGE};
use serde_json::{json, Value};
use std::collections::HashMap;
use tessera_core::host::Host;

#[derive(Default)]
pub struct QuickShare {
    pub everyone_until: i64,
    /// the share sheet is open: find devices
    pub looking: bool,
    /// (name, type, id)
    pub devices: Vec<(String, String, String)>,
    pub active: Active,
    pub send_pending: bool,
    /// sends asked for before the helper ran or found the device, told to it
    /// once its device list has the id (or, "Send to phone", the name)
    pub queued: Vec<Queued>,
    /// what "Send to phone" last tried (its alert's "Choose a device")
    pub phone_what: Option<crate::continuity::Outgoing>,
    pub error: String,
    /// the helper could reach BlueZ (python-gobject, bluetoothd)
    pub bluetooth_engine: bool,
    /// session -> "Wi-Fi" | "Wi-Fi Direct" | "Bluetooth": the link it's on now
    pub transports: HashMap<String, String>,
    /// session -> { pin, note, slow }: shown with the transfer, not as alerts
    pub links: HashMap<String, Value>,
    pub sending_name: String,
    pub helper: Kept,
    pub retries: u32,
    pub backoff: Backoff,
    pub trusted: bool,
    pub trust_busy: bool,
    pub trust_error: String,
    pub last_visible: bool,
    pub last_name: String,
    pub last_folder: String,
    pub last_looking: bool,
    pub last_mode: String,
    pub last_hotspot: bool,
}

/// A send waiting for its device
#[derive(Clone, Debug, PartialEq)]
pub struct Queued {
    /// the device's id, or (`by_name`) the last-used phone's name
    pub to: String,
    pub by_name: bool,
    pub paths: Vec<String>,
    /// [{kind: url | text, text}]: a link the phone opens
    pub texts: Vec<Value>,
}

/// How long "Send to phone" waits for the last-used phone to show up
pub const PHONE_WAIT_MS: u64 = 45_000;

/// Whether this computer is announced to devices nearby: visible as set,
/// and the screen not locked (#1009)
pub fn broadcasting(visible: bool, locked: bool) -> bool {
    visible && !locked
}

impl Sharing {
    pub fn quick_available(&self) -> bool {
        crate::have("python3")
    }
    /// Visible to phones now: as set, and not while the screen is locked
    /// (#1009: its name and ids aren't broadcast to a room it's left in)
    pub fn quick_visible(&self) -> bool {
        broadcasting(self.visible_now(), self.screen_locked)
    }
    /// One name for this computer, LocalSend's too (Settings -> Sharing -> Your name)
    pub fn my_name(&self) -> String {
        let n = self.cfg_str("sharing.name", "");
        if !n.is_empty() {
            return n;
        }
        format!("{}'s computer", std::env::var("USER").unwrap_or_else(|_| "Tessera".into()))
    }
    pub fn quick_folder(&self) -> String {
        self.cfg_str("sharing.quickShareFolder", "")
    }
    /// Where received files land: Settings' folder, else Downloads/Quick Share
    pub fn quick_dest(&self) -> String {
        crate::continuity::dest_folder(&self.quick_folder(), &tessera_core::util::user_dir("DOWNLOAD", "Downloads").to_string_lossy())
    }
    pub fn quick_needed(&self) -> bool {
        self.quick_available() && (self.quick_visible() || self.quick.looking || self.quick.send_pending || !self.quick.queued.is_empty() || !self.quick.active.is_empty())
    }
    pub fn bluetooth_available(&self, h: &Host) -> bool {
        h.st.shell.get::<tessera_core::services::bluez::Bluetooth>().is_some_and(|b| b.present)
    }
    pub fn bluetooth_on(&self, h: &Host) -> bool {
        h.st.shell.get::<tessera_core::services::bluez::Bluetooth>().is_some_and(|b| b.present && b.powered)
    }
    pub fn bluetooth_needed(&self, h: &Host) -> bool {
        self.bluetooth_available(h) && !self.bluetooth_on(h) && (self.level() != "off" || self.quick.looking)
    }
    /// The user's "Turn on Bluetooth" (Powered = true on the adapter), off the loop
    pub fn bluetooth_turn_on(&self) {
        // (a test sandbox shares the real system bus: never the laptop's radio)
        if tessera_core::env::sandboxed() {
            return;
        }
        std::thread::spawn(|| {
            let Ok(c) = zbus::blocking::Connection::system() else { return };
            let _ = c.call_method(
                Some("org.bluez"),
                "/org/bluez/hci0",
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &("org.bluez.Adapter1", "Powered", zbus::zvariant::Value::from(true)),
            );
        });
    }

    pub fn quick_tell(&mut self, obj: Value) {
        if self.quick.helper.running {
            self.quick.helper.write(&format!("{obj}\n"));
        }
    }
    pub fn quick_configure(&mut self) {
        let m = json!({"cmd": "config", "visible": self.quick_visible(), "name": self.my_name(), "folder": self.quick_dest(), "pause_wifi": self.cfg_bool("sharing.quickShareHotspot", true) && !tessera_core::env::sandboxed()});
        self.quick_tell(m);
    }

    fn transport_of(&self, session: &str) -> String {
        self.quick.transports.get(session).cloned().unwrap_or_default()
    }
    fn set_link(&mut self, session: &str, change: Value) {
        let mut cur = self.quick.links.get(session).cloned().unwrap_or(json!({}));
        if let (Some(c), Some(n)) = (cur.as_object_mut(), change.as_object()) {
            for (k, v) in n {
                c.insert(k.clone(), v.clone());
            }
        }
        self.quick.links.insert(session.to_string(), cur.clone());
        if let Some(a) = self.quick.active.get(session).cloned() {
            let mut a = a;
            if let (Some(am), Some(cm)) = (a.as_object_mut(), cur.as_object()) {
                for (k, v) in cm {
                    am.insert(k.clone(), v.clone());
                }
            }
            self.quick.active.set(session, a);
        }
    }
    /// A short line for it: "on Bluetooth (slow)", "Wi-Fi paused"...
    fn note_of(&self, ev: &Value) -> String {
        if ev["slow"].as_bool().unwrap_or(false) {
            return "over Bluetooth, slower: the Wi-Fi link failed".into();
        }
        if ev["upgrading"].as_bool().unwrap_or(false) {
            return "finding a faster Wi-Fi link…".into();
        }
        if ev["auth"].as_bool().unwrap_or(false) {
            // (no prompt when it's trusted)
            return if self.quick.trusted { String::new() } else { "password for a faster link".into() };
        }
        if ev["message"].as_str().unwrap_or("").contains("pauses") {
            "Wi-Fi paused for it".into()
        } else {
            String::new()
        }
    }

    pub fn quick_send(&mut self, device_id: &str, paths: &[String]) {
        let what = crate::continuity::Outgoing::Files(paths.to_vec());
        self.quick_send_what(device_id, false, &what);
    }
    /// A send of files or texts (a link the phone opens) to a device's id,
    /// or (`by_name`) to the last-used phone once it shows up
    pub fn quick_send_what(&mut self, to: &str, by_name: bool, what: &crate::continuity::Outgoing) {
        let (paths, texts) = what.parts();
        self.quick.sending_name = what.name();
        self.quick.send_pending = true;
        // (the helper may not be running, or be new and not know the device
        // yet: a send from the Control Center after the sheet closed. It was
        // written to nobody and lost; now it waits for the device)
        self.quick.queued.retain(|q| !(q.to == to && q.by_name == by_name));
        self.quick.queued.push(Queued { to: to.to_string(), by_name, paths: paths.clone(), texts: texts.clone() });
        eprintln!("tessera-ui: quickshare: send of {} file(s), {} text(s) asked{} (helper {})", paths.len(), texts.len(), if by_name { " for the last phone" } else { "" }, if self.quick.helper.running { "running" } else { "starting" });
        if by_name {
            self.sched.set("qs_phone", PHONE_WAIT_MS);
        }
        self.quick_flush();
    }
    /// The queued sends whose device the helper knows now
    fn quick_flush(&mut self) {
        if !self.quick.helper.running {
            return;
        }
        let devices = self.quick.devices.clone();
        let find = |q: &Queued| devices.iter().find(|d| if q.by_name { d.0 == q.to } else { d.2 == q.to }).map(|d| d.2.clone());
        let mut wait = Vec::new();
        for q in std::mem::take(&mut self.quick.queued) {
            match find(&q) {
                Some(id) => self.quick_tell(json!({"cmd": "send", "to": id, "files": q.paths, "texts": q.texts})),
                None => wait.push(q),
            }
        }
        if !wait.iter().any(|q| q.by_name) {
            self.sched.cancel("qs_phone");
        }
        self.quick.queued = wait;
    }
    /// "Send to phone" waited and the phone never showed: said, dropped
    pub fn quick_phone_gave_up(&mut self, h: &mut Host) {
        let names: Vec<String> = self.quick.queued.iter().filter(|q| q.by_name).map(|q| q.to.clone()).collect();
        if names.is_empty() {
            return;
        }
        self.quick.queued.retain(|q| !q.by_name);
        if self.quick.queued.is_empty() {
            self.quick.send_pending = false;
        }
        eprintln!("tessera-ui: quickshare: the last phone never showed up: send dropped");
        let name = names[0].clone();
        self.island(h, json!({"kind": "custom", "key": format!("send:{name}"), "failure": true, "icon": "device-mobile", "title": format!("{name} wasn't found"),
            "subtitle": "Open Quick Share on it, visible to Everyone, then try again", "color": ORANGE,
            "action": "Choose a device", "onAction": act("share.toPhoneAsk", json!([]))}), 8000);
    }
    pub fn quick_cancel(&mut self, session: &str) {
        self.quick_tell(json!({"cmd": "cancel", "session": session}));
        self.quick_finish(session);
    }
    fn quick_track(&mut self, ev: &Value) {
        let session = js(&ev["session"]);
        let prev = self.quick.active.get(&session).cloned();
        let now = tessera_core::util::now_ms();
        let incoming = ev["dir"] == "in";
        let done = ev["done"].as_f64().unwrap_or(0.0);
        let speed = match &prev {
            Some(p) if now > p["at"].as_i64().unwrap_or(0) => ((done - p["done"].as_f64().unwrap_or(0.0)) * 1000.0 / (now - p["at"].as_i64().unwrap_or(0)) as f64).max(0.0),
            _ => 0.0,
        };
        let name = prev.as_ref().and_then(|p| p["name"].as_str().map(str::to_string)).unwrap_or_else(|| if incoming { js(&ev["name"]) } else { self.quick.sending_name.clone() });
        let peer = if incoming { prev.as_ref().and_then(|p| p["peer"].as_str().map(str::to_string)).unwrap_or_else(|| js(&ev["name"])) } else { js(&ev["name"]) };
        let link = self.quick.links.get(&session).cloned().unwrap_or(json!({}));
        let item = json!({"id": session, "kind": if incoming {"receive"} else {"send"}, "via": "quickshare", "name": name, "peer": peer,
            "done": done, "total": ev["total"].as_f64().unwrap_or(0.0), "speed": speed, "at": now, "waiting": ev["waiting"].as_bool().unwrap_or(false),
            "transport": self.transport_of(&session), "pin": link.get("pin").cloned().unwrap_or(json!("")), "note": link.get("note").cloned().unwrap_or(json!("")), "slow": link.get("slow").and_then(Value::as_bool).unwrap_or(false)});
        self.quick.active.set(&session, item);
    }
    pub fn quick_finish(&mut self, session: &str) {
        self.quick.active.remove(session);
        self.quick.transports.remove(session);
        self.quick.links.remove(session);
    }

    /// "photo.jpg", "3 photos", "a link and 2 files"...
    fn describe(ev: &Value) -> String {
        let mut parts: Vec<String> = Vec::new();
        let files = ev["files"].as_array().cloned().unwrap_or_default();
        if files.len() == 1 {
            parts.push(js(&files[0]["name"]));
        } else if files.len() > 1 {
            let photos = files.iter().all(|f| js(&f["mime"]).starts_with("image/"));
            parts.push(format!("{}{}", files.len(), if photos { " photos" } else { " files" }));
        }
        for t in ev["texts"].as_array().cloned().unwrap_or_default() {
            parts.push(match t["kind"].as_str().unwrap_or("") {
                "url" => "a link",
                "phone" => "a phone number",
                "address" => "an address",
                _ => "some text",
            }.into());
        }
        for w in ev["wifi"].as_array().cloned().unwrap_or_default() {
            parts.push(format!("the Wi-Fi network {}", js(&w)));
        }
        match parts.len() {
            0 => "something".into(),
            1 => parts.remove(0),
            n => format!("{} and {}", parts[..n - 1].join(", "), parts[n - 1]),
        }
    }

    /// Started and stopped by hand, not bound to `needed` (a helper that
    /// exits by itself must be tried again: a few seconds later, then less
    /// often). Also the QML's change handlers (visible, name, folder, looking).
    pub fn quick_sync(&mut self, h: &mut Host) {
        // (a queued send looks for its device too)
        let (visible, name, folder, looking) = (self.quick_visible(), self.my_name(), self.quick_folder(), self.quick.looking || !self.quick.queued.is_empty());
        if visible != self.quick.last_visible || name != self.quick.last_name || folder != self.quick.last_folder {
            self.quick.last_visible = visible;
            self.quick.last_name = name;
            self.quick.last_folder = folder;
            self.quick_configure();
        }
        if looking != self.quick.last_looking {
            self.quick.last_looking = looking;
            self.quick_tell(json!({"cmd": "discover", "on": looking}));
        }
        let needed = self.quick_needed();
        if needed && !self.quick.helper.running && !self.sched.has("qs_retry") {
            self.quick_start(h);
        } else if !needed && self.quick.helper.running && self.quick.helper.stdin.is_some() {
            eprintln!("tessera-ui: quickshare: helper stopped (not visible, not looking, nothing sending)");
            self.quick.helper.stop();
        }
        if self.quick.send_pending {
            self.sched.set_if_later("qs_pending", 180_000);
        } else {
            self.sched.cancel("qs_pending");
        }
        if !needed {
            self.sched.cancel("qs_retry");
        }
    }

    fn quick_start(&mut self, h: &mut Host) {
        let script = self.script("quickshare/qs-daemon.py");
        let gen = self.next_gen();
        // (The helper ends when its stdin closes: shell quit or restarted, or
        // no longer needed; the parent-death signal covers the shell being killed outright)
        let cmd = vec!["python3".to_string(), "-I".into(), script];
        // (a test sandbox shares the real system bus and network: no mDNS
        // announcement, no Bluetooth advertising or scanning from it)
        let env: &[(&str, &str)] = if tessera_core::env::sandboxed() { &[("TESSERA_QS_NO_MDNS", "1"), ("TESSERA_QS_NO_BLE", "1")] } else { &[] };
        match spawn(h.sender("Sharing"), "quickshare", gen, &cmd, env, true, true) {
            Some(k) => {
                eprintln!("tessera-ui: quickshare: helper started (visible {}, looking {}, sends queued {})", self.quick_visible(), self.quick.looking, self.quick.queued.len());
                self.quick.helper = k;
                self.quick.backoff.began();
                self.quick.error.clear();
                self.quick_configure();
                self.quick.last_looking = self.quick.looking || !self.quick.queued.is_empty();
                if self.quick.last_looking {
                    self.quick_tell(json!({"cmd": "discover", "on": true}));
                }
            }
            None => self.quick_ended(gen, true),
        }
    }

    pub fn quick_exit(&mut self, gen: u64) {
        self.quick_ended(gen, false);
    }
    fn quick_ended(&mut self, gen: u64, never_started: bool) {
        if gen != self.quick.helper.gen && !never_started {
            return;
        }
        eprintln!("tessera-ui: quickshare: helper ended{} (retry {})", if never_started { " before it started" } else { "" }, self.quick.retries);
        self.quick.helper.ended();
        self.quick.devices.clear();
        self.quick.active.clear();
        self.helper_ended("quickshare");
        self.quick.transports.clear();
        self.quick.bluetooth_engine = false;
        if self.quick_needed() {
            let ms = (3000u64 * 2u64.pow(self.quick.retries.min(10))).min(60000);
            self.sched.set("qs_retry", ms);
        }
    }
    /// The retry timer ran out
    pub fn quick_retry(&mut self, h: &mut Host) {
        self.quick.retries += 1;
        self.quick_sync(h);
    }

    pub fn quick_line(&mut self, h: &mut Host, gen: u64, line: &str) {
        if gen != self.quick.helper.gen {
            return;
        }
        let Some(ev) = json_line(line) else { return };
        let kind = ev["ev"].as_str().unwrap_or("");
        log_event("quickshare", kind, &ev);
        match kind {
            "status" => self.quick.retries = 0, // up and answering
            "devices" => {
                self.quick.devices = ev["devices"].as_array().map(|a| a.iter().map(|d| (js(&d["name"]), js(&d["type"]), js(&d["id"]))).collect()).unwrap_or_default();
                self.quick_flush();
            }
            "incoming" => {
                let what = Self::describe(&ev);
                let session = js(&ev["session"]);
                self.quick.active.set(&session, json!({"id": session, "kind": "receive", "via": "quickshare", "name": what, "peer": ev["from"], "done": 0, "total": ev["total"], "speed": 0, "at": tessera_core::util::now_ms(), "waiting": true}));
                // (the AirDrop-style card asks: the share surface's request card)
                self.add_request(json!({"id": format!("qs:{session}"), "via": "quickshare", "session": session, "from": ev["from"], "type": ev.get("type").filter(|t| !t.is_null()).cloned().unwrap_or(json!("phone")),
                    "what": what, "files": ev.get("files").cloned().unwrap_or(json!([])), "total": ev["total"].as_f64().unwrap_or(0.0), "pin": ev.get("pin").filter(|t| !t.is_null()).cloned().unwrap_or(json!(""))}));
            }
            // The PIN the phone shows too, in the live activity while it decides
            "connected" => self.set_link(&js(&ev["session"]), json!({"pin": js(&ev["pin"])})),
            "progress" => {
                self.quick_track(&ev);
                if ev["dir"] == "out" {
                    self.quick.send_pending = false;
                }
            }
            "finished" => {
                let session = js(&ev["session"]);
                self.quick_finish(&session);
                let paths: Vec<String> = ev["paths"].as_array().map(|a| a.iter().map(js).collect()).unwrap_or_default();
                if ev["dir"] == "in" {
                    // (the card says what came, when it's showing)
                    let id = format!("qs:{session}");
                    // (the phone it came from is "your phone" for Send to phone now)
                    let kind = self.find_request(&id).map(|r| js(&r["type"])).unwrap_or_default();
                    let from = js(&ev["from"]);
                    if crate::continuity::remember(&kind, &from) {
                        crate::continuity::write_last_phone(&from);
                    }
                    let shown = self.shown_request(&id) && !paths.is_empty();
                    if shown {
                        self.update_request(&id, json!({"state": "done", "paths": paths}));
                    } else {
                        self.drop_request(&id);
                    }
                    self.quick_received(h, &ev, shown);
                } else {
                    let to = js(&ev["to"]);
                    self.outcome(&to, "sent");
                    let kind = self.quick.devices.iter().find(|d| d.0 == to).map(|d| d.1.clone()).unwrap_or_default();
                    if crate::continuity::remember(&kind, &to) {
                        crate::continuity::write_last_phone(&to);
                    }
                    let texts = ev["texts"].as_array().cloned().unwrap_or_default();
                    let sub = match (paths.len(), texts.first()) {
                        (0, Some(t)) if t["kind"] == "url" => tessera_core::readlist::host(&js(&t["text"])),
                        (0, Some(_)) => "Text".to_string(),
                        (1, _) => base(&paths[0]),
                        (n, _) => format!("{n} files"),
                    };
                    self.island(h, json!({"kind": "custom", "key": format!("send:{to}"), "icon": "paper-plane-tilt", "title": format!("Sent to {to}"), "subtitle": sub, "color": GREEN}), 3000);
                }
            }
            "declined" => {
                let session = js(&ev["session"]);
                self.quick.send_pending = false;
                self.quick_finish(&session);
                let to = js(&ev["to"]);
                let reason = js(&ev["reason"]);
                if !to.is_empty() {
                    self.outcome(&to, if reason == "declined" { "declined" } else { "failed" });
                }
                let sub = if reason == "declined" {
                    "Nothing was sent".to_string()
                } else {
                    let mut c = reason.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                };
                self.island(h, json!({"kind": "custom", "key": format!("send:{to}"), "failure": true, "icon": "x-circle", "title": if reason == "declined" { format!("{to} declined") } else { format!("Not sent to {to}") }, "subtitle": sub, "color": crate::GREY}), 4000);
            }
            "ended" => {
                let session = js(&ev["session"]);
                self.quick_finish(&session);
                self.drop_request(&format!("qs:{session}"));
            }
            "failed" => {
                let session = js(&ev["session"]);
                let out = session.starts_with("out-");
                if out {
                    self.quick.send_pending = false;
                    if let Some(peer) = self.quick.active.get(&session).and_then(|a| a["peer"].as_str()).filter(|p| !p.is_empty()).map(str::to_string) {
                        self.outcome(&peer, "failed");
                    }
                }
                self.quick_finish(&session);
                let id = format!("qs:{session}");
                let msg = js(&ev["message"]);
                if !out && self.shown_request(&id) {
                    self.update_request(&id, json!({"state": "failed", "message": if msg == "Cancelled" { String::new() } else { msg }}));
                    return;
                }
                self.drop_request(&id);
                if msg != "Cancelled" {
                    self.island(h, json!({"kind": "custom", "key": "quickshare", "failure": true, "icon": "warning-circle", "title": "Quick Share stopped", "subtitle": msg, "color": ORANGE}), 6000);
                }
            }
            "error" => self.quick.error = js(&ev["message"]),
            "bluetooth" => self.quick.bluetooth_engine = ev["available"].as_bool().unwrap_or(false) && ev["powered"].as_bool().unwrap_or(false),
            "transport" => {
                let (session, name) = (js(&ev["session"]), js(&ev["name"]));
                self.quick.transports.insert(session.clone(), name.clone());
                // (on a Wi-Fi link now: "finding a faster link" is over; the
                // item says the link it's really on)
                if name != "Bluetooth" {
                    self.set_link(&session, json!({"note": "", "slow": false, "transport": name}));
                } else {
                    self.set_link(&session, json!({"transport": name}));
                }
            }
            // how the link is going: quietly, with the transfer
            "link" => {
                let note = self.note_of(&ev);
                self.set_link(&js(&ev["session"]), json!({"note": note, "slow": ev["slow"].as_bool().unwrap_or(false), "message": js(&ev["message"])}));
            }
            _ => {}
        }
    }

    /// What arrived: files (Open, Show in folder; a picture with its
    /// thumbnail, Copy, Edit, Quick Look, Copy text), a link (opened at once
    /// in the quick-look browser where "Open links from Tessera in" says;
    /// Open in browser), text (Copy), a Wi-Fi network (Copy password;
    /// joining is up to you). continuity.rs decides.
    fn quick_received(&mut self, h: &mut Host, ev: &Value, files_shown: bool) {
        use crate::continuity::{self as c, Text};
        self.play(h, "received");
        let from = js(&ev["from"]);
        let all: Vec<String> = ev["paths"].as_array().map(|a| a.iter().map(js).collect()).unwrap_or_default();
        // (a photo opens by itself where Settings → Phone says)
        let photo = c::photo_to_open(&all, c::PhotoOpen::from_setting(self.cfg["sharing"]["quickSharePhotos"].as_str().unwrap_or("none")), self.screen_locked);
        if let Some((how, p)) = photo {
            self.photo_open(h, how, &p);
        }
        // (the card says what came, when it's showing; a picture still gets
        // its alert, for what the card hasn't: Copy, Edit, Copy text)
        let paths = if files_shown && !(all.len() == 1 && c::is_image(&all[0])) { vec![] } else { all };
        if !paths.is_empty() {
            let wher = base(&self.quick_dest());
            self.received_files_alert(h, &format!("Received from {from}"), &paths, &wher);
        }
        for t in ev["texts"].as_array().cloned().unwrap_or_default() {
            let text = js(&t["text"]);
            let short = |s: &str| if s.chars().count() > 80 { format!("{}\u{2026}", s.chars().take(79).collect::<String>()) } else { s.to_string() };
            match c::route_text(t["kind"].as_str().unwrap_or(""), &text) {
                Text::Link(url) => {
                    let opened = c::opens_at_once(self.screen_locked);
                    if opened {
                        // (tessera-web, or your browser, as Settings → Default apps says)
                        self.open_link(h, &url);
                    }
                    let copy = json!({"text": "Copy", "act": act("share.copyText", json!([url]))});
                    let ev = if opened {
                        json!({"kind": "custom", "icon": "link", "title": format!("Link from {from}"), "subtitle": short(&url), "color": GREEN,
                            "action": "Open in browser", "onAction": act("share.openBrowser", json!([url])), "action2": "Copy", "onAction2": act("share.copyText", json!([url]))})
                    } else {
                        json!({"kind": "custom", "icon": "link", "title": format!("Link from {from}"), "subtitle": short(&url), "color": GREEN,
                            "action": "Open", "onAction": act("share.openLink", json!([url])), "action2": "Open in browser", "onAction2": act("share.openBrowser", json!([url])), "more": [copy]})
                    };
                    self.island(h, ev, 10000);
                }
                Text::Plain(text) => self.island(
                    h,
                    json!({"kind": "custom", "icon": "text-aa", "title": format!("Text from {from}"), "subtitle": short(&text), "color": GREEN,
                        "action": "Copy", "onAction": act("share.copyText", json!([text]))}),
                    10000,
                ),
            }
        }
        for w in ev["wifi"].as_array().cloned().unwrap_or_default() {
            self.island(
                h,
                json!({"kind": "custom", "icon": "wifi-high", "title": format!("Wi-Fi network from {from}"), "subtitle": js(&w["ssid"]), "color": GREEN,
                    "action": "Copy password", "onAction": act("share.copyText", json!([js(&w["password"])]))}),
                10000,
            );
        }
    }

    // ── Fast transfers without asking (Settings -> Sharing) ─────────────
    // A polkit rule lets the Wi-Fi helper start without the password, for
    // you (Tessera's root helper: quickshare-trust). Turning it on or off
    // asks once. /etc/tessera/quickshare-trusted (readable by all) says it's on.
    pub fn quick_check_trust(&mut self) {
        // (the old name's folder: turned on before the rename, until the root setup moves it)
        self.quick.trusted = std::path::Path::new("/etc/tessera/quickshare-trusted").exists() || std::path::Path::new(tessera_core::old_names::ETC).join("quickshare-trusted").exists();
    }
    pub fn quick_set_trusted(&mut self, h: &mut Host, on: bool) {
        if self.quick.trust_busy {
            return;
        }
        self.quick.trust_error.clear();
        if !tessera_core::util::on_path("pkexec") {
            self.quick.trust_error = "Changing this needs polkit (pkexec), which isn't installed.".into();
            return;
        }
        self.quick.trust_busy = true;
        let cmd = Self::root_command(&["quickshare-trust", if on { "on" } else { "off" }]);
        self.run(h, Job::Trust, &cmd, None);
    }
    pub fn quick_trust_done(&mut self, stderr: &str, code: i32) {
        self.quick.trust_busy = false;
        if code != 0 && code != 126 {
            let said = tessera_core::old_names::without_helper_prefix(stderr.trim()).trim().to_string();
            self.quick.trust_error = if code == 127 {
                "Not allowed (an administrator's password is needed).".into()
            } else if said.is_empty() {
                "That didn't change. Update Tessera, then try again.".into()
            } else {
                said
            };
        }
        self.quick_check_trust();
    }
}

/// One line in the shell's log for a helper's event: kinds, numbers and
/// states only (no file names; a device's name only in a count)
pub fn log_event(who: &str, kind: &str, ev: &Value) {
    if let Some(line) = log_line(who, kind, ev) {
        eprintln!("tessera-ui: {line}");
    }
}

pub fn log_line(who: &str, kind: &str, ev: &Value) -> Option<String> {
    let n = |k: &str| ev[k].as_array().map_or(0, Vec::len);
    let s = |k: &str| js(&ev[k]);
    Some(match kind {
        // (progress is many a second: its start and end are logged by the others)
        "progress" | "link" | "connected" => return None,
        "status" => format!("{who}: visible {} port {}", ev["visible"].as_bool().unwrap_or(false), ev["port"].as_i64().unwrap_or(0)),
        "ready" => format!("{who}: ready on port {} (receiving {})", ev["port"].as_i64().unwrap_or(0), ev["receiving"].as_bool().unwrap_or(false)),
        "devices" | "peers" => format!("{who}: {} device(s) found", n(kind)),
        "incoming" => format!("{who}: incoming {} {} file(s) {} bytes", s("session"), n("files"), ev["total"].as_f64().unwrap_or(0.0) as i64),
        "finished" => format!("{who}: finished {} ({}, {} file(s))", s("session"), if s("dir").is_empty() { "out".into() } else { s("dir") }, n("paths")),
        "declined" => format!("{who}: declined {} {}", s("session"), s("reason")),
        "ended" => format!("{who}: ended {}", s("session")),
        "failed" => format!("{who}: failed {}: {}", s("session"), s("message")),
        "error" => format!("{who}: error: {}", s("message")),
        "bluetooth" => format!("{who}: bluetooth available {} powered {}", ev["available"].as_bool().unwrap_or(false), ev["powered"].as_bool().unwrap_or(false)),
        "transport" => format!("{who}: {} on {}", s("session"), s("name")),
        _ => format!("{who}: {kind}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_broadcast_while_locked() {
        assert!(broadcasting(true, false));
        assert!(!broadcasting(true, true));
        assert!(!broadcasting(false, false));
    }

    #[test]
    fn log_lines_carry_numbers_not_names() {
        let ev = json!({"ev": "incoming", "session": "in-3", "from": "Kai's Pixel", "files": [{"name": "secret.pdf"}], "total": 5000});
        let l = log_line("quickshare", "incoming", &ev).unwrap();
        assert_eq!(l, "quickshare: incoming in-3 1 file(s) 5000 bytes");
        assert!(!l.contains("secret") && !l.contains("Kai"));
        let d = json!({"devices": [{"name": "A"}, {"name": "B"}]});
        assert_eq!(log_line("quickshare", "devices", &d).unwrap(), "quickshare: 2 device(s) found");
        assert!(log_line("quickshare", "progress", &json!({})).is_none());
        let f = json!({"session": "out-1", "paths": ["/home/me/a b.txt"]});
        assert_eq!(log_line("localsend", "finished", &f).unwrap(), "localsend: finished out-1 (out, 1 file(s))");
    }

    #[test]
    fn what_arrived_is_said_in_words() {
        let ev = json!({"files": [{"name": "a.jpg", "mime": "image/jpeg"}, {"name": "b.jpg", "mime": "image/jpeg"}], "texts": [{"kind": "url"}]});
        assert_eq!(Sharing::describe(&ev), "2 photos and a link");
        assert_eq!(Sharing::describe(&json!({})), "something");
        assert_eq!(Sharing::describe(&json!({"files": [{"name": "x.pdf", "mime": "application/pdf"}]})), "x.pdf");
        assert_eq!(Sharing::describe(&json!({"files": [{"name": "x", "mime": ""}, {"name": "y", "mime": ""}], "texts": [{"kind": "url"}, {"kind": "text"}]})), "2 files, a link and some text");
    }

    #[test]
    fn send_to_phone_waits_for_the_phone_by_name() {
        use crate::continuity::Outgoing;
        let mut s = Sharing::default();
        let link = Outgoing::Link("https://example.com/story".into());
        s.quick_send_what("Pixel 8", true, &link);
        assert_eq!(s.quick.queued.len(), 1);
        assert!(s.quick.send_pending && s.sched.has("qs_phone"));
        assert_eq!(s.quick.sending_name, "example.com");
        // (the helper up, the phone not in sight yet: still waiting)
        s.quick.helper.running = true;
        s.quick.devices = vec![("Galaxy".into(), "phone".into(), "Q7".into())];
        s.quick_flush();
        assert_eq!(s.quick.queued.len(), 1);
        // it shows up (a new id each time): sent, the wait over
        s.quick.devices.push(("Pixel 8".into(), "phone".into(), "Q9".into()));
        s.quick_flush();
        assert!(s.quick.queued.is_empty() && !s.sched.has("qs_phone"));
        // a send by id never goes to a device that only shares the name
        s.quick_send("Pixel 8", &["/tmp/a.jpg".into()]);
        s.quick_flush();
        assert_eq!(s.quick.queued.len(), 1);
        assert!(!s.quick.queued[0].by_name && s.quick.queued[0].texts.is_empty());
    }

    #[test]
    fn received_files_go_to_quick_share_in_downloads() {
        let mut s = Sharing::default();
        s.cfg = json!({"sharing": {"quickShareFolder": ""}});
        assert!(s.quick_dest().ends_with("/Quick Share"));
        s.cfg = json!({"sharing": {"quickShareFolder": "/home/a/Phone"}});
        assert_eq!(s.quick_dest(), "/home/a/Phone");
    }
}
